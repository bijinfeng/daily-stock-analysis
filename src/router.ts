/** Route identity and the complete address are separate: aliases, query and
 * fragments survive address moves, while page dispatch still uses RouteId. */
import { host, signal, UrlScheme } from "nsh";
import { ROUTE_SEGMENTS, routeIdForSegment, type RouteId } from "./routes";

function parse(url: string) {
  const m = /^([a-z][a-z0-9+.-]*:\/\/[^/?#]*)?([^?#]*)(\?[^#]*)?(#.*)?$/i.exec(url);
  return { origin: m?.[1] ?? "", path: m?.[2] || "/", search: m?.[3] ?? "", hash: m?.[4] ?? "" };
}

/** Prefer the embedding host's explicit deploymentBase (a root-relative path).
 * NSH exposes the current address, not a document/base element. A pathname alone
 * cannot distinguish /console from an unknown page. Without host metadata only
 * a recognized page suffix supplies a compatibility hint; otherwise use root.
 * In particular, an arbitrary trailing slash must never establish a new base. */
export function deploymentBaseOf(path: string, trustedBase?: unknown): string {
  if (typeof trustedBase === "string" && /^\/(?:[^/?#%\\\\\s]+\/)*[^/?#%\\\\\s]*$/.test(trustedBase)
    && !trustedBase.split("/").some((part) => part === "." || part === "..")) {
    return trustedBase.replace(/\/?$/, "/");
  }
  const parts = path.split("/").filter(Boolean);
  const last = parts[parts.length - 1] ?? "";
  if (!last || !routeIdForSegment(last)) return "/";
  parts.pop();
  return `/${parts.map((part) => `${part}/`).join("")}`;
}

export function resolveRouteAddress(url: string, deploymentBase: string) {
  const at = parse(url);
  const relative = at.path + at.search + at.hash;
  const tail = at.path === deploymentBase.slice(0, -1) ? ""
    : at.path.startsWith(deploymentBase) ? at.path.slice(deploymentBase.length).replace(/\/$/, "") : null;
  const id = tail !== null ? routeIdForSegment(tail) : null;
  return { relative, id: id ?? "home" as RouteId, unknown: id === null };
}

let origin = "";
let base = "/";
const routeSignal = signal<RouteId>("home");
const urlSignal = signal("/");
const mobileNavSignal = signal(false);
const unknownSignal = signal(false);
export const route = () => routeSignal();
export const routeUrl = () => urlSignal();
export const mobileNavOpen = () => mobileNavSignal();
export const unknownRoute = () => unknownSignal();
export function setMobileNavOpen(open: boolean) { mobileNavSignal.set(open); }

function show(relative: string) {
  const at = resolveRouteAddress(relative, base);
  urlSignal.set(at.relative);
  unknownSignal.set(at.unknown);
  routeSignal.set(at.id);
}

/** Shared by real address events and the headless history-event test bridge.
 * The launch origin/base are deliberately not re-inferred on later moves. */
export function handleAddressChange(url: string) {
  const at = parse(url);
  if (at.origin && at.origin.toLowerCase() !== origin.toLowerCase()) return;
  // Closing a mobile sheet can pop its modal entry at the unchanged address.
  // That is not a newer page intent; keep the pending page until onClose.
  if (pendingNavigation?.from === url) return;
  pendingNavigation = null;
  show(at.path + at.search + at.hash);
}

let started = false;
export function initRouter() {
  if (started) return;
  started = true;
  UrlScheme.on("change", ({ url }) => handleAddressChange(url));
  UrlScheme.on("open", ({ url }) => {
    // Web Forward can arrive as open, not change. It is a complete address;
    // only claimed custom schemes name a page independent of the web base.
    if (/^https?:\/\//i.test(url)) {
      handleAddressChange(url);
      return;
    }
    const at = parse(url);
    const tail = at.path.split("/").filter(Boolean).pop() ?? "";
    const id = routeIdForSegment(tail);
    show(`${base}${id ? tail : "__unknown__"}${at.search}${at.hash}`);
  });
  const url = UrlScheme.url();
  if (url) {
    const at = parse(url);
    origin = at.origin;
    base = deploymentBaseOf(at.path, (host.params as { deploymentBase?: unknown } | null)?.deploymentBase);
    show(at.path + at.search + at.hash);
  }
}

type NavigationOptions = { history?: "push" | "replace" };
let pendingNavigation: { target: string; from: string | null; history: "push" | "replace" } | null = null;
export function flushPendingNavigation() {
  const pending = pendingNavigation;
  pendingNavigation = null;
  if (pending && UrlScheme.url() && UrlScheme.url() !== pending.target) {
    UrlScheme.setUrl(pending.target, { history: pending.history });
  }
}

function navigateAddress(relative: string, options: NavigationOptions = {}) {
  // A newer intent supersedes the pending destination, not the sheet unwind.
  const pending = pendingNavigation;
  show(relative);
  const target = origin + relative;
  const history = options.history ?? "push";
  if (mobileNavOpen() || pending) {
    // Keep the original sheet address until its delayed pop and onClose flush.
    pendingNavigation = { target, from: pending ? pending.from : UrlScheme.url(), history };
    mobileNavSignal.set(false);
    return;
  }
  if (UrlScheme.url() && UrlScheme.url() !== target) UrlScheme.setUrl(target, { history });
  mobileNavSignal.set(false);
}
export function navigate(id: RouteId, options: NavigationOptions = {}) {
  navigateAddress(`${base}${ROUTE_SEGMENTS[id]}`, options);
}

/** Replace only this page's query, retaining its alias, deployment path and hash.
 * Callers supply a whitelisted codec result, never a destination URL. */
export function navigateQuery(query: string, options: NavigationOptions = {}) {
  if (/[?#\\\\\u0000-\u0020\u007f]/.test(query)) return;
  const at = parse(routeUrl());
  const relative = `${at.path}${query ? `?${query}` : ""}${at.hash}`;
  if (relative !== routeUrl()) navigateAddress(relative, options);
}

/** Auth returns accept only an absolute-path relative URL inside this deployment.
 * Never resolve an untrusted value against the browser origin: that would also
 * accept protocol-relative addresses, backslashes and normalized traversal. */
export function validateReturnTarget(candidate: string, deploymentBase: string): string | null {
  if (!candidate.startsWith("/") || candidate.startsWith("//") || /[\\\\\u0000-\u0020\u007f]/.test(candidate)) return null;
  const at = parse(candidate);
  if (at.origin || !(at.path === deploymentBase.slice(0, -1) || at.path.startsWith(deploymentBase))) return null;
  try {
    for (const segment of at.path.split("/")) {
      const decoded = decodeURIComponent(segment);
      if (decoded === "." || decoded === ".." || /[/%\\\\\u0000-\u0020\u007f]/.test(decoded)) return null;
    }
  } catch { return null; }
  if (resolveRouteAddress(candidate, deploymentBase).id === "login") return null;
  return candidate;
}

export function loginReturnTarget(loginUrl: string, deploymentBase: string): string | null {
  const query = parse(loginUrl).search.slice(1);
  // New links use return; keep original redirect bookmarks working. A present
  // but invalid return must not fall through to another destination.
  for (const key of ["return", "redirect"]) {
    for (const entry of query.split("&")) {
      const equals = entry.indexOf("=");
      if (entry.slice(0, equals) !== key) continue;
      try {
        return validateReturnTarget(decodeURIComponent(entry.slice(equals + 1).replace(/\+/g, " ")), deploymentBase);
      } catch { return null; }
    }
  }
  return null;
}

export function redirectToLogin() {
  if (route() === "login") return;
  const target = validateReturnTarget(routeUrl(), base);
  navigateAddress(`${base}login${target ? `?return=${encodeURIComponent(target)}` : ""}`, { history: "replace" });
}

export function returnFromLogin() {
  const target = loginReturnTarget(routeUrl(), base) ?? base;
  navigateAddress(target, { history: "replace" });
}
