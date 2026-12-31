import { Scroll, Text, View, resource, signal } from "nsh";
import { Icon } from "nsh-icon";
import {
  Activity,
  ChevronLeft,
  ChevronRight,
  RefreshCw,
  Search,
  Target,
  TrendingDown,
  TrendingUp,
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
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Field,
  FieldError,
  FieldLabel,
  Sheet,
  SheetContent,
  SheetDescription,
  SheetFooter,
  SheetHeader,
  SheetTitle,
  toast,
  type BadgeVariant,
  type SelectItem,
} from "nsh-ui";
import { Button, Input, Select, Textarea } from "../components/ui";
import {
  createDecisionSignal,
  errorMessage,
  fetchDecisionSignals,
  fetchOutcomeStats,
  fetchSignalFeedback,
  fetchSignalOutcomes,
  isServiceUnavailable,
  putSignalFeedback,
  updateDecisionSignalStatus,
  type DecisionSignal,
  type Page,
  type SignalFeedback,
  type SignalOutcome,
} from "../api";
import {
  DisabledAlert,
  EmptyState,
  MetricCell,
  ErrorAlert,
  LoadingCard,
  PageHeader,
  SectionHeading,
  StatTile,
} from "../components";
import { actionLabel, fmtDateTime, fmtPct, fmtPrice, planQualityLabel, signalStatusLabel } from "../format";

const TRIGGER_SOURCE_LABELS: Record<string, string> = {
  manual: "手动",
  premarket_scan: "盘前扫描",
  intraday_scan: "盘中扫描",
  close_scan: "收盘扫描",
};
const TRIGGER_SOURCE_VALUES: Record<string, string> = {
  手动: "manual",
  盘前扫描: "premarket_scan",
  盘中扫描: "intraday_scan",
  收盘扫描: "close_scan",
};
function normalizeTriggerSource(value: string): string {
  const text = value.trim();
  return TRIGGER_SOURCE_VALUES[text] ?? text;
}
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

const PAGE_SIZE = 12;

const MARKET_ITEMS: SelectItem[] = [
  { value: "", title: "全部市场" },
  { value: "cn", title: "A 股" },
  { value: "hk", title: "港股" },
  { value: "us", title: "美股" },
  { value: "jp", title: "日本" },
  { value: "kr", title: "韩国" },
  { value: "tw", title: "台湾" },
  { value: "au", title: "澳洲" },
];

const ACTION_ITEMS: SelectItem[] = [
  { value: "", title: "全部操作" },
  { value: "buy", title: "买入" },
  { value: "add", title: "加仓" },
  { value: "hold", title: "持有" },
  { value: "reduce", title: "减仓" },
  { value: "sell", title: "卖出" },
  { value: "watch", title: "观望" },
  { value: "avoid", title: "回避" },
  { value: "alert", title: "提醒" },
];

const STATUS_ITEMS: SelectItem[] = [
  { value: "", title: "全部状态" },
  { value: "active", title: "生效中" },
  { value: "expired", title: "已过期" },
  { value: "invalidated", title: "已失效" },
  { value: "closed", title: "已结束" },
  { value: "archived", title: "已归档" },
];

const SOURCE_ITEMS: SelectItem[] = [
  { value: "", title: "全部来源" },
  { value: "analysis", title: "分析报告" },
  { value: "agent", title: "策略问股" },
  { value: "alert", title: "提醒" },
  { value: "market_review", title: "市场复盘" },
  { value: "manual", title: "手动" },
];

const HORIZON_ITEMS: SelectItem[] = [
  { value: "", title: "默认周期" },
  { value: "intraday", title: "盘中" },
  { value: "1d", title: "1 日" },
  { value: "3d", title: "3 日" },
  { value: "5d", title: "5 日" },
  { value: "10d", title: "10 日" },
  { value: "swing", title: "波段" },
  { value: "long", title: "长期" },
];

const CREATE_MARKET_ITEMS = MARKET_ITEMS.filter((item) => item.value !== "");
const CREATE_ACTION_ITEMS = ACTION_ITEMS.filter((item) => item.value !== "");
const CREATE_SOURCE_ITEMS = SOURCE_ITEMS.filter((item) => item.value !== "");

function CreateSignalDialog(props: { onClose: () => void; onCreated: () => void }) {
  const market = signal("cn");
  const stockCode = signal("");
  const stockName = signal("");
  const action = signal("hold");
  const sourceType = signal("manual");
  const triggerSource = signal("手动");
  const horizon = signal("3d");
  const confidence = signal("");
  const score = signal("");
  const reason = signal("");
  const busy = signal(false);
  const errors = signal<Record<string, string>>({});
  const errorOf = (field: string) => () => errors()[field] ?? "";
  const setError = (field: string, message: string) =>
    errors.update((current) => ({ ...current, [field]: message }));
  const clearError = (field: string) =>
    errors.update((current) => {
      if (!(field in current)) return current;
      const next = { ...current };
      delete next[field];
      return next;
    });

  const submit = async () => {
    if (busy()) return;
    const code = stockCode().trim();
    const trigger = triggerSource().trim();
    const nextErrors: Record<string, string> = {};
    if (!code) nextErrors.stockCode = "请输入股票代码";
    if (!trigger) nextErrors.triggerSource = "请输入触发来源";
    const confidenceText = confidence().trim();
    let confidenceValue: number | undefined;
    if (confidenceText) {
      const value = Number(confidenceText);
      if (!Number.isFinite(value) || value < 0 || value > 1) {
        nextErrors.confidence = "置信度必须在 0 到 1 之间";
      } else {
        confidenceValue = value;
      }
    }
    const scoreText = score().trim();
    let scoreValue: number | undefined;
    if (scoreText) {
      const value = Number(scoreText);
      if (!Number.isFinite(value) || value < 0 || value > 100) {
        nextErrors.score = "评分必须在 0 到 100 之间";
      } else {
        scoreValue = Math.round(value);
      }
    }
    errors.set(nextErrors);
    if (Object.keys(nextErrors).length > 0) return;
    busy.set(true);
    try {
      const result = await createDecisionSignal({
        market: market(),
        stock_code: code,
        ...(stockName().trim() ? { stock_name: stockName().trim() } : {}),
        action: action(),
        source_type: sourceType(),
        trigger_source: normalizeTriggerSource(trigger),
        ...(horizon() ? { horizon: horizon() } : {}),
        ...(confidenceValue !== undefined ? { confidence: confidenceValue } : {}),
        ...(scoreValue !== undefined ? { score: scoreValue } : {}),
        ...(reason().trim() ? { reason: reason().trim() } : {}),
      });
      toast(result.created ? "决策信号已创建" : "已更新现有决策信号", {
        kind: "success",
        description: `${result.item.stock_code} · ${actionLabel(result.item.action, result.item.action_label)}`,
      });
      props.onCreated();
      props.onClose();
    } catch (err) {
      const message = errorMessage(err);
      setError("form", message);
      toast("创建决策信号失败", { kind: "error", description: message });
    } finally {
      busy.set(false);
    }
  };

  return (
    <Dialog open={true} onOpenChange={({ open }) => { if (!open) props.onClose(); }}>
      <DialogContent class="sm:max-w-[560px]" accessibilityLabel="新建决策信号对话框">
        <DialogHeader>
          <DialogTitle>新建决策信号</DialogTitle>
          <DialogDescription>
            手动写入一条决策信号，带 * 的为必填项。
          </DialogDescription>
        </DialogHeader>
        <View class="gap-3 py-2">
          <View class="flex-row flex-wrap gap-3">
            <Field class="min-w-[130px] flex-1">
              <FieldLabel><Text>市场</Text></FieldLabel>
              <Select
                items={CREATE_MARKET_ITEMS}
                value={market()}
                onChange={({ value }) => { if (value) market.set(value); }}
                accessibilityLabel="信号市场"
              />
            </Field>
            <Field class="min-w-[170px] flex-[1.4]" invalid={errorOf("stockCode")().length > 0}>
              <FieldLabel><Text>股票代码 *</Text></FieldLabel>
              <Input
                value={stockCode()}
                onChange={({ value }) => { stockCode.set(value); clearError("stockCode"); }}
                placeholder="例如 600519"
                accessibilityLabel="信号股票代码"
              />
              <FieldError>{errorOf("stockCode")()}</FieldError>
            </Field>
            <Field class="min-w-[170px] flex-[1.4]">
              <FieldLabel><Text>股票名称（可选）</Text></FieldLabel>
              <Input
                value={stockName()}
                onChange={({ value }) => stockName.set(value)}
                placeholder="例如 贵州茅台"
                accessibilityLabel="信号股票名称"
              />
            </Field>
          </View>
          <View class="flex-row flex-wrap gap-3">
            <Field class="min-w-[130px] flex-1">
              <FieldLabel><Text>操作</Text></FieldLabel>
              <Select
                items={CREATE_ACTION_ITEMS}
                value={action()}
                onChange={({ value }) => { if (value) action.set(value); }}
                accessibilityLabel="信号操作"
              />
            </Field>
            <Field class="min-w-[130px] flex-1">
              <FieldLabel><Text>来源类型</Text></FieldLabel>
              <Select
                items={CREATE_SOURCE_ITEMS}
                value={sourceType()}
                onChange={({ value }) => { if (value) sourceType.set(value); }}
                accessibilityLabel="信号来源类型"
              />
            </Field>
            <Field class="min-w-[130px] flex-1">
              <FieldLabel><Text>周期</Text></FieldLabel>
              <Select
                items={HORIZON_ITEMS}
                value={horizon()}
                onChange={({ value }) => horizon.set(value ?? "")}
                accessibilityLabel="信号周期"
              />
            </Field>
          </View>
          <Field invalid={errorOf("triggerSource")().length > 0}>
            <FieldLabel><Text>触发来源 *</Text></FieldLabel>
            <Input
              value={triggerSource()}
              onChange={({ value }) => { triggerSource.set(value); clearError("triggerSource"); }}
              placeholder="例如：手动 / 盘前扫描"
              accessibilityLabel="信号触发来源"
            />
            <FieldError>{errorOf("triggerSource")()}</FieldError>
          </Field>
          <View class="flex-row flex-wrap gap-3">
            <Field class="min-w-[130px] flex-1" invalid={errorOf("confidence")().length > 0}>
              <FieldLabel><Text>置信度（0-1）</Text></FieldLabel>
              <Input
                value={confidence()}
                onChange={({ value }) => { confidence.set(value); clearError("confidence"); }}
                placeholder="例如 0.72"
                accessibilityLabel="信号置信度"
              />
              <FieldError>{errorOf("confidence")()}</FieldError>
            </Field>
            <Field class="min-w-[130px] flex-1" invalid={errorOf("score")().length > 0}>
              <FieldLabel><Text>评分（0-100）</Text></FieldLabel>
              <Input
                value={score()}
                onChange={({ value }) => { score.set(value); clearError("score"); }}
                placeholder="例如 80"
                accessibilityLabel="信号评分"
              />
              <FieldError>{errorOf("score")()}</FieldError>
            </Field>
          </View>
          <Field>
            <FieldLabel><Text>理由（可选，{reason().length}/500）</Text></FieldLabel>
            <Textarea
              value={reason()}
              onChange={({ value }) => reason.set(value)}
              placeholder="例如 趋势突破且量能配合"
              accessibilityLabel="信号理由"
              maxLength={500}
              class="min-h-20 max-h-40"
            />
          </Field>
          <If when={errorOf("form")().length > 0}>
            <FieldError>{errorOf("form")()}</FieldError>
          </If>
        </View>
        <DialogFooter>
          <Button variant="outline" onPress={props.onClose} accessibilityLabel="取消新建信号">
            <Text class="text-sm text-current">取消</Text>
          </Button>
          <Button onPress={submit} loading={busy()} accessibilityLabel="提交新建信号">
            <Text class="text-sm text-current">创建信号</Text>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

const MARKET_LABEL: Record<string, string> = {
  cn: "A 股",
  hk: "港股",
  us: "美股",
  jp: "日本",
  kr: "韩国",
  tw: "台湾",
  au: "澳洲",
};

const PHASE_LABEL: Record<string, string> = {
  premarket: "盘前",
  intraday: "盘中",
  lunch_break: "午间休市",
  closing_auction: "集合竞价",
  postmarket: "盘后",
  non_trading: "非交易日",
  unknown: "未知",
};

const PROFILE_LABEL: Record<string, string> = {
  conservative: "稳健",
  balanced: "均衡",
  aggressive: "进取",
  unknown: "未知",
};

const HORIZON_LABEL: Record<string, string> = {
  short: "短期",
  medium: "中期",
  long: "长期",
  intraday: "日内",
  swing: "波段",
  "1d": "1 日",
  "3d": "3 日",
  "5d": "5 日",
  "10d": "10 日",
  "20d": "20 日",
};

const STATUS_TONE: Record<string, BadgeVariant> = {
  active: "success",
  expired: "warning",
  invalidated: "destructive",
  closed: "secondary",
  archived: "secondary",
};

function actionTone(action: string): BadgeVariant {
  if (action === "buy" || action === "add" || action === "sell" || action === "reduce") return "outline";
  return "secondary";
}

function actionClass(action: string): string {
  if (action === "buy" || action === "add") return "border-up/30 bg-up-soft text-up";
  if (action === "sell" || action === "reduce") return "border-down/30 bg-down-soft text-down";
  return "";
}

function horizonLabel(value: string | null): string {
  if (!value) return "—";
  return HORIZON_LABEL[value] ?? value;
}

function entryRange(signal: DecisionSignal): string {
  if (signal.entry_low === null && signal.entry_high === null) return "—";
  if (signal.entry_low !== null && signal.entry_high !== null) {
    return `${fmtPrice(signal.entry_low)} – ${fmtPrice(signal.entry_high)}`;
  }
  return fmtPrice(signal.entry_low ?? signal.entry_high);
}

function fmtScore(value: number | null): string {
  if (value === null || !Number.isFinite(value)) return "—";
  return Number.isInteger(value) ? String(value) : value.toFixed(1);
}

function fmtConfidence(value: number | null): string {
  if (value === null || !Number.isFinite(value)) return "—";
  const pct = value <= 1 ? value * 100 : value;
  return `${pct.toFixed(0)}%`;
}

// ---------------------------------------------------------------------------
// Signal card
// ---------------------------------------------------------------------------

function SignalCard(props: { signal: DecisionSignal; onSelect: () => void }) {
  const signal = () => props.signal;
  const hasPlan = () =>
    signal().entry_low !== null ||
    signal().entry_high !== null ||
    signal().stop_loss !== null ||
    signal().target_price !== null;
  return (
    <View class="h-full gap-3 overflow-hidden rounded-(--radius-md) border border-border bg-card p-4">
      <View class="flex-row flex-wrap items-start justify-between gap-3">
        <View class="min-w-0 flex-1 gap-1">
          <View class="flex-row flex-wrap items-center gap-1.5">
            <Badge variant={actionTone(signal().action)} class={actionClass(signal().action)}>
              {actionLabel(signal().action, signal().action_label)}
            </Badge>
            <Badge variant={STATUS_TONE[signal().status] ?? "secondary"}>
              {signalStatusLabel(signal().status)}
            </Badge>
            <If when={signal().decision_profile}>
              <Badge variant="info">
                画像 {PROFILE_LABEL[signal().decision_profile ?? "unknown"] ?? signal().decision_profile}
              </Badge>
            </If>
          </View>
          <Text class="min-w-0 truncate line-clamp-2 text-base font-semibold text-foreground">
            {signal().stock_name || signal().stock_code}
          </Text>
          <View class="min-w-0 flex-row items-baseline justify-between gap-2">
            <Text class="min-w-0 flex-1 truncate font-mono text-xs text-muted-foreground">
              {signal().stock_code} · {MARKET_LABEL[signal().market] ?? signal().market}
            </Text>
            <Text class="shrink-0 text-xs text-muted-foreground">{fmtLocalDateTime(signal().created_at)}</Text>
          </View>
        </View>
      </View>

      <View class="flex-row flex-wrap gap-3">
        <MetricCell label="评分" value={fmtScore(signal().score)} />
        <MetricCell label="置信度" value={fmtConfidence(signal().confidence)} />
        <MetricCell label="周期" value={horizonLabel(signal().horizon)} />
      </View>

      <If when={hasPlan()}>
        <View class="gap-2 border-t border-border pt-3">
          <MetricCell label="入场区间" value={entryRange(signal())} />
          <View class="flex-row flex-wrap gap-3">
            <MetricCell label="止损" value={fmtPrice(signal().stop_loss)} tone="destructive" />
            <MetricCell label="目标价" value={fmtPrice(signal().target_price)} tone="success" />
          </View>
        </View>
      </If>

      <If when={signal().reason}>
        <Text class="text-sm leading-5 text-muted-foreground">{signal().reason}</Text>
      </If>

      <View class="mt-auto flex-row flex-wrap items-center justify-between gap-2">
        <View class="flex-row flex-wrap items-center gap-1.5">
          <If when={signal().plan_quality}>
            <Badge variant="secondary">计划质量 {planQualityLabel(signal().plan_quality)}</Badge>
          </If>
          <If when={signal().market_phase}>
            <Badge variant="secondary">
              {PHASE_LABEL[signal().market_phase ?? "unknown"] ?? signal().market_phase}
            </Badge>
          </If>
        </View>
        <Button variant="outline" size="sm" onPress={props.onSelect} accessibilityLabel={`查看 ${signal().stock_code} 信号详情`}>
          <Text class="text-sm text-current">详情</Text>
        </Button>
      </View>
    </View>
  );
}

// ---------------------------------------------------------------------------
// Detail sheet
// ---------------------------------------------------------------------------

const STATUS_ACTIONS: { status: string; label: string }[] = [
  { status: "closed", label: "标记已结束" },
  { status: "invalidated", label: "标记已失效" },
  { status: "archived", label: "归档" },
];

const TERMINAL_STATUSES = ["expired", "invalidated", "closed", "archived"];

function OutcomeRow(props: { outcome: SignalOutcome }) {
  const outcome = () => props.outcome;
  const tone = () =>
    outcome().outcome === "hit" ? "success" : outcome().outcome === "miss" ? "destructive" : "warning";
  return (
    <View class="gap-2 rounded-(--radius-sm) border border-border bg-card px-3 py-2.5">
      <View class="mt-auto flex-row flex-wrap items-center justify-between gap-2">
        <View class="flex-row items-center gap-2">
          <Text class="text-sm font-medium text-foreground">{horizonLabel(outcome().horizon)}</Text>
          <Badge variant={outcome().outcome ? tone() : "warning"}>
            {outcome().outcome === "hit"
              ? "命中"
              : outcome().outcome === "miss"
                ? "未命中"
                : outcome().outcome === "neutral"
                  ? "中性"
                  : outcome().eval_status === "completed"
                    ? "已完成"
                    : "数据不足"}
          </Badge>
        </View>
        <Text class="text-xs text-muted-foreground">{outcome().engine_version}</Text>
      </View>
      <View class="flex-row flex-wrap gap-3">
        <MetricCell label="区间收益" value={fmtPct(outcome().stock_return_pct)} />
        <MetricCell label="方向预期" value={outcome().direction_expected ?? "—"} />
        <MetricCell label="无法评估原因" value={outcome().unable_reason ?? "—"} />
      </View>
    </View>
  );
}

function SignalDetailSheet(props: {
  signal: DecisionSignal | null;
  onClose: () => void;
  onChanged: () => void;
}) {
  const outcomesTick = signal(0);
  const feedbackTick = signal(0);
  const saving = signal(false);
  const pending = signal<{ status: string; label: string } | null>(null);
  const feedbackBusy = signal(false);

  const activeId = () => props.signal?.id ?? 0;
  const outcomes = resource(
    () => `${activeId()}|${outcomesTick()}`,
    async (_key, { signal: abort }) =>
      activeId() > 0 ? fetchSignalOutcomes({ signal_id: activeId(), page_size: 50 }, abort) : null,
  );
  const feedback = resource(
    () => `${activeId()}|${feedbackTick()}`,
    async (_key, { signal: abort }) =>
      activeId() > 0 ? fetchSignalFeedback(activeId(), abort) : null,
  );

  const submitFeedback = async (value: "useful" | "not_useful") => {
    if (feedbackBusy()) return;
    feedbackBusy.set(true);
    try {
      await putSignalFeedback(activeId(), { feedback_value: value });
      toast("反馈已保存", { kind: "success" });
      feedbackTick.set(feedbackTick() + 1);
    } catch (err) {
      toast("反馈保存失败", { kind: "error", description: errorMessage(err) });
    } finally {
      feedbackBusy.set(false);
    }
  };

  const changeStatus = async () => {
    const next = pending();
    if (!next || saving()) return;
    saving.set(true);
    try {
      await updateDecisionSignalStatus(activeId(), next.status);
      toast(`已${next.label}`, { kind: "success" });
      pending.set(null);
      props.onChanged();
      props.onClose();
    } catch (err) {
      toast("状态更新失败", { kind: "error", description: errorMessage(err) });
    } finally {
      saving.set(false);
    }
  };

  return (
    <>
      <Sheet open={props.signal !== null} onOpenChange={({ open }) => { if (!open) props.onClose(); }}>
        <SheetContent side="right" class="sm:max-w-[560px] p-0" accessibilityLabel="决策信号详情">
          <If when={props.signal}>
            <SheetHeader class="border-b border-border p-4 pr-12">
              <SheetTitle class="min-w-0">
                <Text class="line-clamp-2 text-base font-semibold text-foreground">
                  {props.signal?.stock_name || props.signal?.stock_code}
                </Text>
              </SheetTitle>
              <View class="flex-row flex-wrap items-center gap-2">
                <Badge variant={actionTone(props.signal?.action ?? "watch")} class={actionClass(props.signal?.action ?? "")}>
                  {actionLabel(props.signal?.action, props.signal?.action_label)}
                </Badge>
                <Badge variant={STATUS_TONE[props.signal?.status ?? "active"] ?? "secondary"}>
                  {signalStatusLabel(props.signal?.status ?? "")}
                </Badge>
              </View>
              <SheetDescription>
                {props.signal?.stock_code} · {MARKET_LABEL[props.signal?.market ?? ""] ?? props.signal?.market} ·
                画像 {PROFILE_LABEL[props.signal?.decision_profile ?? "unknown"] ?? "未知"} · 创建于{" "}
                {fmtLocalDateTime(props.signal?.created_at)}
              </SheetDescription>
            </SheetHeader>

            <Scroll class="flex-1 min-h-0" contentClass="gap-4 p-4">
              <View class="flex-row flex-wrap gap-3">
                <MetricCell label="评分" value={fmtScore(props.signal?.score ?? null)} />
                <MetricCell label="置信度" value={fmtConfidence(props.signal?.confidence ?? null)} />
                <MetricCell label="周期" value={horizonLabel(props.signal?.horizon ?? null)} />
                <MetricCell label="计划质量" value={planQualityLabel(props.signal?.plan_quality)} />
              </View>

              <View class="gap-2 rounded-(--radius-md) border border-border bg-card p-3">
                <Text class="text-xs font-medium text-muted-foreground">交易计划</Text>
                <View class="flex-row flex-wrap gap-3">
                  <MetricCell label="入场区间" value={entryRange(props.signal ?? ({} as DecisionSignal))} />
                  <MetricCell label="止损" value={fmtPrice(props.signal?.stop_loss ?? null)} tone="destructive" />
                  <MetricCell label="目标价" value={fmtPrice(props.signal?.target_price ?? null)} tone="success" />
                </View>
              </View>

              <View class="gap-2">
                <TextBlock label="依据" value={props.signal?.reason} />
                <TextBlock label="催化剂" value={props.signal?.catalyst_summary} />
                <TextBlock label="观察条件" value={props.signal?.watch_conditions} />
                <TextBlock label="风险" value={props.signal?.risk_summary} />
                <TextBlock label="失效条件" value={props.signal?.invalidation} />
              </View>

              <View class="gap-2">
                <SectionHeading
                  title="后验结果"
                  meta={`${outcomes()?.total ?? 0} 条`}
                  action={
                    <Button
                      variant="ghost"
                      size="xs"
                      onPress={() => outcomesTick.set(outcomesTick() + 1)}
                      accessibilityLabel="刷新后验结果"
                    >
                      <Icon icon={RefreshCw} size={12} class="text-current" />
                      <Text class="text-xs text-current">刷新</Text>
                    </Button>
                  }
                />
                <If when={outcomes.error()}>
                  <ErrorAlert
                    title="无法加载后验结果"
                    error={outcomes.error()}
                    onRetry={() => outcomesTick.set(outcomesTick() + 1)}
                  />
                </If>
                <If when={outcomes.loading() && !outcomes()}>
                  <LoadingCard rows={2} label="正在加载后验结果" />
                </If>
                <If when={outcomes() && !outcomes.error()}>
                  <If when={(outcomes()?.items ?? []).length === 0}>
                    <Text class="text-sm text-muted-foreground">尚无后验评估；在评估窗口结束后运行后验任务生成。</Text>
                  </If>
                  <Each of={outcomes()?.items ?? []} key={(item) => item.id}>
                    {(item) => <OutcomeRow outcome={item()} />}
                  </Each>
                </If>
              </View>

              <View class="gap-2">
                <SectionHeading title="信号反馈" meta="用于后续策略校准" />
                <View class="flex-row flex-wrap items-center justify-between gap-2 rounded-(--radius-md) border border-border bg-card p-3">
                  <View class="min-w-0 flex-1 gap-0.5">
                    <Text class="text-sm text-foreground">{feedbackLabel(feedback() ?? null)}</Text>
                    <If when={feedback()?.reason_code}>
                      <Text class="text-xs text-muted-foreground">{feedback()?.reason_code}</Text>
                    </If>
                  </View>
                  <View class="flex-row gap-2">
                    <Button
                      variant={feedback()?.feedback_value === "useful" ? "default" : "outline"}
                      size="sm"
                      loading={feedbackBusy()}
                      onPress={() => submitFeedback("useful")}
                      accessibilityLabel="反馈：有用"
                    >
                      <Icon icon={TrendingUp} size={14} class="text-current" />
                      <Text class="text-sm text-current">有用</Text>
                    </Button>
                    <Button
                      variant={feedback()?.feedback_value === "not_useful" ? "default" : "outline"}
                      size="sm"
                      loading={feedbackBusy()}
                      onPress={() => submitFeedback("not_useful")}
                      accessibilityLabel="反馈：无用"
                    >
                      <Icon icon={TrendingDown} size={14} class="text-current" />
                      <Text class="text-sm text-current">无用</Text>
                    </Button>
                  </View>
                </View>
              </View>
            </Scroll>

            <SheetFooter class="flex-row flex-wrap items-center justify-end gap-2 border-t border-border p-4">
              <If when={props.signal?.status === "active"}>
                <Each of={STATUS_ACTIONS} key={(item) => item.status}>
                  {(item) => (
                    <Button
                      variant="outline"
                      size="sm"
                      onPress={() => pending.set({ status: item().status, label: item().label })}
                      accessibilityLabel={item().label}
                    >
                      <Text class="text-sm text-current">{item().label}</Text>
                    </Button>
                  )}
                </Each>
              </If>
              <If when={TERMINAL_STATUSES.includes(props.signal?.status ?? "")}>
                <Text class="min-w-0 flex-1 text-xs text-muted-foreground">
                  当前为{signalStatusLabel(props.signal?.status ?? "")}状态，属于终态，不可重新激活。
                </Text>
              </If>
              <Button size="sm" onPress={props.onClose}>
                <Text class="text-sm text-current">关闭</Text>
              </Button>
            </SheetFooter>
          </If>
        </SheetContent>
      </Sheet>

      <AlertDialog
        open={pending() !== null}
        onOpenChange={({ open, reason }) => {
          // A select action keeps the dialog open while the request runs;
          // cancel and Escape close it immediately.
          if (!open && reason !== "select") pending.set(null);
        }}
      >
        <AlertDialogContent size="sm">
          <AlertDialogHeader>
            <AlertDialogTitle>确认更新信号状态？</AlertDialogTitle>
            <AlertDialogDescription>
              将把「{props.signal?.stock_name || props.signal?.stock_code}」的信号状态改为「
              {pending()?.label}」，该操作不可撤销，可在列表中按状态筛选查看。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel accessibilityLabel="取消状态更新">
              <Text class="text-sm text-current">取消</Text>
            </AlertDialogCancel>
            <AlertDialogAction accessibilityLabel="确认标记状态" onPress={changeStatus} loading={saving()}>
              <Text class="text-sm text-current">确认</Text>
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}

function feedbackLabel(item: SignalFeedback | null): string {
  if (!item || !item.feedback_value) return "尚未反馈";
  return item.feedback_value === "useful" ? "你标记了：有用" : "你标记了：无用";
}

function TextBlock(props: { label: string; value: string | null | undefined }) {
  return (
    <If when={props.value}>
      <View class="gap-0.5 rounded-(--radius-md) border border-border bg-card px-3 py-2">
        <Text class="text-xs text-muted-foreground">{props.label}</Text>
        <Text class="text-sm leading-5 text-foreground">{props.value}</Text>
      </View>
    </If>
  );
}

// ---------------------------------------------------------------------------
// Page
// ---------------------------------------------------------------------------

export function SignalsPage() {
  const refreshTick = signal(0);
  const page = signal(1);
  const market = signal("");
  const action = signal("");
  const status = signal("");
  const sourceType = signal("");
  const stockCodeInput = signal("");
  const stockCodeQuery = signal("");
  const selected = signal<DecisionSignal | null>(null);
  const createOpen = signal(false);
  let debounceTimer: ReturnType<typeof setTimeout> | undefined;

  const query = () => ({
    market: market() || undefined,
    action: action() || undefined,
    status: status() || undefined,
    source_type: sourceType() || undefined,
    stock_code: stockCodeQuery() || undefined,
  });

  const signals = resource(
    () =>
      `${page()}|${market()}|${action()}|${status()}|${sourceType()}|${stockCodeQuery()}|${refreshTick()}`,
    async (_key, { signal: abort }) =>
      fetchDecisionSignals({ ...query(), page: page(), page_size: PAGE_SIZE }, abort),
  );
  const stats = resource(refreshTick, async (_tick, { signal: abort }) => fetchOutcomeStats({}, abort));

  const items = (): DecisionSignal[] => signals()?.items ?? [];
  const total = () => signals()?.total ?? 0;
  const pages = () => Math.max(1, Math.ceil(total() / PAGE_SIZE));
  const stat = (key: string): number | null => {
    const value = stats()?.[key];
    return typeof value === "number" ? value : null;
  };
  const statPct = (key: string): string => {
    const value = stat(key);
    return value === null ? "—" : `${value.toFixed(2)}%`;
  };

  const applyFilter = (setter: (value: string) => void) => (value: string | null) => {
    setter(value ?? "");
    page.set(1);
  };

  const onStockCodeInput = (value: string) => {
    stockCodeInput.set(value);
    page.set(1);
    if (debounceTimer) clearTimeout(debounceTimer);
    debounceTimer = setTimeout(() => {
      stockCodeQuery.set(stockCodeInput().trim());
    }, 350);
  };

  const commitStockCode = () => {
    if (debounceTimer) clearTimeout(debounceTimer);
    stockCodeQuery.set(stockCodeInput().trim());
    refreshTick.set(refreshTick() + 1);
  };

  const filterCount = () => {
    let count = 0;
    if (market()) count += 1;
    if (action()) count += 1;
    if (status()) count += 1;
    if (sourceType()) count += 1;
    if (stockCodeQuery()) count += 1;
    return count;
  };

  const resetFilters = () => {
    if (debounceTimer) clearTimeout(debounceTimer);
    market.set("");
    action.set("");
    status.set("");
    sourceType.set("");
    stockCodeInput.set("");
    stockCodeQuery.set("");
    page.set(1);
  };

  const refresh = () => refreshTick.set(refreshTick() + 1);

  return (
    <Scroll class="flex-1 min-h-0" contentClass="gap-4 p-4 md:p-6">
      <PageHeader
        title="决策信号"
        description="汇总分析、策略问股与提醒产生的决策信号，跟踪后验结果与反馈。"
        action={
          <View class="flex-row flex-wrap items-center gap-2">
            <Button onPress={() => createOpen.set(true)} accessibilityLabel="新建决策信号">
              <Icon icon={Activity} size={16} class="text-current" />
              <Text class="text-sm text-current">新建信号</Text>
            </Button>
            <Button
              variant="outline"
              onPress={refresh}
              loading={signals.state() === "pending" || signals.state() === "refreshing"}
              accessibilityLabel="刷新决策信号"
            >
              <Icon icon={RefreshCw} size={16} class="text-current" />
              <Text class="text-sm text-current">刷新</Text>
            </Button>
          </View>
        }
      />

      <View class="flex-row flex-wrap gap-3">
        <StatTile
          label="后验样本"
          value={stat("total") === null ? "—" : String(stat("total"))}
          hint="全部已评估信号"
          icon={Activity}
          loading={stats.loading() && !stats()}
        />
        <StatTile
          label="方向命中率"
          value={statPct("hit_rate_pct")}
          hint="命中 / (命中 + 未命中)"
          icon={Target}
          tone={(stat("hit_rate_pct") ?? 0) > 0 ? "success" : "default"}
          loading={stats.loading() && !stats()}
        />
        <StatTile
          label="命中"
          value={stat("hit") === null ? "—" : String(stat("hit"))}
          icon={TrendingUp}
          tone={(stat("hit") ?? 0) > 0 ? "success" : "default"}
          loading={stats.loading() && !stats()}
        />
        <StatTile
          label="未命中"
          value={stat("miss") === null ? "—" : String(stat("miss"))}
          icon={TrendingDown}
          tone={(stat("miss") ?? 0) > 0 ? "destructive" : "default"}
          loading={stats.loading() && !stats()}
        />
        <StatTile
          label="数据不足"
          value={stat("unable") === null ? "—" : String(stat("unable"))}
          hint="窗口未结束或缺少行情"
          tone={(stat("unable") ?? 0) > 0 ? "warning" : "default"}
          loading={stats.loading() && !stats()}
        />
      </View>

      <If when={stats.error() && isServiceUnavailable(stats.error())}>
        <DisabledAlert title="后验统计不可用" onRetry={() => stats.refetch()} />
      </If>

      <View class="flex-row flex-wrap items-end gap-2 rounded-(--radius-md) border border-border bg-card p-3">
        <Field class="min-w-[132px] flex-1">
          <FieldLabel><Text>市场</Text></FieldLabel>
          <Select
            items={MARKET_ITEMS}
            value={market()}
            onChange={({ value }) => applyFilter(market)(value)}
            accessibilityLabel="按市场筛选"
          />
        </Field>
        <Field class="min-w-[132px] flex-1">
          <FieldLabel><Text>操作</Text></FieldLabel>
          <Select
            items={ACTION_ITEMS}
            value={action()}
            onChange={({ value }) => applyFilter(action)(value)}
            accessibilityLabel="按操作筛选"
          />
        </Field>
        <Field class="min-w-[132px] flex-1">
          <FieldLabel><Text>状态</Text></FieldLabel>
          <Select
            items={STATUS_ITEMS}
            value={status()}
            onChange={({ value }) => applyFilter(status)(value)}
            accessibilityLabel="按状态筛选"
          />
        </Field>
        <Field class="min-w-[140px] flex-1">
          <FieldLabel><Text>来源</Text></FieldLabel>
          <Select
            items={SOURCE_ITEMS}
            value={sourceType()}
            onChange={({ value }) => applyFilter(sourceType)(value)}
            accessibilityLabel="按来源筛选"
          />
        </Field>
        <Field class="min-w-[156px] flex-1">
          <FieldLabel><Text>股票代码</Text></FieldLabel>
          <Input
            value={stockCodeInput()}
            onChange={({ value }) => onStockCodeInput(value)}
            onSubmit={commitStockCode}
            placeholder="例如 600519"
            accessibilityLabel="按股票代码筛选"
            cleanable={true}
          />
        </Field>
        <Button variant="outline" onPress={commitStockCode} accessibilityLabel="应用筛选">
          <Icon icon={Search} size={16} class="text-current" />
          <Text class="text-sm text-current">筛选</Text>
        </Button>
        <If when={filterCount() > 0}>
          <Button variant="ghost" onPress={resetFilters} accessibilityLabel="重置筛选">
            <Text class="text-sm text-current">重置筛选</Text>
          </Button>
        </If>
      </View>

      <If when={signals.error()}>
        <If when={isServiceUnavailable(signals.error())}>
          <DisabledAlert title="决策信号不可用" onRetry={() => signals.refetch()} />
        </If>
        <If when={!isServiceUnavailable(signals.error())}>
          <ErrorAlert title="无法加载决策信号" error={signals.error()} onRetry={() => signals.refetch()} />
        </If>
      </If>
      <If when={signals.loading() && !signals()}>
        <LoadingCard rows={4} label="正在加载决策信号" />
      </If>
      <If when={signals() && !signals.error()}>
        <View class="mt-auto flex-row flex-wrap items-center justify-between gap-2">
          <View class="flex-row flex-wrap items-center gap-2">
            <Text class="text-sm text-muted-foreground">共 {total()} 条信号</Text>
            <If when={filterCount() > 0}>
              <Badge variant="info">已筛选 {filterCount()} 项</Badge>
            </If>
          </View>
          <Text class="text-xs text-muted-foreground">第 {page()} / {pages()} 页</Text>
        </View>
        <If when={items().length === 0}>
          <EmptyState
            icon={Activity}
            title="没有符合条件的决策信号"
            description="调整筛选条件，或在完成一次分析后由分析流水线生成信号。"
            action={
              <If when={filterCount() > 0} else={
                <Button variant="outline" size="sm" onPress={refresh}>
                  <Icon icon={RefreshCw} size={14} class="text-current" />
                  <Text class="text-sm text-current">刷新</Text>
                </Button>
              }>
                <Button variant="outline" size="sm" onPress={resetFilters} accessibilityLabel="清除筛选">
                  <Text class="text-sm text-current">清除筛选</Text>
                </Button>
              </If>
            }
          />
        </If>
        <If when={items().length > 0}>
          <View class="grid grid-cols-1 gap-3 md:grid-cols-2 xl:grid-cols-3">
            <Each of={items()} key={(item) => item.id}>
              {(item) => (
                <View class="h-full min-w-0">
                  <SignalCard signal={item()} onSelect={() => selected.set(item())} />
                </View>
              )}
            </Each>
          </View>
        </If>
        <If when={total() > PAGE_SIZE}>
          <View class="flex-row items-center justify-center gap-2">
            <Button
              variant="outline"
              size="sm"
              disabled={page() <= 1}
              onPress={() => page.set(page() - 1)}
              accessibilityLabel="上一页"
            >
              <Icon icon={ChevronLeft} size={14} class="text-current" />
              <Text class="text-sm text-current">上一页</Text>
            </Button>
            <Text class="font-mono text-xs tabular-nums text-muted-foreground">
              {page()} / {pages()}
            </Text>
            <Button
              variant="outline"
              size="sm"
              disabled={page() >= pages()}
              onPress={() => page.set(page() + 1)}
              accessibilityLabel="下一页"
            >
              <Text class="text-sm text-current">下一页</Text>
              <Icon icon={ChevronRight} size={14} class="text-current" />
            </Button>
          </View>
        </If>
      </If>

      <SignalDetailSheet signal={selected()} onClose={() => selected.set(null)} onChanged={refresh} />
      <If when={createOpen()}>
        <CreateSignalDialog onClose={() => createOpen.set(false)} onCreated={refresh} />
      </If>
    </Scroll>
  );
}
