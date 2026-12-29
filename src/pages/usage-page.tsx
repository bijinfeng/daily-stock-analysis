import { Scroll, Text, View, resource, signal } from "nsh";
import { Icon } from "nsh-icon";
import {
  Activity,
  CalendarDays,
  ChartColumn,
  Coins,
  Gauge,
  Info,
  RefreshCw,
} from "nsh-icon-lucide";
import {
  Alert,
  AlertDescription,
  AlertTitle,
  Badge,
  Button,
  Empty,
  EmptyContent,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  Field,
  FieldLabel,
  Select,
  type SelectItem,
} from "nsh-ui";
import { isServiceUnavailable } from "../api";
import { DisabledAlert, ErrorAlert, LoadingCard, PageHeader, StatTile } from "../components";

// ---------------------------------------------------------------------------
// Token 用量数据契约（阶段 4 占位）
//
// 后端 /api/v1/usage/* 尚未实现（见 docs/FRONTEND_BACKEND_CONTRACT.md 的
// 「尚未实现（阶段 4/5）」一节）。在接口落地前，本页不发送任何 /api/v1/usage/*
// 请求，只展示静态空态，避免对不存在的路由产生报错。
//
// 阶段 4 接入时：
//   1. 在 src/api.ts 增加 fetchUsage / fetchUsageSummary 等封装（禁止页面直接 fetch）；
//   2. 把 loadUsage 里的静态快照替换成对应封装调用；
//   3. 保持下面的 UsageReport 字段与后端 serde 输出对齐（后端统一 snake_case）。
// ---------------------------------------------------------------------------

export type UsageRange = "today" | "7d" | "30d";

/** 统计汇总，对应未来 /api/v1/usage/summary 的响应主体。 */
export interface UsageSummary {
  /** 统计窗口内的调用总次数。 */
  calls: number;
  /** 输入 + 输出 Token 总量。 */
  total_tokens: number;
  input_tokens: number;
  output_tokens: number;
  /** 预估成本；具体币种由 currency 给出。 */
  estimated_cost: number;
  /** 成本币种，例如 USD / CNY；接口返回前为空字符串。 */
  currency: string;
}

/** 单个模型在统计窗口内的用量明细。 */
export interface UsageByModel {
  model: string;
  provider?: string | null;
  calls: number;
  input_tokens: number;
  output_tokens: number;
  total_tokens: number;
  estimated_cost: number;
}

/** 页面消费的完整报告：汇总 + 按模型明细。 */
export interface UsageReport {
  summary: UsageSummary;
  items: UsageByModel[];
  range: UsageRange;
  /** 选中的模型；null 表示「全部」。 */
  model: string | null;
  /** 服务端生成时间（RFC 3339）；静态空态为空字符串。 */
  generated_at: string;
}

interface UsageQuery {
  range: UsageRange;
  model: string | null;
}

const RANGE_OPTIONS: SelectItem[] = [
  { value: "today", title: "今日" },
  { value: "7d", title: "近 7 日" },
  { value: "30d", title: "近 30 日" },
];

const MODEL_OPTIONS: SelectItem[] = [
  { value: "all", title: "全部" },
];

const RANGE_LABEL: Record<UsageRange, string> = {
  today: "今日",
  "7d": "近 7 日",
  "30d": "近 30 日",
};

const DEGRADED_MESSAGE = "用量统计接口尚未接入（阶段 4 提供 LLM provider 后启用）";

function emptySummary(): UsageSummary {
  return {
    calls: 0,
    total_tokens: 0,
    input_tokens: 0,
    output_tokens: 0,
    estimated_cost: 0,
    currency: "",
  };
}

/**
 * 当前阶段的静态加载器：不发网络请求，只短暂挂起以展示 Skeleton，然后返回空报告。
 * 说明：返回的 Promise 明确标为 Promise<UsageReport>，阶段 4 可以直接换成
 * `fetchUsage(query, signal)`，页面上的错误态与 503 降级分支已按该契约预留。
 */
async function loadUsage(query: UsageQuery, signal: AbortSignal): Promise<UsageReport> {
  await new Promise<void>((resolve, reject) => {
    const timer = setTimeout(() => resolve(), 260);
    signal.addEventListener(
      "abort",
      () => {
        clearTimeout(timer);
        reject(new DOMException("aborted", "AbortError"));
      },
      { once: true },
    );
  });
  return {
    summary: emptySummary(),
    items: [],
    range: query.range,
    model: query.model,
    generated_at: "",
  };
}

function queryKey(query: UsageQuery): string {
  return `${query.range}|${query.model ?? "all"}`;
}

function fmtCount(value: number): string {
  if (!Number.isFinite(value)) return "—";
  return value.toLocaleString("en-US");
}

function fmtCost(value: number, currency: string): string {
  if (!Number.isFinite(value)) return "—";
  const amount = value.toLocaleString("en-US", {
    minimumFractionDigits: 2,
    maximumFractionDigits: 4,
  });
  return currency ? `${amount} ${currency}` : amount;
}

function EmptyUsage(props: { range: UsageRange; model: string | null; onRetry: () => void }) {
  return (
    <Empty class="border border-dashed border-border">
      <EmptyHeader>
        <EmptyMedia variant="icon">
          <Icon icon={ChartColumn} size={20} class="text-muted-foreground" />
        </EmptyMedia>
        <EmptyTitle>暂无用量记录</EmptyTitle>
        <EmptyDescription>
          {RANGE_LABEL[props.range]}
          {props.model ? ` · 模型 ${props.model}` : " · 全部模型"}
          ：接口接入并产生 LLM 调用后，这里会按模型展示 Token 消耗与预估成本。
        </EmptyDescription>
      </EmptyHeader>
      <EmptyContent>
        <Button variant="outline" size="sm" onPress={props.onRetry} accessibilityLabel="刷新 Token 用量">
          <Icon icon={RefreshCw} size={14} class="text-current" />
          <Text class="text-sm text-current">刷新</Text>
        </Button>
      </EmptyContent>
    </Empty>
  );
}

export function UsagePage() {
  const range = signal<UsageRange>("today");
  const model = signal<string | null>(null);

  const source = (): string => queryKey({ range: range(), model: model() });
  const report = resource(source, async (key, { signal: abort }) => {
    const [rangeValue, modelValue] = key.split("|");
    return loadUsage(
      {
        range: (rangeValue as UsageRange) || "today",
        model: modelValue && modelValue !== "all" ? modelValue : null,
      },
      abort,
    );
  });

  const loading = () => report.loading() || !report();
  const summary = () => report()?.summary ?? emptySummary();
  const items = () => report()?.items ?? [];
  const currency = () => summary().currency;
  const hasUsage = () => items().length > 0 || summary().calls > 0;

  const retry = () => {
    report.refetch();
  };

  const onRangeChange = (value: string | null) => {
    if (value === "today" || value === "7d" || value === "30d") {
      range.set(value);
    }
  };

  const onModelChange = (value: string | null) => {
    model.set(value === "all" || !value ? null : value);
  };

  return (
    <Scroll class="flex-1 min-h-0" contentClass="gap-4 p-4 md:p-6">
      <PageHeader
        title="Token 用量"
        description="查看 LLM 调用次数、Token 消耗与预估成本，用于评估分析任务的用量。"
        badge={<Badge variant="secondary" presentation="dot">阶段 4 接入</Badge>}
      />

      <Alert variant="info" icon="info" role="none">
        <AlertTitle>用量统计尚未启用</AlertTitle>
        <AlertDescription>{DEGRADED_MESSAGE}</AlertDescription>
      </Alert>

      <View class="flex-row flex-wrap items-end gap-2 rounded-(--radius-md) border border-border bg-card p-3">
        <Field class="w-[156px]">
          <FieldLabel>
            <Text>时间范围</Text>
          </FieldLabel>
          <Select
            items={RANGE_OPTIONS}
            value={range()}
            onChange={({ value }) => onRangeChange(value)}
            accessibilityLabel="时间范围"
          />
        </Field>
        <Field class="w-[156px]">
          <FieldLabel>
            <Text>模型</Text>
          </FieldLabel>
          <Select
            items={MODEL_OPTIONS}
            value={model() ?? "all"}
            onChange={({ value }) => onModelChange(value)}
            accessibilityLabel="模型"
          />
        </Field>
        <View class="min-w-[140px] flex-1" />
        <Button
          variant="outline"
          onPress={() => report.refetch()}
          loading={report.state() === "pending" || report.state() === "refreshing"}
          accessibilityLabel="刷新用量"
        >
          <Icon icon={RefreshCw} size={16} class="text-current" />
          <Text class="text-sm text-current">刷新</Text>
        </Button>
      </View>

      <If when={report.error()}>
        <If when={isServiceUnavailable(report.error())}>
          <DisabledAlert title="Token 用量不可用" detail="用量统计服务暂时不可用（HTTP 503）。请确认对应插件已启用后重试。" onRetry={retry} />
        </If>
        <If when={!isServiceUnavailable(report.error())}>
          <ErrorAlert title="无法加载 Token 用量" error={report.error()} onRetry={retry} retryLabel="重试加载 Token 用量" />
        </If>
      </If>

      <View class="flex-row flex-wrap gap-3">
        <StatTile
          label="总调用次数"
          value={fmtCount(summary().calls)}
          hint="请求 LLM 的总次数"
          icon={Activity}
          loading={loading()}
        />
        <StatTile
          label="总 Token"
          value={fmtCount(summary().total_tokens)}
          hint="输入 + 输出"
          icon={Gauge}
          tone="info"
          loading={loading()}
        />
        <StatTile
          label="输入 Token"
          value={fmtCount(summary().input_tokens)}
          hint="Prompt Tokens"
          icon={CalendarDays}
          loading={loading()}
        />
        <StatTile
          label="输出 Token"
          value={fmtCount(summary().output_tokens)}
          hint="Completion Tokens"
          icon={ChartColumn}
          tone="success"
          loading={loading()}
        />
        <StatTile
          label="预估成本"
          value={fmtCost(summary().estimated_cost, currency())}
          hint="按模型单价估算"
          icon={Coins}
          tone="warning"
          loading={loading()}
        />
      </View>

      <View class="gap-2">
        <View class="flex-row flex-wrap items-center justify-between gap-2">
          <View class="min-w-0 flex-row items-baseline gap-2">
            <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>
              用量明细
            </Text>
            <Text class="truncate text-xs text-muted-foreground">
              {RANGE_LABEL[range()]} · {model() ?? "全部模型"}
            </Text>
          </View>
          <Badge variant="secondary">{loading() ? "加载中" : `${items().length} 条`}</Badge>
        </View>

        <If when={loading() && !report.error()}>
          <LoadingCard rows={3} label="正在加载 Token 用量" />
        </If>
        <If when={report() && !report.error() && !loading()}>
          <If when={!hasUsage()}>
            <EmptyUsage range={range()} model={model()} onRetry={retry} />
          </If>
          <If when={hasUsage()}>
            <View class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
              <Each of={items()} key={(item) => item.model}>
                {(item) => (
                  <View class="flex-row flex-wrap items-center gap-3 border-b border-border px-4 py-3 last:border-b-0">
                    <View class="min-w-[180px] flex-1 gap-0.5">
                      <Text class="truncate text-sm font-medium text-foreground">{item().model}</Text>
                      <Text class="truncate text-xs text-muted-foreground">
                        {item().provider ?? "—"}
                      </Text>
                    </View>
                    <View class="items-end gap-0.5">
                      <Text class="font-mono text-sm tabular-nums text-foreground">
                        {fmtCount(item().total_tokens)}
                      </Text>
                      <Text class="text-xs text-muted-foreground">
                        {fmtCount(item().calls)} 次调用
                      </Text>
                    </View>
                    <Text class="font-mono text-sm tabular-nums text-warning">
                      {fmtCost(item().estimated_cost, currency())}
                    </Text>
                  </View>
                )}
              </Each>
            </View>
          </If>
        </If>
      </View>

      <View class="flex-row flex-wrap items-center gap-2">
        <Badge variant="secondary">待接入 · /api/v1/usage/summary</Badge>
        <Badge variant="secondary">待接入 · /api/v1/usage/by-model</Badge>
        <View class="flex-row items-center gap-1">
          <Icon icon={Info} size={12} class="text-muted-foreground" />
          <Text class="text-xs text-muted-foreground">阶段 4 提供 LLM provider 后启用真实数据。</Text>
        </View>
      </View>
    </Scroll>
  );
}
