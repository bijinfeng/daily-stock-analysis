import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, mkdirSync, readFileSync, writeFileSync, readdirSync, rmSync, copyFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { test, after } from "node:test";
import vm from "node:vm";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const temporary = mkdtempSync(join(tmpdir(), "legacy-web-bootstrap-"));
after(() => rmSync(temporary, { recursive: true, force: true }));
const manifest = JSON.parse(readFileSync(join(root, "nsh.json"), "utf8"));

// Package a router-only entry through the installed production packager. Native
// business modules are intentionally absent: no WASM Rust toolchain or API needed.
// The Web configuration and host source are the production app's, not a host.params fixture.
function packageRouter(base) {
  const dir = join(temporary, base === "/" ? "root" : "console");
  mkdirSync(join(dir, "src"), { recursive: true });
  for (const name of ["router.ts", "routes.ts"]) copyFileSync(join(root, "src", name), join(dir, "src", name));
  const web = { ...manifest.web };
  // Root uses the real production default. A subpath deployment configures its
  // mount before packaging so assets also resolve on history-fallback reloads.
  if (base !== "/") web.base = base;
  if (web.host) {
    mkdirSync(dirname(join(dir, web.host)), { recursive: true });
    copyFileSync(join(root, web.host), join(dir, web.host));
  }
  writeFileSync(join(dir, "nsh.json"), JSON.stringify({ name: "Bootstrap probe", id: "invalid.app.bootstrap", web }));
  writeFileSync(join(dir, "App.tsx"), 'import { initRouter, navigate, routeUrl, unknownRoute, handleAddressChange } from "./src/router";\ninitRouter();\nglobalThis.probe = { navigate, routeUrl, unknownRoute, handleAddressChange };\n');
  execFileSync("nsh", ["package", "--target", "web", "--offline"], { cwd: dir, stdio: "pipe" });
  const out = join(dir, ".nsh", "out");
  const site = readdirSync(out).map(name => join(out, name)).find(path => {
    try { return readFileSync(join(path, "index.html"), "utf8"); } catch { return false; }
  });
  assert.ok(site, "production packager produced index.html");
  return site;
}
const sites = new Map();
function siteFor(base) {
  if (!sites.has(base)) sites.set(base, packageRouter(base));
  return sites.get(base);
}

async function launch(base, path, servedParams) {
  const site = siteFor(base);
  const html = readFileSync(join(site, "index.html"), "utf8");
  const appJson = /<script[^>]*id="nsh-app"[^>]*>([\s\S]*?)<\/script>/.exec(html)?.[1];
  assert.ok(appJson, "actual index contains NSH app metadata");
  const app = JSON.parse(appJson);
  const start = readdirSync(site).find(name => name.startsWith("nsh-start.") && name.endsWith(".js"));
  assert.ok(start, "actual packaged bootstrap exists");
  const address = new URL(`https://app.invalid${path}`);
  const writes = [];
  let params;
  let probe;
  const status = { className: "", hidden: false, setAttribute() {}, replaceChildren(_heading, _reload, detail) { throw new Error(detail.textContent); } };
  const elements = new Map([["nsh-app", { textContent: appJson }], ["status", status], ["app", {}]]);
  if (servedParams) elements.set("nsh-params", { textContent: JSON.stringify(servedParams) });
  const context = vm.createContext({
    URL, console, Map, Uint8Array,
    location: address,
    document: {
      baseURI: address.href,
      createElement: () => ({ textContent: "", addEventListener() {}, focus() {} }),
      head: { append(element) { elements.set(element.id, element); } },
      getElementById: id => elements.get(id) ?? null,
    },
    fetch: async () => ({ ok: true, arrayBuffer: async () => new ArrayBuffer(0) }),
  });
  const listeners = {};
  const host = { params: undefined };
  context.__nsh_browser_realm = { watch() {}, modules: new Map([
    ["nsh:rt", { setup() {}, target() {} }],
    ["nsh", {
      host,
      signal: value => Object.assign(() => value, { set: next => { value = next; } }),
      UrlScheme: {
        url: () => address.href,
        on: (event, listener) => { (listeners[event] ??= []).push(listener); },
        setUrl: (url, options) => { writes.push({ url, history: options?.history }); address.href = url; },
      },
    }],
  ]) };
  const modules = new Map();
  async function load(url) {
    if (modules.has(url)) return modules.get(url);
    const local = join(site, new URL(url).pathname.slice(base.length));
    const source = readFileSync(local, "utf8");
    const module = new vm.SourceTextModule(source, {
      context, identifier: url,
      initializeImportMeta(meta) { meta.url = url; },
      importModuleDynamically: async (specifier, importer) => {
        const imported = await load(new URL(specifier, importer.identifier).href);
        if (imported.status === "unlinked") await imported.link(link);
        if (imported.status === "linked") await imported.evaluate();
        return imported;
      },
    });
    modules.set(url, module);
    return module;
  }
  async function link(specifier, importer) {
    return load(new URL(specifier, importer.identifier).href);
  }
  // Rendering/WASM is not under test. The production bootstrap and configured
  // host run unchanged; the real compiled router runs through runModule with the
  // params that bootstrap actually supplies. Observe the UrlScheme write boundary.
  const runtime = new vm.SyntheticModule(["createPlayer"], function () {
    this.setExport("createPlayer", async (_element, options) => ({
      options, views: new Map(),
      loadSides: async () => {}, prefetchSides() {}, preloadSides() {},
      async runModule(url, options) {
        params = options.params;
        host.params = params;
        const entry = await load(url);
        await entry.link(link);
        await entry.evaluate();
        probe = context.probe;
      },
    }));
  }, { context });
  const bootstrap = new vm.SourceTextModule(readFileSync(join(site, start), "utf8"), {
    context, identifier: `https://app.invalid${base}${start}`,
    importModuleDynamically: async specifier => {
      if (specifier === new URL(app.runtime, address.href).href) {
        if (runtime.status === "unlinked") await runtime.link(() => {});
        if (runtime.status === "linked") await runtime.evaluate();
        return runtime;
      }
      const module = await load(specifier);
      await module.link(link);
      await module.evaluate();
      return module;
    },
  });
  await bootstrap.link(link);
  await bootstrap.evaluate();
  assert.ok(probe, "production bootstrap started the actual router");
  return { probe, writes, params, address };
}

for (const base of ["/", "/console/"]) {
  test(`production bootstrap ${base} writes navigation inside deployment`, async () => {
    const { probe, writes, params } = await launch(base, base);
    assert.equal(params?.deploymentBase, base);
    assert.equal(probe.unknownRoute(), false);
    probe.navigate("agent");
    assert.equal(writes.at(-1)?.url, `https://app.invalid${base}agent`);
  });
  test(`production bootstrap ${base} home query/hash is not deployment metadata`, async () => {
    const { probe, params } = await launch(base, `${base}?x=1#home`);
    assert.equal(probe.routeUrl(), `${base}?x=1#home`);
    assert.equal(probe.unknownRoute(), false);
    assert.equal(params?.deploymentBase, base);
  });
  test(`production bootstrap ${base} retains other served params`, async () => {
    const { params } = await launch(base, `${base}missing/`, { apiBase: "https://api.invalid", deploymentBase: "/unrelated/" });
    assert.equal(params.apiBase, "https://api.invalid");
    assert.equal(params.deploymentBase, base);
  });
  for (const tail of ["missing?x=1#lost", "missing/?x=1#lost", "chat?report=7#detail"]) {
    test(`production bootstrap reload ${base}${tail} keeps trusted mount`, async () => {
      const { probe, writes } = await launch(base, `${base}${tail}`);
      assert.equal(probe.routeUrl(), `${base}${tail}`);
      assert.equal(probe.unknownRoute(), tail.startsWith("missing"));
      probe.handleAddressChange(`https://app.invalid${base}other/?q=2#unknown`);
      assert.equal(probe.unknownRoute(), true);
      probe.navigate("agent");
      assert.equal(writes.at(-1)?.url, `https://app.invalid${base}agent`);
    });
  }
}
