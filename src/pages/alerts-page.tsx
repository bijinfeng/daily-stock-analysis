import { Scroll, Text, View, resource, signal } from "nsh";
import { Icon } from "nsh-icon";
import {
  BellRing,
  CircleAlert,
  CircleCheck,
  Clock,
  History,
  Pencil,
  Play,
  Plus,
  RefreshCw,
  Trash2,
} from "nsh-icon-lucide";
import {
  Accordion,
  AccordionItem,
  AccordionPanel,
  AccordionTrigger,
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Badge,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Field,
  FieldDescription,
  FieldError,
  FieldLabel,
  Tabs,
  TabsContent,
  TabsList,
  toast,
  type SelectItem,
} from "nsh-ui";
import { Button, Input, Select, Switch, TabsTrigger } from "../components/ui";
import {
  createAlertRule,
  deleteAlertRule,
  errorMessage,
  fetchAlertNotifications,
  fetchAlertRules,
  fetchAlertTriggers,
  isServiceUnavailable,
  setAlertRuleEnabled,
  testAlertRule,
  updateAlertRule,
  type AlertNotification,
  type AlertRule,
  type AlertRuleInput,
  type AlertTrigger,
} from "../api";
import { DisabledAlert, EmptyState, ErrorAlert, LoadingCard, PageHeader, SignedNumber } from "../components";
import { alertTypeLabel, fmtDateTime, fmtPrice, severityLabel, sourceLabel } from "../format";

// The API accepts the legacy `price_cross`; the UI speaks in label + direction.
const ALERT_TYPES: { value: string; title: string; hint: string }[] = [
  { value: "price_cross", title: "价格穿越", hint: "价格上穿或下穿设定值" },
  { value: "price_change_percent", title: "涨跌幅", hint: "单日涨跌幅超过阈值" },
  { value: "volume_spike", title: "成交量放大", hint: "成交量超过均量的倍数" },
  { value: "ma_price_cross", title: "均线穿越", hint: "收盘价穿越 N 日均线" },
  { value: "rsi_threshold", title: "RSI 阈值", hint: "RSI 超过或低于阈值" },
  { value: "macd_cross", title: "MACD 交叉", hint: "金叉或死叉" },
  { value: "kdj_cross", title: "KDJ 交叉", hint: "K 线与 D 线交叉" },
  { value: "cci_threshold", title: "CCI 阈值", hint: "CCI 超过或低于阈值" },
  { value: "portfolio_stop_loss", title: "组合止损", hint: "接近或跌破止损线" },
  { value: "portfolio_concentration", title: "持仓集中度", hint: "单一持仓占比过高" },
  { value: "portfolio_drawdown", title: "组合回撤", hint: "账户回撤超过阈值" },
  { value: "portfolio_price_stale", title: "行情过期", hint: "持仓价格长时间未更新" },
  { value: "market_light_status", title: "市场灯号", hint: "市场风险灯号变化" },
  { value: "market_light_score_drop", title: "市场评分下跌", hint: "市场评分单日下滑" },
];

const ALERT_TYPE_ITEMS: SelectItem[] = ALERT_TYPES.map((item) => ({ value: item.value, title: item.title }));

// Which scopes each alert type belongs to, mirroring alert-core validation.
const PORTFOLIO_TYPES = ALERT_TYPES.slice(8, 12).map((item) => item.value);
const MARKET_TYPES = ALERT_TYPES.slice(12).map((item) => item.value);

const SEVERITY_ITEMS: SelectItem[] = [
  { value: "info", title: "提示" },
  { value: "warning", title: "警告" },
  { value: "critical", title: "严重" },
];

const MARKET_LABEL: Record<string, string> = { cn: "A 股", hk: "港股", us: "美股" };
const LIGHT_STATUS_LABEL: Record<string, string> = { red: "红灯", yellow: "黄灯", green: "绿灯" };

function normalizeTimestamp(value: string | null | undefined): string {
  const text = (value ?? "").trim();
  if (!text) return "";
  if (/^\d{4}-\d{2}-\d{2}$/.test(text)) return text;
  if (/^\d{4}-\d{2}-\d{2}[ T]\d{2}:\d{2}(?::\d{2}(?:\.\d+)?)?$/.test(text)) {
    return `${text.replace(" ", "T")}Z`;
  }
  return text;
}
function fmtLocalDateTime(value: string | null | undefined): string {
  return fmtDateTime(normalizeTimestamp(value));
}

function alertTargetLabel(rule: AlertRule): string {
  const target = (rule.target ?? "").trim();
  if (rule.target_scope === "market" || MARKET_TYPES.includes(rule.alert_type)) {
    return MARKET_LABEL[target] ?? target;
  }
  if (rule.target_scope === "portfolio_account") {
    return target ? `账户 ${target}` : "默认账户";
  }
  if (rule.target_scope === "portfolio_holdings") return "持仓";
  if (rule.target_scope === "watchlist") return "自选列表";
  return target;
}

const SCOPE_LABEL: Record<string, string> = {
  single_symbol: "单只股票",
  watchlist: "自选列表",
  portfolio_holdings: "持仓",
  portfolio_account: "账户",
  market: "市场",
};

const SEVERITY_TONE = {
  info: "info",
  warning: "warning",
  critical: "destructive",
} as const;

function scopeForType(alertType: string): string {
  if (PORTFOLIO_TYPES.includes(alertType)) return "portfolio_account";
  if (MARKET_TYPES.includes(alertType)) return "market";
  return "single_symbol";
}

/** Formats the normalized `parameters` bag back into one readable line. */
function describeParameters(rule: AlertRule): string {
  const params = rule.parameters ?? {};
  switch (rule.alert_type) {
    case "price_cross": {
      const dir = params.direction === "below" ? "下穿" : "上穿";
      return `${dir} ${fmtPrice(Number(params.price))}`;
    }
    case "price_change_percent": {
      const dir = params.direction === "down" ? "跌幅达到" : "涨幅达到";
      return `${dir} ${fmtPrice(Number(params.change_pct))}%`;
    }
    case "volume_spike":
      return `成交量超过均量 ${fmtPrice(Number(params.multiplier), 1)} 倍`;
    case "ma_price_cross":
      return `收盘价${params.direction === "below" ? "下穿" : "上穿"} MA${Number(params.window)}`;
    case "rsi_threshold":
      return `RSI(${Number(params.period)}) ${params.direction === "below" ? "低于" : "高于"} ${fmtPrice(Number(params.threshold))}`;
    case "macd_cross": {
      const label = params.direction === "bearish_cross" ? "死叉" : "金叉";
      return `MACD(${Number(params.fast_period)},${Number(params.slow_period)},${Number(params.signal_period)}) ${label}`;
    }
    case "kdj_cross": {
      const label = params.direction === "bearish_cross" ? "死叉" : "金叉";
      return `KDJ(${Number(params.period)}) ${label}`;
    }
    case "cci_threshold":
      return `CCI(${Number(params.period)}) ${params.direction === "below" ? "低于" : "高于"} ${fmtPrice(Number(params.threshold))}`;
    case "portfolio_stop_loss":
      return params.mode === "breach" ? "跌破止损线时提醒" : "接近止损线时提醒";
    case "portfolio_concentration":
      return "持仓集中度超过阈值";
    case "portfolio_drawdown":
      return "组合回撤超过阈值";
    case "portfolio_price_stale":
      return "持仓行情过期";
    case "market_light_status": {
      const statuses = Array.isArray(params.statuses) ? params.statuses.map(String) : [];
      const labels = (statuses.length > 0 ? statuses : ["red", "yellow"]).map((item) => LIGHT_STATUS_LABEL[item] ?? item);
      return labels.join("或");
    }
    case "market_light_score_drop": {
      const minDrop = Number(params.min_drop);
      return Number.isFinite(minDrop) ? `最小跌幅 ${fmtPrice(minDrop, 0)} 分` : "市场评分下跌";
    }
    default:
      return "按规则参数触发";
  }
}

/** Direction-based form values are "above"/"below"; stop-loss uses "near"/"breach". */
function formDirectionFromRule(rule: AlertRule | null): string {
  const alertType = rule?.alert_type ?? "price_cross";
  const params = rule?.parameters ?? {};
  if (alertType === "portfolio_stop_loss") {
    return params.mode === "breach" ? "breach" : "near";
  }
  const raw = params.direction;
  if (alertType === "price_change_percent") return raw === "down" ? "below" : "above";
  if (alertType === "macd_cross" || alertType === "kdj_cross") {
    return raw === "bearish_cross" ? "below" : "above";
  }
  return raw === "below" ? "below" : "above";
}

function alertTypeNeedsDirection(alertType: string): boolean {
  return [
    "price_cross",
    "price_change_percent",
    "ma_price_cross",
    "rsi_threshold",
    "macd_cross",
    "kdj_cross",
    "cci_threshold",
  ].includes(alertType);
}

function directionItemsFor(alertType: string): SelectItem[] {
  switch (alertType) {
    case "price_change_percent":
      return [
        { value: "above", title: "上涨" },
        { value: "below", title: "下跌" },
      ];
    case "rsi_threshold":
    case "cci_threshold":
      return [
        { value: "above", title: "高于" },
        { value: "below", title: "低于" },
      ];
    case "macd_cross":
    case "kdj_cross":
      return [
        { value: "above", title: "金叉" },
        { value: "below", title: "死叉" },
      ];
    case "portfolio_stop_loss":
      return [
        { value: "near", title: "接近止损线" },
        { value: "breach", title: "跌破止损线" },
      ];
    default:
      return [
        { value: "above", title: "上穿" },
        { value: "below", title: "下穿" },
      ];
  }
}

interface RuleParamsInput {
  alertType: string;
  direction: string;
  value: string;
  windowText: string;
  slowText: string;
  periodText: string;
  lightStatus: string;
}

/** Builds the parameters object for the selected alert type from form inputs. */
function buildParameters(input: RuleParamsInput): Record<string, unknown> {
  const { alertType, direction, value, windowText, slowText, periodText, lightStatus } = input;
  const number = (raw: string) => Number(raw);
  const digits = (raw: string) => Math.round(number(raw));
  const requireAboveBelow = (): string => {
    if (direction !== "above" && direction !== "below") {
      throw new Error("请选择有效的方向");
    }
    return direction;
  };
  switch (alertType) {
    case "price_cross":
      return { direction: requireAboveBelow(), price: number(value) };
    case "price_change_percent": {
      const dir = requireAboveBelow();
      return { direction: dir === "above" ? "up" : "down", change_pct: number(value) };
    }
    case "volume_spike":
      return { multiplier: number(value) };
    case "ma_price_cross":
      return { direction: requireAboveBelow(), window: digits(windowText) };
    case "rsi_threshold":
      return { direction: requireAboveBelow(), period: digits(periodText), threshold: number(value) };
    case "macd_cross": {
      const dir = requireAboveBelow();
      return {
        direction: dir === "above" ? "bullish_cross" : "bearish_cross",
        fast_period: digits(windowText),
        slow_period: digits(slowText),
        signal_period: digits(periodText),
      };
    }
    case "kdj_cross": {
      const dir = requireAboveBelow();
      return { direction: dir === "above" ? "bullish_cross" : "bearish_cross", period: digits(windowText) };
    }
    case "cci_threshold":
      return { direction: requireAboveBelow(), period: digits(periodText), threshold: number(value) };
    case "portfolio_stop_loss": {
      if (direction !== "near" && direction !== "breach") {
        throw new Error("请选择止损模式");
      }
      return { mode: direction };
    }
    case "market_light_status":
      return { statuses: lightStatus === "red" ? ["red"] : lightStatus === "yellow" ? ["yellow"] : ["red", "yellow"] };
    case "market_light_score_drop":
      return { min_drop: number(value) };
    default:
      return {};
  }
}

function defaultDirection(alertType: string): string {
  if (alertType === "portfolio_stop_loss") return "near";
  return "above";
}

function needsDirection(alertType: string): boolean {
  return alertTypeNeedsDirection(alertType);
}

function needsStopLossMode(alertType: string): boolean {
  return alertType === "portfolio_stop_loss";
}

function needsValueField(alertType: string): boolean {
  return [
    "price_cross",
    "price_change_percent",
    "volume_spike",
    "rsi_threshold",
    "cci_threshold",
    "market_light_score_drop",
  ].includes(alertType);
}

function needsWindow(alertType: string): boolean {
  return ["ma_price_cross", "macd_cross", "kdj_cross"].includes(alertType);
}

function needsPeriod(alertType: string): boolean {
  return ["rsi_threshold", "cci_threshold", "macd_cross"].includes(alertType);
}

function needsSlow(alertType: string): boolean {
  return alertType === "macd_cross";
}

function needsLightStatus(alertType: string): boolean {
  return alertType === "market_light_status";
}

function valueLabel(alertType: string): string {
  switch (alertType) {
    case "price_cross":
      return "价格阈值（元）";
    case "price_change_percent":
      return "涨跌幅阈值（%）";
    case "volume_spike":
      return "均量倍数";
    case "rsi_threshold":
      return "RSI 阈值（0-100）";
    case "cci_threshold":
      return "CCI 阈值";
    case "market_light_score_drop":
      return "最小跌幅（分）";
    default:
      return "阈值";
  }
}

const MARKET_TARGET_ITEMS: SelectItem[] = [
  { value: "cn", title: "A 股" },
  { value: "hk", title: "港股" },
  { value: "us", title: "美股" },
];

const LIGHT_STATUS_ITEMS: SelectItem[] = [
  { value: "red_yellow", title: "红灯或黄灯" },
  { value: "red", title: "仅红灯" },
  { value: "yellow", title: "仅黄灯" },
];

function isMarketTarget(value: string): boolean {
  return value === "cn" || value === "hk" || value === "us";
}

/** Translates backend evaluation reasons into readable Chinese. */
function readableAlertReason(reason: string | null | undefined): string {
  const text = (reason ?? "").trim();
  if (!text) return "—";
  let match = /^(\S+) price (above|below) ([\d.]+): current = ([\d.]+)$/.exec(text);
  if (match) {
    return `${match[1]} 当前价 ${match[4]}，${match[2] === "above" ? "高于" : "低于"}阈值 ${match[3]}`;
  }
  match = /^(\S+) change (up|down) ([\d.]+)%: current = ([-\d.]+)%$/.exec(text);
  if (match) {
    return `${match[1]} 当前涨跌幅 ${match[4]}%，达到${match[2] === "up" ? "上涨" : "下跌"}阈值 ${match[3]}%`;
  }
  match = /^(\S+) volume ([\d.]+) vs ([\d.]+)x average ([\d.]+)$/.exec(text);
  if (match) {
    return `${match[1]} 成交量 ${match[2]}，超过均量 ${match[3]} 倍（均量 ${match[4]}）`;
  }
  match = /^(\S+) close ([\d.]+) (crossed|did not edge-cross) (above|below) MA(\d+) ([\d.]+)$/.exec(text);
  if (match) {
    const dir = match[4] === "above" ? "上穿" : "下穿";
    return match[3] === "crossed"
      ? `${match[1]} 收盘价 ${match[2]} ${dir} MA${match[5]}（${match[6]}）`
      : `${match[1]} 收盘价 ${match[2]} 未${dir} MA${match[5]}（${match[6]}）`;
  }
  match = /^(\S+) (RSI|CCI)(\d+) ([\d.-]+) (crossed|did not edge-cross) (above|below) ([\d.-]+)$/.exec(text);
  if (match) {
    const trigger = match[6] === "above" ? "上穿" : "下穿";
    return match[5] === "crossed"
      ? `${match[1]} ${match[2]}(${match[3]}) 当前值 ${match[4]}，${trigger}阈值 ${match[7]}`
      : `${match[1]} ${match[2]}(${match[3]}) 当前值 ${match[4]}，未${trigger}阈值 ${match[7]}`;
  }
  match = /^(\S+) MACD(?: DIF\/DEA)? (bullish_cross|bearish_cross): delta = ([-\d.]+)$/.exec(text);
  if (match) {
    const label = match[2] === "bullish_cross" ? "金叉" : "死叉";
    return `${match[1]} MACD 出现${label}（差值 ${match[3]}）`;
  }
  match = /^(\S+) MACD delta ([-\d.]+) did not edge-cross (bullish_cross|bearish_cross)$/.exec(text);
  if (match) {
    const label = match[3] === "bullish_cross" ? "金叉" : "死叉";
    return `${match[1]} MACD 未出现${label}（差值 ${match[2]}）`;
  }
  match = /^(\S+) KDJ(?: K\/D)? (bullish_cross|bearish_cross): delta = ([-\d.]+)$/.exec(text);
  if (match) {
    const label = match[2] === "bullish_cross" ? "金叉" : "死叉";
    return `${match[1]} KDJ 出现${label}（差值 ${match[3]}）`;
  }
  match = /^(\S+) KDJ delta ([-\d.]+) did not edge-cross (bullish_cross|bearish_cross)$/.exec(text);
  if (match) {
    const label = match[3] === "bullish_cross" ? "金叉" : "死叉";
    return `${match[1]} KDJ 未出现${label}（差值 ${match[2]}）`;
  }
  match = /^insufficient data: need (\d+) bars, got (\d+)$/.exec(text);
  if (match) return `数据不足：需要 ${match[1]} 根 K 线，实际 ${match[2]} 根`;
  const exact: Record<string, string> = {
    "No closed daily data available": "暂无已收盘日线数据",
    "No valid realtime price available": "无有效实时价格",
    "No valid realtime change percent available": "无有效实时涨跌幅",
    "volume data unavailable": "缺少成交量数据",
    "insufficient volume history": "成交量历史不足",
    "volume baseline unavailable": "成交量基准不可用",
    "RSI value is not available": "RSI 数值不可用",
    "CCI value is not available": "CCI 数值不可用",
  };
  if (exact[text]) return exact[text];
  if (/^target scope '.*' is evaluated by its owning plugin$/.test(text)) {
    return "该规则由所属插件评估，暂不支持试算";
  }
  if (/^unsupported (runtime )?alert type/.test(text)) return "不支持的提醒类型";
  if (/[\u4e00-\u9fff]/.test(text)) return text;
  return "试算已完成，详细原因见技术详情";
}

function readableMissingReason(reason: string | null | undefined): string {
  const text = (reason ?? "").trim();
  if (!text) return "—";
  if (/[\u4e00-\u9fff]/.test(text)) return text;
  return `缺字段：${text}`;
}

// ---------------------------------------------------------------------------
// Rule form dialog
// ---------------------------------------------------------------------------

interface RuleFormState {
  open: boolean;
  editing: AlertRule | null;
}

function RuleDialog(props: {
  state: () => RuleFormState;
  onClose: () => void;
  onSaved: () => void;
}) {
  // Read the form state through the getter so the dialog always reflects the
  // currently edited rule (the parent conditionally mounts it per open).
  const editing = () => props.state().editing;
  const initial = editing();
  const name = signal(initial?.name ?? "");
  const target = signal(initial?.target ?? "");
  const alertType = signal(initial?.alert_type ?? "price_cross");
  const severity = signal(initial?.severity ?? "warning");
  const direction = signal(formDirectionFromRule(initial));
  const value = signal(
    String(
      initial?.parameters?.price ??
        initial?.parameters?.change_pct ??
        initial?.parameters?.multiplier ??
        initial?.parameters?.threshold ??
        initial?.parameters?.min_drop ??
        "",
    ),
  );
  const lightStatus = signal(
    Array.isArray(initial?.parameters?.statuses) && initial?.parameters?.statuses.length === 1
      ? String(initial?.parameters?.statuses[0])
      : "red_yellow",
  );
  const windowText = signal(
    String(initial?.parameters?.window ?? initial?.parameters?.fast_period ?? initial?.parameters?.period ?? 20),
  );
  const slowText = signal(
    String(initial?.parameters?.slow_period ?? (initial?.alert_type === "macd_cross" ? 26 : "")),
  );
  const periodText = signal(
    String(
      initial?.alert_type === "macd_cross"
        ? initial?.parameters?.signal_period ?? 9
        : initial?.parameters?.period ?? 12,
    ),
  );
  const errors = signal<Record<string, string>>({});
  const saving = signal(false);

  const error = (field: string) => () => errors()[field] ?? "";
  const setError = (field: string, message: string) =>
    errors.update((current) => ({ ...current, [field]: message }));
  const clearError = (field: string) =>
    errors.update((current) => {
      if (!(field in current)) return current;
      const next = { ...current };
      delete next[field];
      return next;
    });

  const onTypeChange = (next: string) => {
    alertType.set(next);
    direction.set(defaultDirection(next));
    windowText.set(next === "macd_cross" ? "12" : "20");
    slowText.set(next === "macd_cross" ? "26" : "");
    periodText.set(next === "macd_cross" ? "9" : sincePeriodDefault(next));
    value.set("");
    lightStatus.set("red_yellow");
    if (MARKET_TYPES.includes(next) && !isMarketTarget(target())) target.set("cn");
    errors.set({});
  };

  const submit = async () => {
    if (saving()) return;
    const nextErrors: Record<string, string> = {};
    if (!name().trim()) nextErrors.name = "请输入规则名称";
    const scope = scopeForType(alertType());
    if (scope === "market") {
      if (!isMarketTarget(target())) nextErrors.target = "请选择市场（A 股 / 港股 / 美股）";
    } else if (!target().trim()) {
      nextErrors.target = "请输入目标（股票代码或账户 ID）";
    }
    if (needsValueField(alertType())) {
      const threshold = Number(value());
      if (!(threshold > 0)) {
        nextErrors.value = alertType() === "market_light_score_drop" ? "最小跌幅必须大于 0" : "请输入大于 0 的数值";
      } else if (alertType() === "rsi_threshold" && (threshold > 100 || !Number.isFinite(threshold))) {
        nextErrors.value = "RSI 阈值必须在 0 到 100 之间";
      } else if (!Number.isFinite(threshold)) {
        nextErrors.value = "请输入有效数值";
      }
    }
    if (needsWindow(alertType()) && !(Number(windowText()) >= 2)) nextErrors.window = "周期至少为 2";
    if (needsSlow(alertType())) {
      if (!(Number(slowText()) >= 2)) nextErrors.slow = "慢线周期至少为 2";
      else if (Number(windowText()) >= Number(slowText())) nextErrors.slow = "快线周期必须小于慢线周期";
    }
    if (needsPeriod(alertType()) && !(Number(periodText()) >= 2)) nextErrors.period = "周期至少为 2";
    errors.set(nextErrors);
    if (Object.keys(nextErrors).length > 0) return;

    let parameters: Record<string, unknown>;
    try {
      parameters = buildParameters({
        alertType: alertType(),
        direction: direction(),
        value: value(),
        windowText: windowText(),
        slowText: slowText(),
        periodText: periodText(),
        lightStatus: lightStatus(),
      });
    } catch (err) {
      const message = err instanceof Error ? err.message : "规则参数无效";
      errors.set({ direction: message });
      toast("保存失败", { kind: "error", description: message });
      return;
    }
    const input: AlertRuleInput = {
      name: name().trim(),
      target_scope: scope,
      target: target().trim(),
      alert_type: alertType(),
      severity: severity(),
      parameters,
    };
    saving.set(true);
    try {
      const targetRule = editing();
      if (targetRule) {
        await updateAlertRule(targetRule.id, input);
        toast("提醒规则已更新", { kind: "success" });
      } else {
        await createAlertRule({ ...input, enabled: true });
        toast("提醒规则已创建", { kind: "success" });
      }
      props.onSaved();
      props.onClose();
    } catch (err) {
      toast(isServiceUnavailable(err) ? "提醒插件已禁用" : "保存失败", {
        kind: "error",
        description: errorMessage(err),
      });
    } finally {
      saving.set(false);
    }
  };

  return (
    <Dialog open={props.state().open} onOpenChange={({ open }) => { if (!open) props.onClose(); }}>
      <DialogContent accessibilityLabel={editing() ? "编辑提醒规则对话框" : "新建提醒规则对话框"}>
        <DialogHeader>
          <DialogTitle>{editing() ? "编辑提醒规则" : "新建提醒规则"}</DialogTitle>
          <DialogDescription>
            保存后可在列表中启用、编辑或试算规则。
          </DialogDescription>
        </DialogHeader>

        <View class="gap-3">
          <Field invalid={error("name")().length > 0}>
            <FieldLabel><Text>规则名称</Text></FieldLabel>
            <Input
              value={name()}
              onChange={({ value: next }) => { name.set(next); clearError("name"); }}
              placeholder="例如 茅台跌破 1600"
              accessibilityLabel="规则名称"
              maxLength={64}
            />
            <FieldError>{error("name")()}</FieldError>
          </Field>

          <Field>
            <FieldLabel><Text>提醒类型</Text></FieldLabel>
            <Select
              items={ALERT_TYPE_ITEMS}
              value={alertType()}
              onChange={({ value: next }) => { if (next) onTypeChange(next); }}
              accessibilityLabel="提醒类型"
              searchable={true}
            />
            <FieldDescription>
              {ALERT_TYPES.find((item) => item.value === alertType())?.hint ?? ""}
            </FieldDescription>
          </Field>

          <If when={scopeForType(alertType()) === "market"}>
            <Field invalid={error("target")().length > 0}>
              <FieldLabel><Text>市场</Text></FieldLabel>
              <Select
                items={MARKET_TARGET_ITEMS}
                value={isMarketTarget(target()) ? target() : "cn"}
                onChange={({ value: next }) => { if (next) { target.set(next); clearError("target"); } }}
                accessibilityLabel="提醒市场"
              />
              <FieldDescription>作用域：市场（A 股 / 港股 / 美股）</FieldDescription>
              <FieldError>{error("target")()}</FieldError>
            </Field>
          </If>
          <If when={scopeForType(alertType()) !== "market"}>
            <Field invalid={error("target")().length > 0}>
              <FieldLabel><Text>目标</Text></FieldLabel>
              <Input
                value={target()}
                onChange={({ value: next }) => { target.set(next); clearError("target"); }}
                placeholder={scopeForType(alertType()) === "portfolio_account" ? "例如 1（账户 ID）" : "例如 600519"}
                accessibilityLabel="提醒目标"
                maxLength={64}
              />
              <FieldDescription>
                作用域：{SCOPE_LABEL[scopeForType(alertType())] ?? scopeForType(alertType())}
              </FieldDescription>
              <FieldError>{error("target")()}</FieldError>
            </Field>
          </If>

          <View class="flex-row flex-wrap gap-3">
            <If when={needsDirection(alertType()) || needsStopLossMode(alertType())}>
              <Field class="min-w-[200px] flex-1" invalid={error("direction")().length > 0}>
                <FieldLabel><Text>{needsStopLossMode(alertType()) ? "触发模式" : "方向"}</Text></FieldLabel>
                <Select
                  items={directionItemsFor(alertType())}
                  value={direction()}
                  onChange={({ value: next }) => { if (next) { direction.set(next); clearError("direction"); } }}
                  accessibilityLabel={needsStopLossMode(alertType()) ? "止损触发模式" : "提醒方向"}
                />
                <FieldError>{error("direction")()}</FieldError>
              </Field>
            </If>
            <If when={needsLightStatus(alertType())}>
              <Field class="min-w-[200px] flex-1">
                <FieldLabel><Text>灯号</Text></FieldLabel>
                <Select
                  items={LIGHT_STATUS_ITEMS}
                  value={lightStatus()}
                  onChange={({ value: next }) => { if (next) lightStatus.set(next); }}
                  accessibilityLabel="市场灯号"
                />
              </Field>
            </If>
            <If when={needsValueField(alertType())}>
              <Field class="min-w-[160px] flex-1" invalid={error("value")().length > 0}>
                <FieldLabel><Text>{valueLabel(alertType())}</Text></FieldLabel>
                <Input
                  value={value()}
                  onChange={({ value: next }) => { value.set(next); clearError("value"); }}
                  placeholder="0.00"
                  accessibilityLabel="阈值"
                />
                <FieldError>{error("value")()}</FieldError>
              </Field>
            </If>
            <If when={needsWindow(alertType())}>
              <Field class="min-w-[140px] flex-1" invalid={error("window")().length > 0}>
                <FieldLabel>
                  <Text>{alertType() === "macd_cross" ? "快线周期" : "均线周期"}</Text>
                </FieldLabel>
                <Input
                  value={windowText()}
                  onChange={({ value: next }) => { windowText.set(next); clearError("window"); clearError("slow"); }}
                  placeholder={alertType() === "macd_cross" ? "12" : "20"}
                  accessibilityLabel="周期"
                />
                <FieldError>{error("window")()}</FieldError>
              </Field>
            </If>
            <If when={needsSlow(alertType())}>
              <Field class="min-w-[140px] flex-1" invalid={error("slow")().length > 0}>
                <FieldLabel>
                  <Text>慢线周期</Text>
                </FieldLabel>
                <Input
                  value={slowText()}
                  onChange={({ value: next }) => { slowText.set(next); clearError("slow"); }}
                  placeholder="26"
                  accessibilityLabel="慢线周期"
                />
                <FieldError>{error("slow")()}</FieldError>
              </Field>
            </If>
            <If when={needsPeriod(alertType())}>
              <Field class="min-w-[140px] flex-1" invalid={error("period")().length > 0}>
                <FieldLabel>
                  <Text>{alertType() === "macd_cross" ? "信号线周期" : "指标周期"}</Text>
                </FieldLabel>
                <Input
                  value={periodText()}
                  onChange={({ value: next }) => { periodText.set(next); clearError("period"); }}
                  placeholder={alertType() === "macd_cross" ? "9" : "12"}
                  accessibilityLabel="指标周期"
                />
                <FieldError>{error("period")()}</FieldError>
              </Field>
            </If>
            <Field class="min-w-[140px] flex-1">
              <FieldLabel><Text>严重级别</Text></FieldLabel>
              <Select
                items={SEVERITY_ITEMS}
                value={severity()}
                onChange={({ value: next }) => { if (next) severity.set(next); }}
                accessibilityLabel="严重级别"
              />
            </Field>
          </View>
        </View>

        <DialogFooter>
          <Button variant="outline" onPress={props.onClose} disabled={saving()}>
            <Text class="text-sm text-current">取消</Text>
          </Button>
          <Button onPress={submit} loading={saving()}>
            <Icon icon={CircleCheck} size={16} class="text-current" />
            <Text class="text-sm text-current">{editing() ? "保存修改" : "创建规则"}</Text>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function sincePeriodDefault(alertType: string): string {
  if (alertType === "macd_cross") return "9";
  return "12";
}

// ---------------------------------------------------------------------------
// Rule row
// ---------------------------------------------------------------------------

function RuleRow(props: {
  rule: AlertRule;
  busy: boolean;
  onToggle: (enabled: boolean) => void;
  onEdit: () => void;
  onTest: () => void;
  onDelete: () => void;
}) {
  const rule = () => props.rule;
  return (
    <View class="flex-row flex-wrap items-start gap-3 border-b border-border px-4 py-3 last:border-b-0">
      <View class="min-w-0 flex-1 gap-1">
        <View class="flex-row flex-wrap items-center gap-2">
          <Text class="min-w-0 max-w-full shrink truncate line-clamp-1 text-sm font-medium text-foreground">
            {rule().name}
          </Text>
          <Badge variant={SEVERITY_TONE[rule().severity as keyof typeof SEVERITY_TONE] ?? "secondary"}>
            {severityLabel(rule().severity)}
          </Badge>
          <If when={rule().cooldown_active}>
            <Badge variant="warning">冷却中</Badge>
          </If>
        </View>
        <Text class="min-w-0 max-w-full shrink truncate line-clamp-1 text-xs text-muted-foreground">
          {alertTypeLabel(rule().alert_type)} · {alertTargetLabel(rule())} · {describeParameters(rule())}
        </Text>
        <View class="flex-row flex-wrap items-center gap-1.5">
          <Badge variant="secondary">{SCOPE_LABEL[rule().target_scope] ?? rule().target_scope}</Badge>
          <Badge variant="secondary">{sourceLabel(rule().source)}</Badge>
          <If when={rule().last_triggered_at}>
            <View class="flex-row items-center gap-1">
              <Icon icon={Clock} size={12} class="text-muted-foreground" />
              <Text class="text-xs text-muted-foreground">
                最近触发 {fmtLocalDateTime(rule().last_triggered_at)}
              </Text>
            </View>
          </If>
        </View>
      </View>

      <View class="flex-row shrink-0 items-center gap-1.5">
        <Switch
          checked={rule().enabled}
          disabled={props.busy}
          onChange={({ checked }) => props.onToggle(checked)}
          accessibilityLabel={`启用 ${rule().name}`}
        />
        <Button
          variant="ghost"
          size="sm"
          onPress={props.onTest}
          loading={props.busy}
          accessibilityLabel={`试算 ${rule().name}`}
        >
          <Icon icon={Play} size={14} class="text-current" />
          <Text class="text-sm text-current">试算</Text>
        </Button>
        <Button variant="ghost" size="sm" onPress={props.onEdit} accessibilityLabel={`编辑 ${rule().name}`}>
          <Icon icon={Pencil} size={14} class="text-current" />
          <Text class="text-sm text-current">编辑</Text>
        </Button>
        <Button
          variant="ghost"
          size="sm"
          onPress={props.onDelete}
          disabled={props.busy}
          accessibilityLabel={`删除 ${rule().name}`}
        >
          <Icon icon={Trash2} size={14} class="text-destructive" />
          <Text class="text-sm text-destructive">删除</Text>
        </Button>
      </View>
    </View>
  );
}

// ---------------------------------------------------------------------------
// History tables
// ---------------------------------------------------------------------------

function TriggerRow(props: { trigger: AlertTrigger }) {
  const trigger = () => props.trigger;
  return (
    <View class="flex-row flex-wrap items-center gap-3 border-b border-border px-4 py-2.5 last:border-b-0">
      <Text class="w-[132px] shrink-0 font-mono text-xs tabular-nums text-muted-foreground">
        {fmtLocalDateTime(trigger().triggered_at)}
      </Text>
      <Text class="w-[88px] shrink-0 font-mono text-xs text-foreground">{MARKET_LABEL[trigger().target] ?? trigger().target}</Text>
      <Badge
        variant={
          trigger().status === "triggered" ? "destructive" : trigger().status === "skipped" ? "secondary" : "success"
        }
      >
        {trigger().status === "triggered" ? "已触发" : trigger().status === "skipped" ? "已跳过" : "未触发"}
      </Badge>
      <Text class="min-w-[180px] flex-1 truncate line-clamp-1 text-xs text-muted-foreground">
        {readableAlertReason(trigger().reason)}
      </Text>
      <SignedNumber value={trigger().observed_value} />
    </View>
  );
}

function NotificationRow(props: { item: AlertNotification }) {
  const item = () => props.item;
  return (
    <View class="flex-row flex-wrap items-center gap-3 border-b border-border px-4 py-2.5 last:border-b-0">
      <Text class="w-[132px] shrink-0 font-mono text-xs tabular-nums text-muted-foreground">
        {fmtLocalDateTime(item().created_at)}
      </Text>
      <Badge variant="secondary">{item().channel}</Badge>
      <Badge variant={item().success ? "success" : "destructive"}>
        {item().success ? "成功" : "失败"}
      </Badge>
      <Text class="min-w-[140px] flex-1 truncate line-clamp-1 text-xs text-muted-foreground">
        {item().error_code ?? `第 ${item().attempt} 次尝试`}
      </Text>
      <Text class="font-mono text-xs tabular-nums text-muted-foreground">
        {item().latency_ms !== null ? `${item().latency_ms} ms` : "—"}
      </Text>
    </View>
  );
}

// ---------------------------------------------------------------------------
// Page
// ---------------------------------------------------------------------------

export function AlertsPage() {
  const tab = signal("rules");
  const refreshTick = signal(0);
  const filterType = signal("all");
  const filterEnabled = signal("all");
  const form = signal<RuleFormState>({ open: false, editing: null });
  const busyId = signal<number | null>(null);
  const pendingDelete = signal<AlertRule | null>(null);
  const testRawOpen = signal<string[]>([]);
  const lastTest = signal<{
    name: string;
    summary: string;
    raw: string;
    statusLabel: string;
    tone: "success" | "secondary" | "destructive";
    ok: boolean;
    at: string;
  } | null>(null);

  const rules = resource(
    () => `${refreshTick()}|${filterType()}|${filterEnabled()}`,
    async (_key, { signal: abort }) => {
      const params: { alert_type?: string; enabled?: boolean; page_size?: number } = { page_size: 100 };
      if (filterType() !== "all") params.alert_type = filterType();
      if (filterEnabled() === "enabled") params.enabled = true;
      if (filterEnabled() === "disabled") params.enabled = false;
      return fetchAlertRules(params, abort);
    },
  );

  const triggers = resource(refreshTick, async (_tick, { signal: abort }) =>
    fetchAlertTriggers({ page_size: 50 }, abort),
  );
  const notifications = resource(refreshTick, async (_tick, { signal: abort }) =>
    fetchAlertNotifications({ page_size: 50 }, abort),
  );

  const items = () => rules()?.items ?? [];
  const total = () => rules()?.total ?? 0;
  const activeCount = () => items().filter((rule) => rule.enabled).length;
  const refresh = () => refreshTick.set(refreshTick() + 1);

  const toggle = async (rule: AlertRule, enabled: boolean) => {
    busyId.set(rule.id);
    try {
      await setAlertRuleEnabled(rule.id, enabled);
      toast(enabled ? "规则已启用" : "规则已停用", { kind: "success" });
      refresh();
    } catch (err) {
      toast("操作失败", { kind: "error", description: errorMessage(err) });
    } finally {
      busyId.set(null);
    }
  };

  const runTest = async (rule: AlertRule) => {
    busyId.set(rule.id);
    try {
      const result = await testAlertRule(rule.id);
      const status = String(result.status ?? result.triggered ?? "");
      const rawMessage =
        typeof result.message === "string"
          ? result.message
          : typeof result.reason === "string"
            ? result.reason
            : "";
      const triggered = Boolean(result.triggered);
      const unsupported = /evaluated by its owning plugin|unsupported (runtime )?alert type/i.test(rawMessage);
      const isSkipped = !unsupported && (status === "skipped" || status === "degraded" || status === "evaluation_error");
      const ok = unsupported || triggered || status === "triggered" || status === "not_triggered";
      const statusLabel = unsupported
        ? "不支持试算"
        : status === "evaluation_error"
          ? "试算出错"
          : isSkipped
            ? "已跳过"
            : triggered || status === "triggered"
              ? "已触发"
              : "未触发";
      lastTest.set({
        name: rule.name,
        ok,
        statusLabel,
        tone:
          unsupported
            ? "secondary"
            : status === "evaluation_error"
              ? "destructive"
              : isSkipped
                ? "secondary"
                : triggered || status === "triggered"
                  ? "destructive"
                  : "success",
        summary: readableAlertReason(rawMessage),
        raw: rawMessage || `试算状态：${status || "未知"}`,
        at: fmtDateTime(new Date().toISOString()),
      });
      toast("试算完成", { kind: "success" });
    } catch (err) {
      toast("试算失败", { kind: "error", description: errorMessage(err) });
    } finally {
      busyId.set(null);
    }
  };

  const confirmDelete = async () => {
    const rule = pendingDelete();
    if (!rule) return;
    busyId.set(rule.id);
    try {
      await deleteAlertRule(rule.id);
      toast("规则已删除", { kind: "success" });
      pendingDelete.set(null);
      refresh();
    } catch (err) {
      toast("删除失败", { kind: "error", description: errorMessage(err) });
    } finally {
      busyId.set(null);
    }
  };

  const enabledItems: SelectItem[] = [
    { value: "all", title: "全部状态" },
    { value: "enabled", title: "已启用" },
    { value: "disabled", title: "已停用" },
  ];
  const typeItems: SelectItem[] = [{ value: "all", title: "全部类型" }, ...ALERT_TYPE_ITEMS];

  return (
    <Scroll class="flex-1 min-h-0" contentClass="gap-4 p-4 md:p-6">
      <PageHeader
        title="提醒"
        description="价格与指标提醒规则、启停、试算与触发历史。"
        action={
          <Button onPress={() => form.set({ open: true, editing: null })} accessibilityLabel="新建提醒规则">
            <Icon icon={Plus} size={16} class="text-current" />
            <Text class="text-sm text-current">新建规则</Text>
          </Button>
        }
      />

      <If when={lastTest()}>
        <View
          class={`gap-2 rounded-(--radius-md) border px-3 py-2 ${lastTest()!.ok ? "border-border bg-muted" : "border-warning bg-warning-soft"}`}
        >
          <View class="flex-row flex-wrap items-start gap-2">
            <Icon
              icon={lastTest()!.ok ? CircleCheck : CircleAlert}
              size={16}
              class={lastTest()!.ok ? "mt-0.5 shrink-0 text-muted-foreground" : "mt-0.5 shrink-0 text-warning"}
            />
            <View class="min-w-0 flex-1 gap-0.5">
              <View class="flex-row flex-wrap items-center gap-2">
                <Text class="text-sm font-medium text-foreground">试算：{lastTest()!.name}</Text>
                <Badge variant={lastTest()!.tone}>{lastTest()!.statusLabel}</Badge>
                <Text class="text-xs text-muted-foreground">{lastTest()!.at}</Text>
              </View>
              <Text class="text-xs text-muted-foreground">{lastTest()!.summary}</Text>
            </View>
            <Button variant="ghost" size="xs" onPress={() => lastTest.set(null)} accessibilityLabel="关闭试算结果">
              <Text class="text-xs text-current">关闭</Text>
            </Button>
          </View>
          <Accordion value={testRawOpen()} onChange={({ value }) => testRawOpen.set(value)}>
            <AccordionItem value="test-raw">
              <AccordionTrigger>技术详情</AccordionTrigger>
              <AccordionPanel>
                <Text class="select-text font-mono text-xs text-muted-foreground">{lastTest()!.raw}</Text>
              </AccordionPanel>
            </AccordionItem>
          </Accordion>
        </View>
      </If>

      <Tabs value={tab()} onChange={({ value }) => tab.set(value)} class="min-h-0 flex-1">
        <View class="flex-row flex-wrap items-center justify-between gap-2 border-b border-border">
          <TabsList variant="line" size="sm" accessibilityLabel="提醒视图">
            <TabsTrigger value="rules">规则</TabsTrigger>
            <TabsTrigger value="triggers">触发历史</TabsTrigger>
            <TabsTrigger value="notifications">通知记录</TabsTrigger>
          </TabsList>
          <View class="flex-row flex-wrap items-center gap-2 pb-1">
            <If when={tab() === "rules"}>
              <Select
                items={typeItems}
                value={filterType()}
                onChange={({ value }) => { if (value) filterType.set(value); }}
                accessibilityLabel="按类型筛选"
                size="sm"
                class="w-[160px]"
                searchable={true}
              />
              <Select
                items={enabledItems}
                value={filterEnabled()}
                onChange={({ value }) => { if (value) filterEnabled.set(value); }}
                accessibilityLabel="按状态筛选"
                size="sm"
                class="w-[120px]"
              />
            </If>
            <Button
              variant="outline"
              size="sm"
              onPress={refresh}
              loading={rules.state() === "pending" || rules.state() === "refreshing"}
              accessibilityLabel="刷新提醒数据"
            >
              <Icon icon={RefreshCw} size={14} class="text-current" />
              <Text class="text-sm text-current">刷新</Text>
            </Button>
          </View>
        </View>

        <TabsContent value="rules" class="min-h-0 flex-1 pt-3">
          <If when={rules.error()}>
            <If when={isServiceUnavailable(rules.error())}>
              <DisabledAlert title="提醒中心不可用" onRetry={() => rules.refetch()} />
            </If>
            <If when={!isServiceUnavailable(rules.error())}>
              <ErrorAlert title="无法加载提醒规则" error={rules.error()} onRetry={() => rules.refetch()} />
            </If>
          </If>
          <If when={rules.loading() && !rules()}>
            <LoadingCard rows={4} label="正在加载提醒规则" />
          </If>
          <If when={rules() && !rules.error()}>
            <View class="gap-3">
              <View class="flex-row flex-wrap items-center gap-2">
                <Badge variant="secondary">共 {total()} 条</Badge>
                <Badge variant="success">启用 {activeCount()}</Badge>
                <Badge variant="secondary">停用 {Math.max(0, total() - activeCount())}</Badge>
              </View>
              <If when={items().length === 0}>
                <EmptyState
                  icon={BellRing}
                  title="还没有提醒规则"
                  description="创建价格或指标规则后，系统会在行情更新时自动检查，并通过已配置的通知渠道送达。"
                  action={
                    <Button size="sm" onPress={() => form.set({ open: true, editing: null })}>
                      <Icon icon={Plus} size={14} class="text-current" />
                      <Text class="text-sm text-current">新建规则</Text>
                    </Button>
                  }
                />
              </If>
              <If when={items().length > 0}>
                <View class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
                  <Each of={items()} key={(rule) => rule.id}>
                    {(rule) => (
                      <RuleRow
                        rule={rule()}
                        busy={busyId() === rule().id}
                        onToggle={(enabled) => toggle(rule(), enabled)}
                        onEdit={() => form.set({ open: true, editing: rule() })}
                        onTest={() => runTest(rule())}
                        onDelete={() => pendingDelete.set(rule())}
                      />
                    )}
                  </Each>
                </View>
              </If>
            </View>
          </If>
        </TabsContent>

        <TabsContent value="triggers" class="min-h-0 flex-1 pt-3">
          <If when={triggers.error()}>
            <ErrorAlert title="无法加载触发历史" error={triggers.error()} onRetry={() => triggers.refetch()} />
          </If>
          <If when={triggers.loading() && !triggers()}>
            <LoadingCard rows={5} label="正在加载触发历史" />
          </If>
          <If when={triggers() && !triggers.error()}>
            <If when={(triggers()?.items ?? []).length === 0}>
              <EmptyState
                icon={History}
                title="暂无触发记录"
                description="规则触发后，结果会记录在这里。"
              />
            </If>
            <If when={(triggers()?.items ?? []).length > 0}>
              <View class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
                <Each of={triggers()?.items ?? []} key={(item) => item.id}>
                  {(item) => <TriggerRow trigger={item()} />}
                </Each>
              </View>
            </If>
          </If>
        </TabsContent>

        <TabsContent value="notifications" class="min-h-0 flex-1 pt-3">
          <If when={notifications.error()}>
            <ErrorAlert
              title="无法加载通知记录"
              error={notifications.error()}
              onRetry={() => notifications.refetch()}
            />
          </If>
          <If when={notifications.loading() && !notifications()}>
            <LoadingCard rows={5} label="正在加载通知记录" />
          </If>
          <If when={notifications() && !notifications.error()}>
            <If when={(notifications()?.items ?? []).length === 0}>
              <EmptyState
                icon={BellRing}
                title="暂无通知发送记录"
                description="每条规则触发后的渠道投递结果（成功、失败、重试次数）会显示在这里。"
              />
            </If>
            <If when={(notifications()?.items ?? []).length > 0}>
              <View class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
                <Each of={notifications()?.items ?? []} key={(item) => item.id}>
                  {(item) => <NotificationRow item={item()} />}
                </Each>
              </View>
            </If>
          </If>
        </TabsContent>
      </Tabs>

      <If when={form().open}>
        <RuleDialog
          state={form}
          onClose={() => form.set({ open: false, editing: null })}
          onSaved={refresh}
        />
      </If>

      <AlertDialog
        open={pendingDelete() !== null}
        onOpenChange={({ open, reason }) => {
          // A select action keeps the dialog open while the delete runs;
          // cancel and Escape close it immediately.
          if (!open && reason !== "select") pendingDelete.set(null);
        }}
      >
        <AlertDialogContent size="sm">
          <AlertDialogHeader>
            <AlertDialogTitle>删除这条提醒规则？</AlertDialogTitle>
            <AlertDialogDescription>
              将删除提醒规则「{pendingDelete()?.name ?? ""}」，删除后不可恢复，已有的触发历史会保留。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel accessibilityLabel="取消删除规则">
              <Text class="text-sm text-current">取消</Text>
            </AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              accessibilityLabel="确认删除规则"
              onPress={confirmDelete}
              loading={pendingDelete() !== null && busyId() === pendingDelete()?.id}
              disabled={pendingDelete() !== null && busyId() === pendingDelete()?.id}
            >
              <Icon icon={Trash2} size={14} class="text-current" />
              <Text class="text-sm text-current">删除</Text>
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </Scroll>
  );
}
