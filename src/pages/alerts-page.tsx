import { Scroll, Text, View, resource, signal } from "nsh";
import { Icon } from "nsh-icon";
import {
  BellRing,
  CircleAlert,
  CircleCheck,
  Clock,
  History,
  Plus,
  RefreshCw,
  Trash2,
} from "nsh-icon-lucide";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Badge,
  Button,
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
  Input,
  Select,
  Switch,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
  toast,
  type SelectItem,
} from "nsh-ui";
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
import { alertTypeLabel, fmtDateTime, fmtPrice, severityLabel } from "../format";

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
    default:
      return "按规则参数触发";
  }
}

/** Builds the parameters object for the selected alert type from form inputs. */
function buildParameters(
  alertType: string,
  direction: string,
  value: string,
  windowText: string,
  slowText: string,
  periodText: string,
): Record<string, unknown> {
  const number = (raw: string) => Number(raw);
  const digits = (raw: string) => Math.round(number(raw));
  switch (alertType) {
    case "price_cross":
      return { direction, price: number(value) };
    case "price_change_percent":
      return { direction: direction === "above" ? "up" : "down", change_pct: number(value) };
    case "volume_spike":
      return { multiplier: number(value) };
    case "ma_price_cross":
      return { direction, window: digits(windowText) };
    case "rsi_threshold":
      return { direction, period: digits(periodText), threshold: number(value) };
    case "macd_cross":
      return {
        direction: direction === "above" ? "bullish_cross" : "bearish_cross",
        fast_period: digits(windowText),
        slow_period: digits(slowText),
        signal_period: digits(periodText),
      };
    case "kdj_cross":
      return { direction: direction === "above" ? "bullish_cross" : "bearish_cross", period: digits(windowText) };
    case "cci_threshold":
      return { direction, period: digits(periodText), threshold: number(value) };
    case "portfolio_stop_loss":
      return { mode: direction === "above" ? "near" : "breach" };
    default:
      return {};
  }
}

function defaultDirection(alertType: string): string {
  if (alertType === "portfolio_stop_loss") return "above";
  return "above";
}

function needsDirection(alertType: string): boolean {
  return alertType !== "volume_spike" && alertType !== "portfolio_stop_loss" &&
    !PORTFOLIO_TYPES.includes(alertType) && !MARKET_TYPES.includes(alertType);
}

function needsValueField(alertType: string): boolean {
  return ["price_cross", "price_change_percent", "volume_spike", "rsi_threshold", "cci_threshold"].includes(alertType);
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
    default:
      return "阈值";
  }
}

const DIRECTION_ITEMS: SelectItem[] = [
  { value: "above", title: "向上 / 高于 / 金叉" },
  { value: "below", title: "向下 / 低于 / 死叉" },
];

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
  const direction = signal(
    (initial?.parameters?.direction as string | undefined) ?? defaultDirection(initial?.alert_type ?? "price_cross"),
  );
  const value = signal(
    String(
      initial?.parameters?.price ??
        initial?.parameters?.change_pct ??
        initial?.parameters?.multiplier ??
        initial?.parameters?.threshold ??
        "",
    ),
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
    errors.set({});
  };

  const submit = async () => {
    if (saving()) return;
    const nextErrors: Record<string, string> = {};
    if (!name().trim()) nextErrors.name = "请输入规则名称";
    if (!target().trim()) nextErrors.target = "请输入目标（股票代码、账户 ID 或市场标识）";
    if (needsValueField(alertType()) && !(Number(value()) > 0)) nextErrors.value = "请输入大于 0 的数值";
    if (needsWindow(alertType()) && !(Number(windowText()) >= 2)) nextErrors.window = "周期至少为 2";
    if (needsSlow(alertType())) {
      if (!(Number(slowText()) >= 2)) nextErrors.slow = "慢线周期至少为 2";
      else if (Number(windowText()) >= Number(slowText())) nextErrors.slow = "快线周期必须小于慢线周期";
    }
    if (needsPeriod(alertType()) && !(Number(periodText()) >= 2)) nextErrors.period = "周期至少为 2";
    errors.set(nextErrors);
    if (Object.keys(nextErrors).length > 0) return;

    const scope = scopeForType(alertType());
    const input: AlertRuleInput = {
      name: name().trim(),
      target_scope: scope,
      target: target().trim(),
      alert_type: alertType(),
      severity: severity(),
      parameters: buildParameters(alertType(), direction(), value(), windowText(), slowText(), periodText()),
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
            规则由 alert-core 插件求值；保存后在列表中启用或试算。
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

          <Field invalid={error("target")().length > 0}>
            <FieldLabel><Text>{scopeForType(alertType()) === "market" ? "市场标识" : "目标"}</Text></FieldLabel>
            <Input
              value={target()}
              onChange={({ value: next }) => { target.set(next); clearError("target"); }}
              placeholder={
                scopeForType(alertType()) === "market"
                  ? "例如 all 或 a_share"
                  : scopeForType(alertType()) === "portfolio_account"
                    ? "例如 1（账户 ID）"
                    : "例如 600519"
              }
              accessibilityLabel="提醒目标"
              maxLength={64}
            />
            <FieldDescription>
              作用域：{SCOPE_LABEL[scopeForType(alertType())] ?? scopeForType(alertType())}
            </FieldDescription>
            <FieldError>{error("target")()}</FieldError>
          </Field>

          <View class="flex-row flex-wrap gap-3">
            <If when={needsDirection(alertType())}>
              <Field class="min-w-[200px] flex-1">
                <FieldLabel><Text>方向</Text></FieldLabel>
                <Select
                  items={DIRECTION_ITEMS}
                  value={direction()}
                  onChange={({ value: next }) => { if (next) direction.set(next); }}
                  accessibilityLabel="提醒方向"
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
      <View class="min-w-[220px] flex-1 gap-1">
        <View class="flex-row flex-wrap items-center gap-2">
          <Text class="truncate text-sm font-medium text-foreground">{rule().name}</Text>
          <Badge variant={SEVERITY_TONE[rule().severity as keyof typeof SEVERITY_TONE] ?? "secondary"}>
            {severityLabel(rule().severity)}
          </Badge>
          <If when={rule().cooldown_active}>
            <Badge variant="warning">冷却中</Badge>
          </If>
        </View>
        <Text class="truncate text-xs text-muted-foreground">
          {alertTypeLabel(rule().alert_type)} · {rule().target} · {describeParameters(rule())}
        </Text>
        <View class="flex-row flex-wrap items-center gap-1.5">
          <Badge variant="secondary">{SCOPE_LABEL[rule().target_scope] ?? rule().target_scope}</Badge>
          <Badge variant="secondary">{rule().source}</Badge>
          <If when={rule().last_triggered_at}>
            <View class="flex-row items-center gap-1">
              <Icon icon={Clock} size={12} class="text-muted-foreground" />
              <Text class="text-xs text-muted-foreground">
                最近触发 {fmtDateTime(rule().last_triggered_at)}
              </Text>
            </View>
          </If>
        </View>
      </View>

      <View class="flex-row items-center gap-1.5">
        <Switch
          checked={rule().enabled}
          disabled={props.busy}
          onChange={({ checked }) => props.onToggle(checked)}
          accessibilityLabel={`启用 ${rule().name}`}
        />
        <Button
          variant="outline"
          size="sm"
          onPress={props.onTest}
          loading={props.busy}
          accessibilityLabel={`试算 ${rule().name}`}
        >
          <Text class="text-sm text-current">试算</Text>
        </Button>
        <Button variant="ghost" size="sm" onPress={props.onEdit} accessibilityLabel={`编辑 ${rule().name}`}>
          <Text class="text-sm text-current">编辑</Text>
        </Button>
        <Button
          variant="ghost"
          size="sm"
          onPress={props.onDelete}
          accessibilityLabel={`删除 ${rule().name}`}
        >
          <Icon icon={Trash2} size={14} class="text-destructive" />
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
        {fmtDateTime(trigger().triggered_at)}
      </Text>
      <Text class="w-[88px] shrink-0 font-mono text-xs text-foreground">{trigger().target}</Text>
      <Badge
        variant={
          trigger().status === "triggered" ? "destructive" : trigger().status === "skipped" ? "secondary" : "success"
        }
      >
        {trigger().status === "triggered" ? "已触发" : trigger().status === "skipped" ? "已跳过" : "未触发"}
      </Badge>
      <Text class="min-w-[180px] flex-1 truncate text-xs text-muted-foreground">
        {trigger().reason ?? "—"}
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
        {fmtDateTime(item().created_at)}
      </Text>
      <Badge variant="secondary">{item().channel}</Badge>
      <Badge variant={item().success ? "success" : "destructive"}>
        {item().success ? "成功" : "失败"}
      </Badge>
      <Text class="min-w-[140px] flex-1 truncate text-xs text-muted-foreground">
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
  const lastTest = signal<{ name: string; summary: string; ok: boolean } | null>(null);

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
      const status = String(result.status ?? result.triggered ?? "完成");
      const ok = Boolean(result.triggered) || status === "triggered" || status === "not_triggered";
      lastTest.set({
        name: rule.name,
        ok,
        summary:
          typeof result.reason === "string"
            ? result.reason
            : typeof result.message === "string"
              ? result.message
              : `试算状态：${status}`,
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
        badge={<Badge variant="secondary" presentation="dot">alert-core</Badge>}
        action={
          <Button onPress={() => form.set({ open: true, editing: null })} accessibilityLabel="新建提醒规则">
            <Icon icon={Plus} size={16} class="text-current" />
            <Text class="text-sm text-current">新建规则</Text>
          </Button>
        }
      />

      <If when={lastTest()}>
        <View
          class={`flex-row items-start gap-2 rounded-(--radius-md) border px-3 py-2 ${lastTest()!.ok ? "border-border bg-muted" : "border-warning bg-warning-soft"}`}
        >
          <Icon
            icon={lastTest()!.ok ? CircleCheck : CircleAlert}
            size={16}
            class={lastTest()!.ok ? "shrink-0 text-muted-foreground" : "shrink-0 text-warning"}
          />
          <View class="min-w-0 flex-1 gap-0.5">
            <Text class="text-sm font-medium text-foreground">试算：{lastTest()!.name}</Text>
            <Text class="text-xs text-muted-foreground">{lastTest()!.summary}</Text>
          </View>
          <Button variant="ghost" size="xs" onPress={() => lastTest.set(null)} accessibilityLabel="关闭试算结果">
            <Text class="text-xs text-current">关闭</Text>
          </Button>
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
                  description="创建价格或指标规则后，alert-core 会在行情更新时求值，并通过已配置的通知渠道送达。"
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
                description="规则被触发或试算后，结果会记录在这里。"
              />
            </If>
            <View class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
              <Each of={triggers()?.items ?? []} key={(item) => item.id}>
                {(item) => <TriggerRow trigger={item()} />}
              </Each>
            </View>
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
            <View class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
              <Each of={notifications()?.items ?? []} key={(item) => item.id}>
                {(item) => <NotificationRow item={item()} />}
              </Each>
            </View>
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
              {pendingDelete()?.name ?? ""} 删除后不可恢复，已有的触发历史会保留。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel accessibilityLabel="取消删除规则">
              <Text class="text-sm text-current">取消</Text>
            </AlertDialogCancel>
            <AlertDialogAction variant="destructive" accessibilityLabel="确认删除规则" onPress={confirmDelete}>
              <Icon icon={Trash2} size={14} class="text-current" />
              <Text class="text-sm text-current">删除</Text>
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </Scroll>
  );
}
