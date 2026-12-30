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

export function fmtPrice(value: number | null | undefined, digits = 2): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "—";
  return value.toFixed(digits);
}

export function fmtPct(value: number | null | undefined, digits = 2): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "—";
  const sign = value > 0 ? "+" : value < 0 ? "-" : "";
  return `${sign}${Math.abs(value).toFixed(digits)}%`;
}

export function fmtAmount(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "—";
  const abs = Math.abs(value);
  if (abs >= 100_000_000) return `${(value / 100_000_000).toFixed(2)} 亿`;
  if (abs >= 10_000) return `${(value / 10_000).toFixed(2)} 万`;
  return value.toFixed(2);
}

export function fmtVolume(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "—";
  if (value >= 100_000_000) return `${(value / 100_000_000).toFixed(2)} 亿`;
  if (value >= 10_000) return `${(value / 10_000).toFixed(2)} 万`;
  return value.toFixed(0);
}

function parseTimestamp(value: string): Date | null {
  // JavaScript Date accepts at most millisecond precision; trim nanoseconds.
  const normalized = value.trim().replace(/(\.\d{3})\d+/, "$1");
  const date = new Date(normalized);
  return Number.isNaN(date.getTime()) ? null : date;
}

export function fmtClock(value: string | null | undefined): string {
  if (!value) return "—";
  const date = parseTimestamp(value);
  if (!date) return "—";
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

export function fmtDateTime(value: string | null | undefined): string {
  if (!value) return "—";
  // Date-only values keep their calendar day; timestamps are converted from
  // UTC/offset input to the user's local timezone.
  if (/^\d{4}-\d{2}-\d{2}$/.test(value.trim())) return value.trim();
  const date = parseTimestamp(value);
  if (!date) {
    return value.replace("T", " ").replace(/(\.\d+)?(Z|[+-]\d{2}:?\d{2})?$/, "").slice(0, 19);
  }
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

const SOURCE_LABEL: Record<string, string> = {
  api: "接口规则",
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
