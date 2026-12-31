import { platform, signal } from "nsh";
import { EmbeddedServer } from "dsa-native";

export interface EmbeddedServerAdapter {
  start(dataDir: string): Promise<string>;
  runningUrl(): string;
  stop(): void;
}

export type EmbeddedServerStatus = "idle" | "starting" | "running" | "failed" | "disabled";

const statusSignal = signal<EmbeddedServerStatus>("idle");
const urlSignal = signal("");
const errorSignal = signal("");
const readyTickSignal = signal(0);

let adapter: EmbeddedServerAdapter | null = null;
let startPromise: Promise<string> | null = null;

export function embeddedServerStatus() {
  return statusSignal();
}

export function embeddedServerUrl() {
  return urlSignal();
}

export function embeddedServerError() {
  return errorSignal();
}

export function embeddedServerReadyTick() {
  return readyTickSignal();
}

export function isDesktopOs(os: string = platform.os): boolean {
  return os === "macos" || os === "linux" || os === "windows";
}

export function embeddedServerSupported(os: string = platform.os): boolean {
  return isDesktopOs(os);
}

export function setEmbeddedServerAdapter(next: EmbeddedServerAdapter | null) {
  adapter = next;
}

export function resetEmbeddedServerAdapter() {
  adapter = null;
}

function normalizeBase(input: string): string {
  return String(input ?? "").trim().replace(/\/+$/, "");
}

function errorText(error: unknown): string {
  if (error instanceof Error) {
    const message = error.message.trim();
    if (message) return message;
  }
  if (typeof error === "string" && error.trim()) return error.trim();
  if (error && typeof error === "object" && "message" in error) {
    const message = String((error as { message?: unknown }).message ?? "").trim();
    if (message) return message;
  }
  return "未知错误";
}

function readDataDir(): string {
  try {
    const dir = typeof process !== "undefined" ? process.dataDir : null;
    return typeof dir === "string" ? dir : "";
  } catch {
    return "";
  }
}

function resolveAdapter(): EmbeddedServerAdapter {
  if (adapter) return adapter;
  return {
    start: (dataDir) => Promise.resolve(EmbeddedServer.start(dataDir)),
    runningUrl: () => String(EmbeddedServer.runningUrl() ?? ""),
    stop: () => EmbeddedServer.stop(),
  };
}

export interface StartEmbeddedOptions {
  /** Platform name override for tests; defaults to nsh's platform.os. */
  os?: string;
}

/** Starts the bundled desktop server once. Web/mobile does nothing and resolves "". */
export function startEmbeddedServer(options?: StartEmbeddedOptions): Promise<string> {
  const os = options?.os ?? platform.os;
  if (!isDesktopOs(os)) {
    if (statusSignal() !== "running") {
      statusSignal.set("disabled");
      urlSignal.set("");
      errorSignal.set("");
    }
    return Promise.resolve("");
  }
  if (statusSignal() === "running" && urlSignal()) {
    return Promise.resolve(urlSignal());
  }
  if (startPromise) return startPromise;

  statusSignal.set("starting");
  errorSignal.set("");
  const dataDir = readDataDir();
  const pending = (async () => {
    try {
      const target = resolveAdapter();
      const raw = await target.start(dataDir);
      const base = normalizeBase(raw);
      if (!base) throw new Error("内嵌服务端未返回有效地址");
      if (!/^https?:\/\//i.test(base)) {
        throw new Error(`内嵌服务端返回的地址无效：${base}`);
      }
      urlSignal.set(base);
      statusSignal.set("running");
      errorSignal.set("");
      readyTickSignal.set(readyTickSignal() + 1);
      return base;
    } catch (error) {
      const message = errorText(error);
      urlSignal.set("");
      statusSignal.set("failed");
      errorSignal.set(message);
      throw error instanceof Error ? error : new Error(message);
    } finally {
      startPromise = null;
    }
  })();
  startPromise = pending;
  return pending;
}

export function retryEmbeddedServer(options?: StartEmbeddedOptions): Promise<string> {
  if (statusSignal() === "starting") return startPromise ?? Promise.resolve("");
  if (statusSignal() === "running" && urlSignal()) return Promise.resolve(urlSignal());
  return startEmbeddedServer(options);
}

export function stopEmbeddedServer() {
  try {
    resolveAdapter().stop();
  } catch {
    // best effort
  }
  startPromise = null;
  urlSignal.set("");
  errorSignal.set("");
  statusSignal.set(isDesktopOs() ? "idle" : "disabled");
}

/** Test helper: clear in-memory lifecycle state without calling native stop. */
export function resetEmbeddedServerState() {
  adapter = null;
  startPromise = null;
  statusSignal.set("idle");
  urlSignal.set("");
  errorSignal.set("");
}
