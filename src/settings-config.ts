import type { ConfigItem, ConfigSchemaField, SchedulerRunResult } from "./api";

/** Match server key masking, and also honor schema metadata before rendering. */
export function isSensitiveConfig(item: ConfigItem, field?: ConfigSchemaField): boolean {
  const key = item.key.toLowerCase();
  return !!item.is_masked || !!field?.secret || field?.type === "secret" ||
    key.includes("token") || key.includes("password") || key.includes("secret") ||
    key.includes("credential") || key.endsWith("_key");
}

export function configInputValue(item: ConfigItem, field?: ConfigSchemaField): string {
  if (isSensitiveConfig(item, field) || item.value === null || item.value === undefined) return "";
  return typeof item.value === "object" ? JSON.stringify(item.value) : String(item.value);
}

export function configDraftValue(item: ConfigItem, field: ConfigSchemaField | undefined, raw: string): string | undefined {
  // Never compare live input with a saved plaintext value: a replacement can
  // share its prefix. Ignore literal masks only when building the request.
  return isSensitiveConfig(item, field) && !raw ? undefined : raw;
}

export function configFailureMessage(error: unknown): string {
  const status = error && typeof error === "object" && "status" in error ? error.status : null;
  switch (status) {
    case 400:
    case 422: return "配置请求被拒绝，请检查字段类型与必填项，修正后重新校验。";
    case 401: return "登录会话已失效，请重新登录后重试。";
    case 403: return "没有访问或修改配置的权限，请联系管理员。";
    case 409: return "配置已被其他会话修改，请刷新后重试";
    case 404: return "当前服务端不支持此配置操作，请检查地址与版本。";
    case 429: return "配置请求过于频繁，请稍后手动重试。";
    case 503: return "配置服务暂不可用（503），请检查服务状态后重试。";
    default: return "请求结果未确认，草稿已保留。写入操作请先刷新核对是否已生效，再决定是否重新提交。";
  }
}

/** Export is unmasked server-side. Store only a redacted preview in UI state.
 * Hide ALL values: neither schema nor key heuristics can classify unknown keys.
 */
export function redactConfigExport(content: string, knownKeys: string[] = []): string {
  const allowed = new Set(knownKeys.map((key) => key.toUpperCase()));
  return content.split(/\r\n|\n|\r/).filter((line) => line.trim()).map((line) => {
    const entry = line.trim().replace(/^export /, "");
    const equals = entry.indexOf("=");
    const key = equals < 0 ? "" : entry.slice(0, equals).trim();
    // Unquoted multiline values can look like KEY=value. Only existing metadata
    // may name a visible key; never promote arbitrary export content to a label.
    if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(key)) return "[已隐藏非配置行]";
    return allowed.has(key.toUpperCase()) ? `${key.toUpperCase()}=••••` : "[已隐藏未识别配置行]";
  }).join("\n");
}

export function schedulerOutcome(result: SchedulerRunResult): { kind: "error" | "accepted" | "completed"; title: string } {
  if (result.accepted !== true || result.error) return { kind: "error", title: "调度执行失败" };
  if (result.finished_at && result.running !== true) return { kind: "completed", title: "调度任务已结束" };
  return { kind: "accepted", title: "调度请求已接受，尚未确认完成" };
}

export function validHealthResponse(value: unknown): boolean {
  return !!value && typeof value === "object" && !Array.isArray(value) &&
    "status" in value && value.status === "ok";
}
