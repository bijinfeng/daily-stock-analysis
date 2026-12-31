import { Scroll, Text, View, resource, signal } from "nsh";
import { Icon } from "nsh-icon";
import {
  Activity,
  CalendarDays,
  ChartColumn,
  Clock,
  Gauge,
  RefreshCw,
} from "nsh-icon-lucide";
import {
  Badge,
  Empty,
  EmptyContent,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  Field,
  FieldLabel,
  type BadgeVariant,
  type SelectItem,
} from "nsh-ui";
import { Button, Select } from "../components/ui";
import {
  fetchUsageDashboard,
  fetchUsageSummary,
  isServiceUnavailable,
  type UsageCallTypeRow,
  type UsageDashboard,
  type UsageModelRow,
  type UsagePeriod,
  type UsageRecord,
  type UsageSummary,
} from "../api";
import { DisabledAlert, ErrorAlert, LoadingCard, PageHeader, StatTile } from "../components";
import { fmtDateTime } from "../format";

export type { UsageCallTypeRow, UsageDashboard, UsageModelRow, UsagePeriod, UsageRecord, UsageSummary };

const RECENT_LIMIT = 20;

const RANGE_OPTIONS: SelectItem[] = [
  { value: "today", title: "今日" },
  { value: "month", title: "本月" },
  { value: "all", title: "全部" },
];

const RANGE_LABEL: Record<UsagePeriod, string> = {
  today: "今日",
  month: "本月",
  all: "全部",
};

interface UsageReport {
  summary: UsageSummary;
  dashboard: UsageDashboard;
}

function fmtCount(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "—";
  return value.toLocaleString("en-US");
}

function localDateString(date: Date): string {
  const y = date.getFullYear();
  const m = String(date.getMonth() + 1).padStart(2, "0");
  const d = String(date.getDate()).padStart(2, "0");
  return `${y}-${m}-${d}`;
}

function usageRangeHint(period: UsagePeriod, summary: UsageSummary): string {
  const now = new Date();
  const today = localDateString(now);
  if (period === "today") return `${today} 至 ${today}`;
  if (period === "month") return `${localDateString(new Date(now.getFullYear(), now.getMonth(), 1))} 至 ${today}`;
  return `${summary.from_date || "—"} 至 ${summary.to_date || "—"}`;
}

function fmtLatency(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "—";
  return `${value.toLocaleString("en-US")} ms`;
}

function statusTone(status: string): BadgeVariant {
  const normalized = status.toLowerCase();
  if (normalized === "success" || normalized === "ok" || normalized === "completed") return "success";
  if (normalized === "error" || normalized === "failed" || normalized === "failure") return "destructive";
  return "secondary";
}

function callTypeLabel(value: string): string {
  const map: Record<string, string> = {
    agent: "策略问股",
    analysis: "个股分析",
    chat: "对话",
    research: "深度研究",
    screening: "智能选股",
    backtest: "历史回测",
    review: "市场复盘",
    summary: "摘要",
  };
  return map[value.toLowerCase()] ?? value;
}

function providerLabel(value: string | null | undefined): string {
  const raw = (value ?? "").trim();
  if (!raw) return "—";
  const map: Record<string, string> = {
    openai: "OpenAI",
    anthropic: "Anthropic",
    gemini: "Gemini",
    google: "Google",
    ollama: "Ollama",
    deepseek: "DeepSeek",
    qwen: "通义千问",
    moonshot: "Moonshot",
    local_cli: "本地 CLI",
    custom: "自定义",
  };
  return map[raw.toLowerCase()] ?? raw;
}

function usageStatusLabel(status: string): string {
  const normalized = status.toLowerCase();
  if (normalized === "success" || normalized === "ok" || normalized === "completed") return "成功";
  if (normalized === "error" || normalized === "failed" || normalized === "failure") return "失败";
  if (normalized === "pending" || normalized === "running") return "进行中";
  if (normalized === "cancelled" || normalized === "canceled") return "已取消";
  return status;
}

function usageErrorReason(code: string | null | undefined): string {
  const raw = (code ?? "").trim();
  if (!raw) return "";
  const lower = raw.toLowerCase();
  if (/timeout|timed out/.test(lower)) return "请求超时";
  if (/rate.?limit|too many/.test(lower)) return "请求过于频繁";
  if (/auth|unauthor|api.?key|credential|forbidden/.test(lower)) return "鉴权失败，请检查密钥";
  if (/transport|socket|connection.?reset|unreachable|connect|network|dns|tls/.test(lower)) return "网络连接失败";
  if (/upstream|proxy|gateway|server.?error/.test(lower)) return "模型服务暂时不可用";
  if (/bad.?request|invalid.?request|parse.?error|invalid.?response|empty.?response/.test(lower)) return "模型响应异常";
  if (/cancel/.test(lower)) return "调用已取消";
  if (/not.?config|no.?provider|unconfigured|missing/.test(lower)) return "模型服务未配置";
  if (/context|too long|token.?limit/.test(lower)) return "上下文长度超限";
  if (/quota|balance|insufficient/.test(lower)) return "额度不足";
  return raw;
}

function EmptyUsage(props: { range: UsagePeriod; onRetry: () => void }) {
  return (
    <Empty class="border border-dashed border-border">
      <EmptyHeader>
        <EmptyMedia variant="icon">
          <Icon icon={ChartColumn} size={20} class="text-muted-foreground" />
        </EmptyMedia>
        <EmptyTitle>暂无用量记录</EmptyTitle>
        <EmptyDescription>
          {RANGE_LABEL[props.range]}：产生 LLM 调用后，这里会按模型展示 Token 消耗与最近调用记录。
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
  const range = signal<UsagePeriod>("today");
  const source = () => range();
  const report = resource(source, async (period, { signal: abort }): Promise<UsageReport> => {
    const [summary, dashboard] = await Promise.all([
      fetchUsageSummary(period, abort),
      fetchUsageDashboard(period, RECENT_LIMIT, abort),
    ]);
    return { summary, dashboard };
  });

  const loading = () => report.loading() || !report();
  const summary = (): UsageSummary | null => report()?.summary ?? null;
  const byModel = (): UsageModelRow[] => summary()?.by_model ?? [];
  const byCallType = (): UsageCallTypeRow[] => summary()?.by_call_type ?? [];
  const recentCalls = (): UsageRecord[] => report()?.dashboard.recent_calls ?? [];
  const hasUsage = () => {
    const current = summary();
    if (!current) return false;
    return (
      current.total_calls > 0 ||
      byModel().length > 0 ||
      recentCalls().length > 0
    );
  };

  const retry = () => {
    report.refetch();
  };

  const onRangeChange = (value: string | null) => {
    if (value === "today" || value === "month" || value === "all") {
      range.set(value);
    }
  };

  return (
    <Scroll class="flex-1 min-h-0" contentClass="gap-4 p-4 md:p-6">
      <PageHeader
        title="Token 用量"
        description="查看 LLM 调用次数、Token 消耗与最近调用记录，用于评估分析任务的用量。"
      />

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
        <View class="min-w-[140px] flex-1" />
        <Button
          variant="outline"
          onPress={retry}
          loading={report.state() === "pending" || report.state() === "refreshing"}
          accessibilityLabel="刷新用量"
        >
          <Icon icon={RefreshCw} size={16} class="text-current" />
          <Text class="text-sm text-current">刷新</Text>
        </Button>
      </View>

      <If when={report.error()}>
        <If when={isServiceUnavailable(report.error())}>
          <DisabledAlert
            title="Token 用量不可用"
            detail="用量统计暂不可用，请稍后重试。"
            onRetry={retry}
          />
        </If>
        <If when={!isServiceUnavailable(report.error())}>
          <ErrorAlert
            title="无法加载 Token 用量"
            error={report.error()}
            onRetry={retry}
            retryLabel="重试加载 Token 用量"
          />
        </If>
      </If>

      <If when={loading() && !report.error()}>
        <LoadingCard rows={4} label="正在加载 Token 用量" />
      </If>

      <If when={report() && !report.error()}>
        <If when={!hasUsage()}>
          <EmptyUsage range={range()} onRetry={retry} />
        </If>
        <If when={hasUsage()}>
          <View class="gap-4">
            <View class="flex-row flex-wrap gap-3">
              <StatTile
                label="总调用次数"
                value={fmtCount(summary()!.total_calls)}
                hint={usageRangeHint(range(), summary()!)}
                icon={Activity}
              />
              <StatTile
                label="总 Token"
                value={fmtCount(summary()!.total_tokens)}
                hint="输入 + 输出"
                icon={Gauge}
                tone="info"
              />
              <StatTile
                label="输入 Token"
                value={fmtCount(summary()!.total_prompt_tokens)}
                hint="提示词"
                icon={CalendarDays}
              />
              <StatTile
                label="输出 Token"
                value={fmtCount(summary()!.total_completion_tokens)}
                hint="生成内容"
                icon={ChartColumn}
                tone="success"
              />
            </View>

            <View class="gap-2">
              <View class="flex-row flex-wrap items-center justify-between gap-2">
                <View class="min-w-0 flex-row items-baseline gap-2">
                  <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>
                    按模型统计
                  </Text>
                  <Text class="truncate text-xs text-muted-foreground">
{RANGE_LABEL[range()]}
                  </Text>
                </View>
                <Text class="text-xs text-muted-foreground">共 {byModel().length} 个模型</Text>
              </View>
              <If when={byModel().length === 0}>
                <Text class="text-xs text-muted-foreground">该时间范围内暂无按模型统计数据。</Text>
              </If>
              <If when={byModel().length > 0}>
                <View class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
                  <View class="flex-row flex-wrap items-center gap-2 border-b border-border bg-muted px-4 py-2">
                    <Text class="min-w-[160px] flex-1 text-xs font-medium text-muted-foreground">模型</Text>
                    <Text class="w-[72px] text-right text-xs font-medium text-muted-foreground">调用</Text>
                    <Text class="w-[96px] text-right text-xs font-medium text-muted-foreground">输入</Text>
                    <Text class="w-[96px] text-right text-xs font-medium text-muted-foreground">输出</Text>
                    <Text class="w-[108px] text-right text-xs font-medium text-muted-foreground">总 Token</Text>
                    <Text class="w-[108px] text-right text-xs font-medium text-muted-foreground">单次峰值</Text>
                  </View>
                  <Each of={byModel()} key={(item, index) => `${index}-${item.model}`}>
                    {(item) => (
                      <View class="flex-row flex-wrap items-center gap-2 border-b border-border px-4 py-3 last:border-b-0">
                        <Text class="min-w-[160px] flex-1 truncate text-sm font-medium text-foreground">
                          {item().model}
                        </Text>
                        <Text class="w-[72px] text-right font-mono text-sm tabular-nums text-foreground">
                          {fmtCount(item().calls)}
                        </Text>
                        <Text class="w-[96px] text-right font-mono text-sm tabular-nums text-muted-foreground">
                          {fmtCount(item().prompt_tokens)}
                        </Text>
                        <Text class="w-[96px] text-right font-mono text-sm tabular-nums text-muted-foreground">
                          {fmtCount(item().completion_tokens)}
                        </Text>
                        <Text class="w-[108px] text-right font-mono text-sm tabular-nums text-foreground">
                          {fmtCount(item().total_tokens)}
                        </Text>
                        <Text class="w-[108px] text-right font-mono text-sm tabular-nums text-muted-foreground">
                          {fmtCount(item().max_total_tokens)}
                        </Text>
                      </View>
                    )}
                  </Each>
                </View>
              </If>
            </View>

            <If when={byCallType().length > 0}>
              <View class="gap-2">
                <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>
                  按调用类型
                </Text>
                <View class="flex-row flex-wrap gap-2">
                  <Each of={byCallType()} key={(item) => item.call_type}>
                    {(item) => (
                      <View class="gap-1 rounded-(--radius-md) border border-border bg-card px-3 py-2">
                        <Text class="text-xs text-muted-foreground">{callTypeLabel(item().call_type)}</Text>
                        <Text class="font-mono text-sm tabular-nums text-foreground">
                          {fmtCount(item().calls)} 次 · {fmtCount(item().total_tokens)} Token
                        </Text>
                      </View>
                    )}
                  </Each>
                </View>
              </View>
            </If>

            <View class="gap-2">
              <View class="flex-row flex-wrap items-center justify-between gap-2">
                <View class="min-w-0 flex-row items-baseline gap-2">
                  <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>
                    最近调用
                  </Text>
                  <Text class="truncate text-xs text-muted-foreground">
                    显示最近 {RECENT_LIMIT} 条
                  </Text>
                </View>
              </View>
              <If when={recentCalls().length === 0}>
                <Text class="text-xs text-muted-foreground">该时间范围内暂无最近调用记录。</Text>
              </If>
              <If when={recentCalls().length > 0}>
                <View class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
                  <Each of={recentCalls()} key={(item) => String(item.id)}>
                    {(item) => (
                      <View class="flex-row flex-wrap items-center gap-3 border-b border-border px-4 py-3 last:border-b-0">
                        <View class="min-w-[190px] flex-1 gap-0.5">
                          <View class="flex-row flex-wrap items-center gap-1.5">
                            <Text class="truncate text-sm font-medium text-foreground">
                              {item().model}
                            </Text>
                            <Badge variant={statusTone(item().status)}>{usageStatusLabel(item().status)}</Badge>
                          </View>
                          <Text class="truncate text-xs text-muted-foreground">
                            {callTypeLabel(item().call_type)} · {providerLabel(item().provider)}
                            {item().stock_code ? ` · ${item().stock_code}` : ""}
                          </Text>
                          <If when={statusTone(item().status) === "destructive"}>
                            <Text class="truncate line-clamp-1 text-xs text-destructive">
                              失败原因：{usageErrorReason(item().error_code) || "未提供错误码"}
                            </Text>
                          </If>
                          <View class="flex-row items-center gap-1">
                            <Icon icon={Clock} size={12} class="text-muted-foreground" />
                            <Text class="truncate font-mono text-xs text-muted-foreground">
                              {fmtDateTime(item().called_at)}
                            </Text>
                          </View>
                        </View>
                        <View class="items-end gap-0.5">
                          <Text class="font-mono text-sm tabular-nums text-foreground">
                            {fmtCount(item().total_tokens)} Token
                          </Text>
                          <Text class="text-xs text-muted-foreground">
                            {fmtCount(item().prompt_tokens)} / {fmtCount(item().completion_tokens)} ·{" "}
                            {fmtLatency(item().latency_ms)}
                          </Text>
                        </View>
                      </View>
                    )}
                  </Each>
                </View>
              </If>
            </View>
          </View>
        </If>
      </If>

    </Scroll>
  );
}
