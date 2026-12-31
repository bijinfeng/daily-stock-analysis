import { Storage, host, signal } from "nsh";
import { embeddedServerStatus, embeddedServerUrl } from "./embedded-server";

export const SERVER_BASE_KEY = "dsa.server-base.v1";
const DEFAULT_API_BASE = "http://127.0.0.1:8000";

export type ServerBaseSource = "custom" | "embedded" | "host" | "env" | "same-origin" | "default";

export interface ServerBaseResolution {
  base: string;
  source: ServerBaseSource;
}

export interface ServerBaseValidation {
  ok: boolean;
  value: string;
  error?: string;
}

const overrideSignal = signal<string | null>(null);
const revisionSignal = signal(0);

export function serverConfigRevision() {
  return revisionSignal();
}

export function getServerOverride(): string | null {
  return overrideSignal();
}

function bumpRevision() {
  revisionSignal.set(revisionSignal() + 1);
}

/** Trims surrounding whitespace and trailing slashes; keeps empty as same-origin. */
export function normalizeServerBase(input: string): string {
  const trimmed = String(input ?? "").trim();
  if (trimmed === "") return "";
  return trimmed.replace(/\/+$/, "");
}

export function validateServerBase(input: string): ServerBaseValidation {
  const value = normalizeServerBase(input);
  if (value === "") return { ok: true, value };
  try {
    const parsed = new URL(value);
    if ((parsed.protocol !== "http:" && parsed.protocol !== "https:") || !parsed.hostname) {
      return { ok: false, value, error: "服务端地址必须以 http:// 或 https:// 开头" };
    }
  } catch {
    return { ok: false, value, error: "服务端地址格式无效，请输入完整地址，例如 http://127.0.0.1:8000" };
  }
  return { ok: true, value };
}

function isHttpUrl(url: string | undefined | null): boolean {
  if (!url) return false;
  try {
    const parsed = new URL(url);
    return parsed.protocol === "http:" || parsed.protocol === "https:";
  } catch {
    return false;
  }
}

/** User override → embedded server → host.params.apiBase → DSA_API_BASE → same-origin web → local sidecar. */
export function resolveServerBase(): ServerBaseResolution {
  const override = overrideSignal();
  if (override !== null) return { base: override, source: "custom" };

  const embeddedStatus = embeddedServerStatus();
  const embeddedUrl = embeddedServerUrl();
  if (embeddedStatus === "running" && embeddedUrl) {
    return { base: normalizeServerBase(embeddedUrl), source: "embedded" };
  }

  const fromHost = host.available() ? host.params.apiBase : undefined;
  if (fromHost) return { base: normalizeServerBase(String(fromHost)), source: "host" };

  const fromProcess = typeof process !== "undefined" ? process.env.DSA_API_BASE : undefined;
  if (fromProcess) return { base: normalizeServerBase(String(fromProcess)), source: "env" };

  const scope = globalThis as {
    location?: { protocol?: string; href?: string };
    document?: { baseURI?: string; referrer?: string };
    parent?: { location?: { href?: string } };
  };
  if (scope.location && (scope.location.protocol === "http:" || scope.location.protocol === "https:")) {
    return { base: "", source: "same-origin" };
  }
  if (scope.document && (isHttpUrl(scope.document.baseURI) || isHttpUrl(scope.document.referrer))) {
    return { base: "", source: "same-origin" };
  }
  try {
    const parentHref = scope.parent?.location?.href;
    if (isHttpUrl(parentHref)) return { base: "", source: "same-origin" };
  } catch {
    // cross-origin parent access can throw; ignore
  }
  return { base: DEFAULT_API_BASE, source: "default" };
}

export function serverSourceLabel(source: ServerBaseSource): string {
  switch (source) {
    case "custom":
      return "自定义";
    case "embedded":
      return "内嵌服务端";
    case "host":
    case "env":
      return "环境变量";
    case "same-origin":
      return "当前站点同源";
    default:
      return "默认";
  }
}

export function serverAddressLabel(): string {
  const resolved = resolveServerBase();
  return resolved.base || "当前站点同源";
}

export async function restoreServerConfig(): Promise<void> {
  try {
    const stored = await Storage.getItem(SERVER_BASE_KEY);
    if (stored === null || stored === undefined) return;
    const checked = validateServerBase(stored);
    if (checked.ok) {
      overrideSignal.set(checked.value);
      bumpRevision();
    }
  } catch {
    // storage unavailable: keep resolved default
  }
}

/** Validates and saves a custom server base. Throws on invalid input. */
export function setServerOverride(input: string): string {
  const checked = validateServerBase(input);
  if (!checked.ok) throw new Error(checked.error || "服务端地址格式无效");
  overrideSignal.set(checked.value);
  bumpRevision();
  void Storage.setItem(SERVER_BASE_KEY, checked.value).catch(() => {});
  return checked.value;
}

export function clearServerOverride() {
  overrideSignal.set(null);
  bumpRevision();
  void Storage.removeItem(SERVER_BASE_KEY).catch(() => {});
}

/** Test helper: reset in-memory override without touching storage. */
export function resetServerOverrideMemory() {
  overrideSignal.set(null);
  bumpRevision();
}
