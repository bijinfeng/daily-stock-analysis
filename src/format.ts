// Shared numeric/date formatting for every page. Red = up, green = down
// (Chinese market convention); always paired with a sign so colour is never
// the only signal.

export type Direction = "up" | "down" | "flat";

export function directionOf(value: number | null | undefined): Direction {
  if (value === null || value === undefined || !Number.isFinite(value)) return "flat";
  if (value > 0) return "up";
  if (value < 0) return "down";
  return "flat";
}

function fmtFixed(value: number, digits: number): string {
  return value.toLocaleString("en-US", {
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
  });
}

/** Price with thousands separators and fixed decimals (e.g. 1,568.00). */
export function fmtPrice(value: number | null | undefined, digits = 2): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "—";
  return fmtFixed(value, digits);
}

export function fmtPct(value: number | null | undefined, digits = 2): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "—";
  const sign = value > 0 ? "+" : value < 0 ? "-" : "";
  return `${sign}${Math.abs(value).toFixed(digits)}%`;
}

/**
 * Money amount with thousands separators and fixed 2 decimals.
 * `sign: true` prefixes positive values with "+" (negative keep "-").
 */
export function fmtMoney(
  value: number | null | undefined,
  options?: { sign?: boolean; digits?: number },
): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "—";
  const digits = options?.digits ?? 2;
  const sign = options?.sign ? (value > 0 ? "+" : value < 0 ? "-" : "") : value < 0 ? "-" : "";
  return `${sign}${fmtFixed(Math.abs(value), digits)}`;
}

/** Signed amount with explicit "+" / "-" (zero has no sign). */
export function fmtSigned(value: number | null | undefined, digits = 2): string {
  return fmtMoney(value, { sign: true, digits });
}

/** Quantity with thousands separators; whole numbers drop the decimals. */
export function fmtQty(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "—";
  if (Math.abs(value - Math.round(value)) < 1e-9) {
    return Math.round(value).toLocaleString("en-US");
  }
  return value.toLocaleString("en-US", { maximumFractionDigits: 2 });
}

/** Chinese PnL tone: positive = up (red), negative = down (green), zero = flat. */
export function pnlTone(value: number | null | undefined): Direction {
  return directionOf(value);
}

export function fmtAmount(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "—";
  const abs = Math.abs(value);
  if (abs >= 100_000_000) return `${(value / 100_000_000).toFixed(2)} 亿`;
  if (abs >= 10_000) return `${(value / 10_000).toFixed(2)} 万`;
  return fmtFixed(value, 2);
}

export function fmtVolume(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "—";
  if (value >= 100_000_000) return `${(value / 100_000_000).toFixed(2)} 亿`;
  if (value >= 10_000) return `${(value / 10_000).toFixed(2)} 万`;
  return value.toFixed(0);
}

const TZ_SUFFIX_RE = /(Z|[+-]\d{2}:?\d{2})$/i;

/**
 * Parse a backend timestamp into a Date.
 *
 * - Strings with a timezone suffix ("Z", "+08:00", "+0800") are parsed as-is.
 * - Strings without a suffix are UTC (the backend stores naive UTC strings for
 *   tasks, signals, alerts and agent activity).
 * - Date-only strings are handled by callers before this runs.
 */
export function parseTimestamp(value: string): Date | null {
  let text = value.trim().replace(" ", "T");
  // JavaScript Date accepts at most millisecond precision; trim nanoseconds.
  text = text.replace(/(\.\d{3})\d+/, "$1");
  const match = text.match(TZ_SUFFIX_RE);
  if (match) {
    const suffix = match[1];
    if (suffix.length === 5 && !suffix.includes(":")) {
      // "+0800" -> "+08:00"
      text = `${text.slice(0, -5)}${suffix.slice(0, 3)}:${suffix.slice(3)}`;
    }
  } else {
    text = `${text}Z`;
  }
  const date = new Date(text);
  return Number.isNaN(date.getTime()) ? null : date;
}

function pad2(n: number): string {
  return String(n).padStart(2, "0");
}

export function fmtClock(value: string | null | undefined): string {
  if (!value) return "—";
  const date = parseTimestamp(value);
  if (!date) return "—";
  return `${pad2(date.getHours())}:${pad2(date.getMinutes())}`;
}

export function fmtTime(value: string | null | undefined): string {
  if (!value) return "—";
  const date = parseTimestamp(value);
  if (!date) return "—";
  return `${pad2(date.getHours())}:${pad2(date.getMinutes())}:${pad2(date.getSeconds())}`;
}

export function fmtDateTime(value: string | null | undefined): string {
  if (!value) return "—";
  // Date-only values keep their calendar day; timestamps are converted from
  // UTC/offset input to the user's local timezone.
  if (/^\d{4}-\d{2}-\d{2}$/.test(value.trim())) return value.trim();
  const date = parseTimestamp(value);
  if (!date) return "—";
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ${pad2(date.getHours())}:${pad2(date.getMinutes())}:${pad2(date.getSeconds())}`;
}

const SOURCE_LABEL: Record<string, string> = {
  api: "接口创建",
  manual: "手动",
  premarket_scan: "盘前扫描",
  scan: "扫描",
  system: "系统",
  user: "用户",
  agent: "策略问股",
  strategy: "策略",
  import: "导入",
};

export function sourceLabel(value: string | null | undefined): string {
  if (!value) return "—";
  return SOURCE_LABEL[value] ?? value;
}

const SEVERITY_LABEL: Record<string, string> = {
  info: "提示",
  warning: "警告",
  critical: "严重",
};

export function severityLabel(value: string): string {
  return SEVERITY_LABEL[value] ?? value;
}

const ACTION_LABEL: Record<string, string> = {
  buy: "买入",
  add: "加仓",
  hold: "持有",
  wait: "观望",
  reduce: "减仓",
  sell: "卖出",
  avoid: "回避",
};

export function actionLabel(value: string | null | undefined, fallback?: string | null): string {
  if (!value) return fallback || "—";
  return ACTION_LABEL[value] ?? fallback ?? value;
}

const STATUS_LABEL: Record<string, string> = {
  active: "生效中",
  watching: "观察中",
  watch: "观察中",
  triggered: "已触发",
  expired: "已过期",
  invalidated: "已失效",
  closed: "已结束",
  completed: "已完成",
  insufficient: "数据不足",
  pending: "待处理",
  evaluated: "已评估",
  skipped: "已跳过",
  suspended: "已暂停",
};

export function signalStatusLabel(value: string): string {
  return STATUS_LABEL[value] ?? value;
}

const PLAN_QUALITY_LABEL: Record<string, string> = {
  complete: "完整",
  partial: "部分",
  minimal: "简略",
  unknown: "未知",
};

export function planQualityLabel(value: string | null | undefined): string {
  if (!value) return "—";
  return PLAN_QUALITY_LABEL[value] ?? value;
}

export function alertTypeLabel(value: string): string {
  const map: Record<string, string> = {
    price_cross: "价格穿越",
    price_change_percent: "涨跌幅",
    volume_spike: "成交量放大",
    ma_price_cross: "均线穿越",
    rsi_threshold: "RSI 阈值",
    macd_cross: "MACD 交叉",
    kdj_cross: "KDJ 交叉",
    cci_threshold: "CCI 阈值",
    portfolio_stop_loss: "组合止损",
    portfolio_concentration: "持仓集中度",
    portfolio_drawdown: "组合回撤",
    portfolio_price_stale: "行情过期",
    market_light_status: "市场灯号",
    market_light_score_drop: "市场评分下跌",
  };
  return map[value] ?? value;
}

export function pluginStateLabel(state: unknown): string {
  const raw = typeof state === "string" ? state : state && typeof state === "object" ? Object.keys(state as object)[0] ?? "failed" : "unknown";
  const map: Record<string, string> = {
    registered: "已注册",
    disabled: "已禁用",
    initialized: "已初始化",
    running: "运行中",
    stopped: "已停止",
    failed: "失败",
  };
  return map[raw] ?? raw;
}

export function pluginFailureMessage(state: unknown): string | null {
  if (state && typeof state === "object") {
    const failed = (state as Record<string, unknown>).failed;
    if (typeof failed === "string") return failed;
  }
  return null;
}
