import { openUrl as nativeOpenUrl, signal } from "nsh";
import {
  checkForUpdate as nativeCheckForUpdate,
  downloadUpdate as nativeDownloadUpdate,
  installAndRestart as nativeInstallAndRestart,
  installOnQuit as nativeInstallOnQuit,
  shellInfo as nativeShellInfo,
  type AppUpdate,
  type DownloadUpdateOptions,
  type ShellInfo,
  type UpdateCheckOptions,
  type UpdateProgress,
} from "nsh/updater";

export type { AppUpdate, ShellInfo, UpdateProgress };

/** The native updater operations, behind one seam so tests can replace them. */
export interface UpdaterAdapter {
  checkForUpdate(options?: UpdateCheckOptions | null): Promise<AppUpdate | null>;
  downloadUpdate(
    onProgress?: ((progress: UpdateProgress) => void) | null,
    options?: DownloadUpdateOptions | null,
  ): Promise<void>;
  installAndRestart(): Promise<void>;
  installOnQuit(): Promise<void>;
  openUrl(url: string): Promise<{ opened: boolean }>;
  shellInfo(): ShellInfo;
}

const nativeAdapter: UpdaterAdapter = {
  checkForUpdate: nativeCheckForUpdate,
  downloadUpdate: nativeDownloadUpdate,
  installAndRestart: nativeInstallAndRestart,
  installOnQuit: nativeInstallOnQuit,
  openUrl: nativeOpenUrl,
  shellInfo: nativeShellInfo,
};

let adapter: UpdaterAdapter = nativeAdapter;

/** Replaces any subset of the updater backend; pass null to restore the native one. */
export function setUpdaterAdapter(next: Partial<UpdaterAdapter> | null) {
  adapter = next ? { ...nativeAdapter, ...next } : nativeAdapter;
}

export function resetUpdaterAdapter() {
  adapter = nativeAdapter;
}

/** Update found by the startup check (or a manual check), shown in the shell. */
const discoveredUpdateSignal = signal<AppUpdate | null>(null);
export const discoveredUpdate = () => discoveredUpdateSignal();
export function setDiscoveredUpdate(update: AppUpdate | null) {
  discoveredUpdateSignal.set(update);
}

export function checkForUpdate(locale: string | null = "zh-CN"): Promise<AppUpdate | null> {
  return adapter.checkForUpdate({ locale });
}

export function downloadUpdate(
  onProgress?: ((progress: UpdateProgress) => void) | null,
  abortSignal?: AbortSignal | null,
): Promise<void> {
  return adapter.downloadUpdate(onProgress, { signal: abortSignal ?? null });
}

export function installAndRestart(): Promise<void> {
  return adapter.installAndRestart();
}

export function installOnQuit(): Promise<void> {
  return adapter.installOnQuit();
}

export function openUpdateUrl(url: string): Promise<{ opened: boolean }> {
  return adapter.openUrl(url);
}

export function shellInfo(): ShellInfo | null {
  try {
    return adapter.shellInfo();
  } catch {
    return null;
  }
}

export function currentAppVersion(fallback = "—"): string {
  const version = shellInfo()?.version;
  return version && version.trim() !== "" ? version : fallback;
}

export function formatBytes(bytes: number): string {
  if (bytes >= 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${bytes} B`;
}

export function updateProgressPercent(progress: UpdateProgress | null): number | null {
  if (!progress || !progress.total || progress.total <= 0) return null;
  return Math.max(0, Math.min(100, Math.round((progress.received / progress.total) * 100)));
}

export function formatUpdateProgress(progress: UpdateProgress | null): string {
  if (!progress) return "准备下载…";
  const percent = updateProgressPercent(progress);
  if (percent !== null && progress.total) {
    return `${percent}%（${formatBytes(progress.received)} / ${formatBytes(progress.total)}）`;
  }
  return `已下载 ${formatBytes(progress.received)}`;
}

export function updaterErrorMessage(error: unknown, action = "更新"): string {
  const err = error as { name?: string; code?: string; message?: string } | null;
  const raw = String(err?.message ?? error ?? "");
  if (err?.name === "AbortError" || err?.code === "ABORT_ERR" || /abort/i.test(raw)) {
    return "已取消更新";
  }
  if (/ERR_FEATURE_UNAVAILABLE_ON_PLATFORM|not supported|unavailable on this platform/i.test(raw)) {
    return "当前平台不支持自动更新，请使用下载链接手动安装";
  }
  if (/ERR_NSH_UPDATE_NOT_DOWNLOADED|not downloaded/i.test(raw)) {
    return "更新尚未下载完成，请重新下载后再试";
  }
  if (/ERR_NSH_UPDATE_PERMISSION_REQUIRED|permission/i.test(raw)) {
    return "需要授予安装权限后才能更新";
  }
  if (/checksum|mismatch|verify|invalid manifest/i.test(raw)) {
    return "更新包校验失败，请稍后重试";
  }
  if (/network|timeout|timed out|failed to fetch|fetch failed|ECONN|connection/i.test(raw)) {
    return "网络连接失败，请检查网络后重试";
  }
  if (/[\u4e00-\u9fff]/.test(raw)) return raw;
  console.error("[updater] raw error:", error);
  return `${action}失败，请稍后重试`;
}
