import { Scroll, Text, View, platform, resource, signal, windowSize, type ViewRef } from "nsh";
import { Icon } from "nsh-icon";
import {
  Bot,
  ChevronDown,
  CircleAlert,
  Clock,
  Plus,
  RefreshCw,
  Sparkles,
  Trash2,
} from "nsh-icon-lucide";
import {
  Alert,
  AlertDescription,
  AlertTitle,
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
  DropdownMenu,
  DropdownMenuItem,
  Field,
  FieldError,
  FieldLabel,
  type SelectItem,
  Sheet,
  SheetContent,
  SheetHeader,
  SheetTitle,
  ToggleGroup,
  toast,
} from "nsh-ui";
import { Button, Input, Select, Switch, Textarea, ToggleGroupItem } from "../components/ui";
import { fmtDateTime } from "../format";
import {
  A2uiStore,
  A2uiSurface,
  BASIC_CATALOG_V1_ID,
  Catalog,
  buildV10BasicCatalogDocument,
  createBasicCatalogRegistry,
} from "../../vendor/a2ui-nsh/src/index";
import {
  createAgentRun,
  createAgentStrategy,
  deleteAgentSession,
  deleteAgentStrategy,
  errorMessage,
  exportAgentSession,
  fetchAgentRun,
  fetchAgentSkills,
  fetchAgentSessions,
  fetchAgentSessionMessages,
  fetchAgentStatus,
  fetchAgentStrategies,
  isServiceUnavailable,
  orchestrateAgent,
  researchAgent,
  streamRun,
  type AgentChatMessage,
  type AgentResearchResult,
  type AgentOrchestrateRound,
  type AgentStreamEvent,
  type AgentStrategy,
} from "../api";
import {
  DisabledAlert,
  EmptyState,
  ErrorAlert,
  LoadingCard,
  PageHeader,
  SectionHeading,
} from "../components";

interface ToolTraceItem {
  id: string;
  name: string;
  args: string;
  result: string;
  done: boolean;
}

interface ChatTurn {
  id: number;
  role: string;
  content: string;
  streaming?: boolean;
  tools: ToolTraceItem[];
  rounds?: AgentOrchestrateRound[];
  a2ui?: A2uiStore;
  a2uiError?: string | null;
}

const A2UI_REGISTRY = createBasicCatalogRegistry(BASIC_CATALOG_V1_ID);

let turnSeq = 0;

function createA2uiStore(): A2uiStore {
  return new A2uiStore({
    catalogs: [Catalog.fromJson(buildV10BasicCatalogDocument())],
    strictMode: true,
  });
}

/**
 * Localize the backend's A2UI summary card: its data model holds raw labels
 * ("strategy", "backend" as provider/model, "Tokens: X in / Y out / Z total").
 * Rewrite them into labelled Chinese values before the surface renders.
 */
function localizeA2uiContent(content: unknown): unknown {
  try {
    const root = typeof content === "string" ? JSON.parse(content) : content;
    if (!root || typeof root !== "object") return content;
    const create = (root as Record<string, unknown>).createSurface;
    if (!create || typeof create !== "object") return content;
    const model = (create as Record<string, unknown>).dataModel;
    if (!model || typeof model !== "object") return content;
    const m = { ...(model as Record<string, unknown>) };
    if (typeof m.strategy === "string" && m.strategy) m.strategy = `方向 ${m.strategy}`;
    if (typeof m.stock === "string" && m.stock) m.stock = `标的 ${m.stock}`;
    if (typeof m.backend === "string" && m.backend) {
      const parts = m.backend.split("/");
      m.backend = `模型 ${parts.length > 1 ? parts.slice(1).join("/") : m.backend}`;
    }
    if (typeof m.tokens === "string") {
      m.tokens = m.tokens
        .replace(/^Tokens:\s*(\d+)\s+in\s*\/\s*(\d+)\s+out\s*\/\s*(\d+)\s+total$/i, "Token 输入 $1 / 输出 $2 / 合计 $3")
        .replace(/^Tokens:\s*not reported$/i, "Token 未上报");
    }
    return {
      ...(root as Record<string, unknown>),
      createSurface: { ...(create as Record<string, unknown>), dataModel: m },
    };
  } catch {
    return content;
  }
}

function turnOf(message: AgentChatMessage): ChatTurn {
  turnSeq += 1;
  return {
    id: turnSeq,
    role: String(message.role ?? "assistant"),
    content: String(message.content ?? ""),
    tools: [],
  };
}

function turn(role: string, content: string, streaming = false): ChatTurn {
  turnSeq += 1;
  return { id: turnSeq, role, content, streaming, tools: [] };
}

function roleLabel(role: string): string {
  if (role === "user") return "我";
  if (role === "assistant") return "策略助手";
  return role;
}

function excerpt(value: unknown, max: number): string {
  let text = "";
  if (typeof value === "string") {
    text = value;
  } else if (value !== undefined && value !== null) {
    try {
      text = JSON.stringify(value);
    } catch {
      text = String(value);
    }
  }
  text = text.trim();
  return text.length > max ? `${text.slice(0, max)}…` : text;
}

const STRATEGY_CATEGORY_LABEL: Record<string, string> = {
  trend: "趋势",
  reversal: "反转",
  range: "震荡",
  volatility: "波动率",
  momentum: "动量",
  value: "价值",
  growth: "成长",
  dividend: "红利",
  breakout: "突破",
  mean_reversion: "均值回归",
  event: "事件驱动",
};

function displaySessionId(id: string): string {
  if (/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(id)) return "已保存";
  return `会话 ${id}`;
}

function localizedExportText(text: string, format: "markdown" | "json"): string {
  if (format === "json") return text;
  return text
    .replace(/^## user \((.*?)\)$/gm, (_m, ts: string) => `## 用户（${fmtDateTime(ts)}）`)
    .replace(/^## assistant \((.*?)\)$/gm, (_m, ts: string) => `## 助手（${fmtDateTime(ts)}）`)
    .replace(/^(## user)$/gm, "## 用户")
    .replace(/^(## assistant)$/gm, "## 助手");
}

function strategyCategoryLabel(value: string | null | undefined): string {
  if (!value) return "";
  return STRATEGY_CATEGORY_LABEL[value.toLowerCase()] ?? value;
}

const STRATEGY_CATEGORY_ITEMS: SelectItem[] = [
  { value: "trend", title: "趋势" },
  { value: "reversal", title: "反转" },
  { value: "range", title: "震荡" },
  { value: "volatility", title: "波动率" },
  { value: "momentum", title: "动量" },
  { value: "value", title: "价值" },
  { value: "dividend", title: "红利" },
];

// Content rows are intentionally taller than compact single-line controls.
const AGENT_CONTENT_ROW = `h-auto min-w-0 flex-1 justify-start px-3 py-2 ${
  platform.idiom === "phone" || platform.idiom === "pad"
    ? "min-h-(--touch-target)"
    : "min-h-(--control-height)"
}`;

function StrategyCard(props: {
  strategy: AgentStrategy;
  selected: boolean;
  isDefault: boolean;
  onSelect: () => void;
  onDelete: () => void;
}) {
  const custom = () => props.strategy.source === "custom";
  return (
    <View class="w-full flex-row items-stretch gap-1">
      <Button
        variant={props.selected ? "default" : "outline"}
        class={AGENT_CONTENT_ROW}
        onPress={props.onSelect}
        accessibilityLabel={`选择策略 ${props.strategy.name}`}
      >
        <View class="min-w-0 flex-1 items-start gap-1">
          <View class="w-full flex-row items-center justify-between gap-2">
            <Text class="min-w-0 flex-1 truncate text-sm font-medium text-current">{props.strategy.name}</Text>
            <View class="flex-row items-center gap-1">
              <If when={props.selected}>
                <Text class="rounded-full bg-primary-foreground/20 px-1.5 py-0.5 text-xs font-medium text-primary-foreground">
                  {custom() ? "自定义" : "内置"}
                </Text>
              </If>
              <If when={!props.selected}>
                <Badge variant={custom() ? "warning" : "outline"}>
                  {custom() ? "自定义" : "内置"}
                </Badge>
              </If>
              <If when={props.isDefault && props.selected}>
                <Text class="rounded-full bg-primary-foreground/20 px-1.5 py-0.5 text-xs font-medium text-primary-foreground">
                  默认
                </Text>
              </If>
              <If when={props.isDefault && !props.selected}>
                <Badge variant="success" presentation="dot">默认</Badge>
              </If>
            </View>
          </View>
          <Text class="line-clamp-2 text-xs text-current opacity-80">{props.strategy.description}</Text>
          <If when={props.strategy.category}>
            <Text class="text-xs text-current opacity-70">{strategyCategoryLabel(props.strategy.category)}</Text>
          </If>
        </View>
      </Button>
      <If when={custom()}>
        <Button
          variant="ghost"
          size="xs"
          iconOnly
          class="shrink-0 self-center"
          accessibilityLabel={`删除策略 ${props.strategy.name}`}
          onPress={props.onDelete}
        >
          <Icon icon={Trash2} size={14} class="text-destructive" />
        </Button>
      </If>
    </View>
  );
}

function ToolTrace(props: { tools: ToolTraceItem[] }) {
  return (
    <View class="gap-1 rounded-(--radius-md) border border-border bg-muted/60 p-2">
      <Text class="text-xs font-medium text-muted-foreground">工具调用</Text>
      <Each of={props.tools} key={(tool) => tool.id}>
        {(tool) => (
          <View class="gap-0.5 rounded-(--radius-sm) bg-card px-2 py-1.5">
            <View class="flex-row items-center gap-1.5">
              <Icon icon={Sparkles} size={12} class="text-muted-foreground" />
              <Text class="min-w-0 flex-1 truncate font-mono text-xs text-foreground">{tool().name}</Text>
              <Badge variant={tool().done ? "success" : "secondary"} presentation="dot">
                {tool().done ? "已完成" : "运行中"}
              </Badge>
            </View>
            <If when={tool().args}>
              <Text class="font-mono text-xs text-muted-foreground">{tool().args}</Text>
            </If>
            <If when={tool().result}>
              <Text class="text-xs text-foreground">{tool().result}</Text>
            </If>
          </View>
        )}
      </Each>
    </View>
  );
}

function MessageBubble(props: { turn: ChatTurn }) {
  const isUser = () => props.turn.role === "user";
  const showBubble = () =>
    isUser() || props.turn.content.length > 0 || props.turn.streaming === true;
  const contentText = () => {
    if (props.turn.content.length > 0) return props.turn.content;
    return props.turn.streaming ? "正在生成…" : "";
  };
  return (
    <View class={`w-full flex-row gap-2 ${isUser() ? "justify-end" : "justify-start"}`}>
      <If when={!isUser()}>
        <View class="size-7 shrink-0 items-center justify-center rounded-(--radius-sm) bg-muted">
          <Icon icon={Bot} size={14} class="text-muted-foreground" />
        </View>
      </If>
      <View class={`min-w-0 gap-2 ${isUser() ? "max-w-[80%]" : "max-w-[85%] flex-1"}`}>
        <If when={showBubble()}>
          <View class={`gap-1 rounded-(--radius-md) px-3 py-2 ${isUser() ? "bg-primary" : "border border-border bg-card"}`}>
            <Text class={`text-xs font-medium ${isUser() ? "text-primary-foreground" : "text-muted-foreground"}`}>
              {roleLabel(props.turn.role)}
            </Text>
            <Text class={`select-text text-sm ${isUser() ? "text-primary-foreground" : "text-foreground"}`}>
              {contentText()}
            </Text>
          </View>
        </If>
        <If when={props.turn.tools.length > 0}>
          <ToolTrace tools={props.turn.tools} />
        </If>
        <If when={(props.turn.rounds?.length ?? 0) > 0}>
          <View class="gap-1 rounded-(--radius-md) border border-border bg-muted/40 p-2">
            <Text class="text-xs font-medium text-muted-foreground">多角色轮次</Text>
            <Each of={props.turn.rounds ?? []} key={(round, index) => `${index}-${round.role}`}>
              {(round) => (
                <View class="gap-0.5 rounded-(--radius-sm) bg-card px-2 py-1.5">
                  <Text class="text-xs font-medium text-foreground">{round().role}</Text>
                  <Text class="text-xs text-foreground">
                    {round().content || (round().error ? `错误：${round().error}` : "—")}
                  </Text>
                </View>
              )}
            </Each>
          </View>
        </If>
        <If when={props.turn.a2ui}>
          {(store) => (
            <View class="gap-2 rounded-(--radius-md) border border-border bg-card p-2">
              <Each of={store().surfaces()} key={(surface) => surface.surfaceId}>
                {(surface) => <A2uiSurface store={surface()} registry={A2UI_REGISTRY} />}
              </Each>
            </View>
          )}
        </If>
        <If when={props.turn.a2uiError}>
          <Text class="text-xs text-destructive">A2UI 渲染失败：{props.turn.a2uiError}</Text>
        </If>
      </View>
    </View>
  );
}

function friendlyStrategyError(message: string): string {
  const text = message.trim();
  if (/name must not contain whitespace/i.test(text)) return "策略名称不能包含空白字符";
  const yaml = text.match(/invalid yaml:\s*(.*)/i);
  if (yaml) return `策略 YAML 格式无效：${yaml[1]}`;
  const mismatch = text.match(/strategy name '([^']*)' does not match requested name '([^']*)'/i);
  if (mismatch) {
    return `策略 YAML 中的 name（${mismatch[1]}）与填写的策略名称（${mismatch[2]}）不一致`;
  }
  return text;
}

function isLlmNotConfigured(error: string | null | undefined): boolean {
  if (!error) return false;
  const text = error.toLowerCase();
  return (
    text.includes("no configured llm provider") ||
    text.includes("no llm provider configured") ||
    text.includes("llm_not_configured") ||
    /未配置.*llm\s*provider/.test(text) ||
    /llm\s*provider.*未配置/.test(text)
  );
}

function researchSourceText(source: unknown): string {
  if (typeof source === "string") return source;
  if (source && typeof source === "object") {
    const record = source as { title?: unknown; url?: unknown; source?: unknown };
    const parts = [record.title, record.url ?? record.source].filter((item) => typeof item === "string" && item);
    if (parts.length > 0) return parts.join(" — ");
  }
  try {
    return JSON.stringify(source);
  } catch {
    return String(source);
  }
}

export interface AgentHandoff {
  kind: "stock" | "question";
  text: string;
}

// App owns the conversation, not the mounted page. Page resources still unmount normally.
export function createAgentWorkspace() {
  const state = {
    epoch: signal(0),
    sessionsTick: signal(0),
    deletingSession: signal<string | null>(null),
    context: signal<AgentHandoff | null>(null),
    draft: signal(""),
    activeSession: signal<string | null>(null),
    turns: signal<ChatTurn[]>([]),
    selectedStrategyId: signal(""),
    orchestrateMode: signal(false),
    pending: signal(false),
    background: signal(false),
    loadingSession: signal(false),
    chatError: signal<string | null>(null),
    chatUnavailable: signal(false),
    streamController: signal<AbortController | null>(null),
  };
  return {
    ...state,
    reset: () => {
      // Invalidate first: an abort/rejection may complete an old operation immediately.
      state.epoch.set(state.epoch() + 1);
      state.streamController()?.abort();
      state.streamController.set(null);
      state.context.set(null);
      state.draft.set("");
      state.activeSession.set(null);
      state.turns.set([]);
      state.selectedStrategyId.set("");
      state.orchestrateMode.set(false);
      state.pending.set(false);
      state.background.set(false);
      state.loadingSession.set(false);
      state.deletingSession.set(null);
      state.chatError.set(null);
      state.chatUnavailable.set(false);
      state.sessionsTick.set(state.sessionsTick() + 1);
    },
  };
}

export function AgentPage(props: { workspace?: ReturnType<typeof createAgentWorkspace> } = {}) {
  const workspace = props.workspace ?? createAgentWorkspace();
  const { draft, activeSession, turns, selectedStrategyId, orchestrateMode, pending, background,
    loadingSession, chatError, chatUnavailable, streamController, sessionsTick, deletingSession } = workspace;
  let sidebarTrigger: ViewRef | undefined;
  const sidebarOpen = signal(false);
  const narrow = () => windowSize().width < 768;
  const refreshTick = signal(0);
  const formError = signal("");
  const showStrategyForm = signal(false);
  const newStrategyCategory = signal("");
  const newStrategyDescription = signal("");
  const strategyAdvanced = signal(false);
  const newStrategyName = signal("");
  const newStrategyYaml = signal("");
  const strategyFormError = signal("");
  const savingStrategy = signal(false);
  const deletingStrategy = signal<string | null>(null);
  const pendingDeleteSession = signal<{ id: string; title: string } | null>(null);
  const pendingDeleteStrategy = signal<AgentStrategy | null>(null);
  const exportResult = signal<string | null>(null);
  const exportFormat = signal<"markdown" | "json">("markdown");
  const exporting = signal<"markdown" | "json" | "">("");
  const exportError = signal<string | null>(null);
  const panelMode = signal<"chat" | "research">("chat");
  const researchQuestion = signal("");
  const researchCode = signal("");
  const researchBusy = signal(false);
  const researchError = signal("");
  const researchResult = signal<AgentResearchResult | null>(null);

  const strategies = resource(() => `${workspace.epoch()}:${refreshTick()}`, async (_tick, { signal: abort }) =>
    fetchAgentStrategies(abort),
  );
  const skills = resource(() => `${workspace.epoch()}:${refreshTick()}`, async (_tick, { signal: abort }) =>
    fetchAgentSkills(abort),
  );
  const status = resource(() => `${workspace.epoch()}:${refreshTick()}`, async (_tick, { signal: abort }) =>
    fetchAgentStatus(abort),
  );
  const sessions = resource(sessionsTick, async (_tick, { signal: abort }) =>
    fetchAgentSessions({ limit: 50 }, abort),
  );

  const unavailable = () =>
    chatUnavailable() ||
    isServiceUnavailable(strategies.error()) ||
    isServiceUnavailable(sessions.error());

  const strategyItems = () => strategies()?.strategies ?? [];
  const sessionItems = () => sessions()?.sessions ?? [];
  const selectedStrategy = () => {
    const explicit = selectedStrategyId();
    if (explicit) return explicit;
    return strategies()?.default_strategy_id ?? "";
  };
  const selectedStrategyInfo = () =>
    strategyItems().find((item) => item.id === selectedStrategy()) ?? null;
  const retryAll = () => {
    chatUnavailable.set(false);
    chatError.set(null);
    refreshTick.set(refreshTick() + 1);
    sessionsTick.set(sessionsTick() + 1);
  };
  const refreshSessions = () => sessionsTick.set(sessionsTick() + 1);
  const conversationBusy = () => pending() || background() || loadingSession() || deletingSession() !== null;

  const submitResearch = async () => {
    if (researchBusy()) return;
    const question = researchQuestion().trim();
    if (!question) {
      researchError.set("请输入研究问题");
      return;
    }
    researchBusy.set(true);
    researchError.set("");
    researchResult.set(null);
    try {
      const code = researchCode().trim();
      const result = await researchAgent({ question, ...(code ? { stock_code: code } : {}) });
      researchResult.set(result);
      if (!result.success) {
        const message = result.error || "深度研究未返回结果";
        researchError.set(message);
        toast("深度研究失败", { kind: "error", description: message });
      } else {
        toast("深度研究完成", { kind: "success" });
      }
    } catch (err) {
      const message = isServiceUnavailable(err) ? "深度研究服务暂时不可用（HTTP 503）" : errorMessage(err);
      researchError.set(message);
      toast("深度研究失败", { kind: "error", description: message });
    } finally {
      researchBusy.set(false);
    }
  };

  const patchTurn = (id: number, patch: (current: ChatTurn) => ChatTurn) => {
    turns.set(turns().map((item) => (item.id === id ? patch(item) : item)));
  };

  const clearConversation = () => {
    activeSession.set(null);
    turns.set([]);
    chatError.set(null);
    formError.set("");
    draft.set("");
    exportResult.set(null);
    exportError.set(null);
  };

  const newSession = () => {
    if (!conversationBusy()) clearConversation();
  };

  const openSession = async (sessionId: string) => {
    if (conversationBusy()) return;
    const epoch = workspace.epoch();
    sidebarOpen.set(false);
    activeSession.set(sessionId);
    turns.set([]);
    chatError.set(null);
    formError.set("");
    exportResult.set(null);
    exportError.set(null);
    loadingSession.set(true);
    try {
      const detail = await fetchAgentSessionMessages(sessionId);
      if (epoch !== workspace.epoch()) return;
      turns.set((detail.messages ?? []).map(turnOf));
      const selected = detail.session_state?.selected_skill_ids;
      if (selected && selected.length > 0) selectedStrategyId.set(selected[0]);
    } catch (err) {
      if (epoch !== workspace.epoch()) return;
      chatError.set(errorMessage(err));
    } finally {
      if (epoch === workspace.epoch()) loadingSession.set(false);
    }
  };

  const removeSession = (sessionId: string, title: string) => {
    if (conversationBusy()) return;
    pendingDeleteSession.set({ id: sessionId, title });
  };

  const doRemoveSession = async () => {
    const target = pendingDeleteSession();
    if (!target || conversationBusy()) return;
    const epoch = workspace.epoch();
    deletingSession.set(target.id);
    try {
      await deleteAgentSession(target.id);
      if (epoch !== workspace.epoch()) return;
      // Deletion owns the conversation lock, even if its dialog/page was dismissed.
      if (activeSession() === target.id) clearConversation();
      pendingDeleteSession.set(null);
      refreshSessions();
      toast("会话已删除", { kind: "success", description: target.title });
    } catch (err) {
      if (epoch !== workspace.epoch()) return;
      toast("删除会话失败", { kind: "error", description: errorMessage(err) });
    } finally {
      if (epoch === workspace.epoch()) deletingSession.set(null);
    }
  };

  const submitStrategy = async () => {
    if (savingStrategy()) return;
    const name = newStrategyName().trim();
    const category = newStrategyCategory().trim();
    const description = newStrategyDescription().trim();
    const explicitYaml = newStrategyYaml().trim();
    if (!name) {
      strategyFormError.set("请输入策略名称");
      return;
    }
    if (/\s/.test(name)) {
      strategyFormError.set("策略名称不能包含空白字符");
      return;
    }
    const generated = [`name: ${JSON.stringify(name)}`];
    if (category) generated.push(`category: ${JSON.stringify(category)}`);
    if (description) generated.push(`description: ${JSON.stringify(description)}`);
    const yaml = explicitYaml || generated.join("\n");
    strategyFormError.set("");
    savingStrategy.set(true);
    try {
      await createAgentStrategy({ name, yaml });
      newStrategyName.set("");
      newStrategyCategory.set("");
      newStrategyDescription.set("");
      newStrategyYaml.set("");
      showStrategyForm.set(false);
      strategies.refetch();
      toast("自定义策略已创建", { kind: "success", description: name });
    } catch (err) {
      strategyFormError.set(friendlyStrategyError(errorMessage(err)));
    } finally {
      savingStrategy.set(false);
    }
  };

  const removeStrategy = (strategy: AgentStrategy) => {
    pendingDeleteStrategy.set(strategy);
  };

  const doRemoveStrategy = async () => {
    const strategy = pendingDeleteStrategy();
    if (!strategy || deletingStrategy()) return;
    const epoch = workspace.epoch();
    const identifier = strategy.id || strategy.name;
    deletingStrategy.set(identifier);
    try {
      await deleteAgentStrategy(identifier);
      if (epoch !== workspace.epoch()) return;
      if (selectedStrategyId() === strategy.id) selectedStrategyId.set("");
      pendingDeleteStrategy.set(null);
      strategies.refetch();
      toast("策略已删除", { kind: "success", description: strategy.name });
    } catch (err) {
      if (epoch !== workspace.epoch()) return;
      toast("删除策略失败", { kind: "error", description: errorMessage(err) });
    } finally {
      if (epoch === workspace.epoch()) deletingStrategy.set(null);
    }
  };

  const doExport = async (format: "markdown" | "json") => {
    const sessionId = activeSession();
    if (!sessionId || exporting()) return;
    exporting.set(format);
    exportFormat.set(format);
    exportError.set(null);
    exportResult.set(null);
    try {
      const text = await exportAgentSession(sessionId, format);
      exportResult.set(localizedExportText(text || "", format) || "（空导出内容）");
    } catch (err) {
      const message = errorMessage(err);
      exportError.set(message);
      toast("导出会话失败", { kind: "error", description: message });
    } finally {
      exporting.set("");
    }
  };

  const selectStrategy = (id: string) => {
    selectedStrategyId.set(id);
    sidebarOpen.set(false);
  };

  const handleStreamEvent = (assistantId: number, event: AgentStreamEvent) => {
    switch (event.type) {
      case "RUN_STARTED": {
        if (typeof event.threadId === "string" && event.threadId) {
          activeSession.set(event.threadId);
        }
        break;
      }
      case "TEXT_MESSAGE_START": {
        patchTurn(assistantId, (item) => ({ ...item, streaming: true }));
        break;
      }
      case "TEXT_MESSAGE_CONTENT": {
        const delta = typeof event.delta === "string" ? event.delta : "";
        if (!delta) break;
        patchTurn(assistantId, (item) => ({ ...item, content: item.content + delta, streaming: true }));
        break;
      }
      case "TEXT_MESSAGE_END": {
        patchTurn(assistantId, (item) => ({ ...item, streaming: false }));
        break;
      }
      case "TOOL_CALL_START": {
        const toolCallId = String(event.toolCallId ?? `tool-${Date.now()}`);
        const name = String(event.toolCallName ?? "tool");
        patchTurn(assistantId, (item) => ({
          ...item,
          tools: [
            ...item.tools,
            { id: toolCallId, name, args: "", result: "", done: false },
          ],
        }));
        break;
      }
      case "TOOL_CALL_ARGS": {
        const toolCallId = String(event.toolCallId ?? "");
        const delta = typeof event.delta === "string" ? event.delta : "";
        if (!toolCallId || !delta) break;
        patchTurn(assistantId, (item) => ({
          ...item,
          tools: item.tools.map((tool) =>
            tool.id === toolCallId ? { ...tool, args: excerpt(tool.args + delta, 160) } : tool,
          ),
        }));
        break;
      }
      case "TOOL_CALL_END": {
        break;
      }
      case "TOOL_CALL_RESULT": {
        const toolCallId = String(event.toolCallId ?? "");
        const content = excerpt(event.content, 220);
        patchTurn(assistantId, (item) => {
          const existing = item.tools.find((tool) => tool.id === toolCallId);
          if (existing) {
            return {
              ...item,
              tools: item.tools.map((tool) =>
                tool.id === toolCallId ? { ...tool, result: content, done: true } : tool,
              ),
            };
          }
          return {
            ...item,
            tools: [
              ...item.tools,
              { id: toolCallId || `tool-${Date.now()}`, name: String(event.role ?? "tool"), args: "", result: content, done: true },
            ],
          };
        });
        break;
      }
      case "ACTIVITY_SNAPSHOT": {
        if (event.activityType !== "a2ui") break;
        let failure: string | null = null;
        let store = turns().find((item) => item.id === assistantId)?.a2ui;
        if (!store) {
          try {
            store = createA2uiStore();
          } catch (err) {
            failure = errorMessage(err);
          }
        }
        if (store) {
          try {
            store.processMessages([localizeA2uiContent(event.content)]);
          } catch (err) {
            failure = errorMessage(err);
          }
        }
        patchTurn(assistantId, (item) => ({
          ...item,
          a2ui: store ?? item.a2ui,
          a2uiError: failure,
        }));
        break;
      }
      case "RUN_FINISHED": {
        if (typeof event.threadId === "string" && event.threadId) {
          activeSession.set(event.threadId);
        }
        patchTurn(assistantId, (item) => ({ ...item, streaming: false }));
        break;
      }
      case "RUN_ERROR": {
        const message = typeof event.message === "string" && event.message ? event.message : "策略运行失败";
        chatError.set(message);
        patchTurn(assistantId, (item) => ({ ...item, streaming: false }));
        break;
      }
      default:
        break;
    }
  };

  const send = async () => {
    const text = draft().trim();
    if (!text) {
      formError.set("请输入股票代码或问题");
      return;
    }
    if (conversationBusy()) return;
    const epoch = workspace.epoch();
    formError.set("");
    chatError.set(null);
    chatUnavailable.set(false);
    const strategy = selectedStrategy();
    const userTurn = turn("user", text);
    const assistantTurn = turn("assistant", "", true);
    turns.set([...turns(), userTurn, assistantTurn]);
    draft.set("");
    pending.set(true);
    const controller = new AbortController();
    streamController.set(controller);
    let finished = false;
    let stopped = false;
    try {
      if (orchestrateMode()) {
        const response = await orchestrateAgent({
          message: text,
          session_id: activeSession(),
          skills: strategy ? [strategy] : null,
        });
        if (epoch !== workspace.epoch()) return;
        if (response.session_id) activeSession.set(response.session_id);
        patchTurn(assistantTurn.id, (item) => ({
          ...item,
          content: response.synthesis || "（空响应）",
          rounds: response.rounds ?? [],
          streaming: false,
        }));
        refreshSessions();
        return;
      }
      await streamRun(
        {
          message: text,
          session_id: activeSession(),
          skills: strategy ? [strategy] : null,
        },
        {
          onEvent: (event) => {
            if (epoch !== workspace.epoch()) return;
            if (event.type === "RUN_FINISHED") finished = true;
            handleStreamEvent(assistantTurn.id, event);
          },
        },
        controller.signal,
      );
      if (epoch !== workspace.epoch()) return;
      patchTurn(assistantTurn.id, (item) => {
        if (!item.content && item.tools.length === 0 && !item.a2ui) {
          return { ...item, content: "（空响应）", streaming: false };
        }
        return { ...item, streaming: false };
      });
      if (finished) refreshSessions();
    } catch (err) {
      if (epoch !== workspace.epoch()) return;
      if ((err as { name?: string })?.name === "AbortError" || controller.signal.aborted) {
        stopped = true;
        patchTurn(assistantTurn.id, (item) => ({
          ...item,
          content: item.content ? `${item.content}\n（已停止生成）` : "已停止生成。",
          streaming: false,
        }));
      } else {
        if (isServiceUnavailable(err)) {
          chatUnavailable.set(true);
          chatError.set(errorMessage(err));
        } else {
          const message = errorMessage(err);
          chatError.set(message);
          toast(orchestrateMode() ? "多角色编排失败" : "发送失败", { kind: "error", description: message });
        }
        patchTurn(assistantTurn.id, (item) => ({ ...item, streaming: false }));
      }
    } finally {
      if (epoch === workspace.epoch()) {
        streamController.set(null);
        pending.set(false);
        if (stopped) refreshSessions();
      }
    }
  };

  const stopGeneration = () => {
    streamController()?.abort();
  };

  const runBackground = async () => {
    const text = draft().trim();
    if (!text) {
      formError.set("请输入股票代码或问题");
      return;
    }
    if (conversationBusy()) return;
    const epoch = workspace.epoch();
    formError.set("");
    chatError.set(null);
    chatUnavailable.set(false);
    const strategy = selectedStrategy();
    const userTurn = turn("user", text);
    const assistantTurn = turn("assistant", "", true);
    turns.set([...turns(), userTurn, assistantTurn]);
    draft.set("");
    background.set(true);
    try {
      const created = await createAgentRun({
        message: text,
        session_id: activeSession(),
        skills: strategy ? [strategy] : null,
      });
      if (epoch !== workspace.epoch()) return;
      if (created.session_id) activeSession.set(created.session_id);
      let current = created;
      let attempts = 0;
      while (current.status === "queued" || current.status === "running") {
        if (attempts >= 240) throw new Error("后台任务等待超时");
        attempts += 1;
        await new Promise((resolve) => setTimeout(resolve, 150));
        if (epoch !== workspace.epoch()) return;
        current = await fetchAgentRun(created.run_id);
        if (epoch !== workspace.epoch()) return;
      }
      if (current.session_id) activeSession.set(current.session_id);
      if (current.status === "failed") {
        const message = current.error || "后台执行失败";
        chatError.set(message);
        patchTurn(assistantTurn.id, (item) => ({
          ...item,
          content: `后台执行失败：${message}`,
          streaming: false,
        }));
      } else {
        patchTurn(assistantTurn.id, (item) => ({
          ...item,
          content: current.content || "（空响应）",
          streaming: false,
        }));
        refreshSessions();
      }
    } catch (err) {
      if (epoch !== workspace.epoch()) return;
      if (isServiceUnavailable(err)) {
        chatUnavailable.set(true);
        chatError.set(errorMessage(err));
      } else {
        const message = errorMessage(err);
        chatError.set(message);
        toast("后台执行失败", { kind: "error", description: message });
      }
      patchTurn(assistantTurn.id, (item) => ({ ...item, streaming: false }));
    } finally {
      if (epoch === workspace.epoch()) background.set(false);
    }
  };

  const headerBadge = () => {
    const info = status();
    if (info) {
      return (
        <Badge variant={info.available ? "success" : "secondary"} presentation="dot">
          {info.available ? "服务可用" : "服务不可用"}
        </Badge>
      );
    }
    return <Badge variant="secondary" presentation="dot">策略问股</Badge>;
  };

  const sidebar = () => (
          <Scroll class="min-h-0 flex-1" contentClass="gap-4">
            <View class="gap-2">
              <SectionHeading
                title="历史会话"
                meta={sessions() ? `${sessionItems().length} 个` : undefined}
              />
              <If when={sessions.error()}>
                <ErrorAlert
                  title="无法加载会话列表"
                  error={sessions.error()}
                  onRetry={() => sessions.refetch()}
                />
              </If>
              <If when={!sessions.error() && (sessions.loading() || !sessions())}>
                <LoadingCard rows={2} label="正在加载会话" />
              </If>
              <If when={!sessions.error() && sessions() && sessionItems().length === 0}>
                <Text class="text-xs text-muted-foreground">暂无历史会话，发送第一条问题后会出现在这里。</Text>
              </If>
              <If when={!sessions.error() && sessionItems().length > 0}>
                <View class="gap-1.5">
                  <Each of={sessionItems()} key={(item) => item.session_id}>
                    {(item) => (
                      <View
                        class={`flex-row items-center gap-1 rounded-(--radius-md) border px-1 py-1 ${
                          activeSession() === item().session_id
                            ? "border-primary bg-accent"
                            : "border-border bg-card"
                        }`}
                      >
                        <Button
                          variant="ghost"
                          class={AGENT_CONTENT_ROW}
                          disabled={conversationBusy()}
                          onPress={() => openSession(item().session_id)}
                          accessibilityLabel={`打开会话 ${item().title}`}
                        >
                          <View class="min-w-0 flex-1 items-start gap-0.5">
                            <Text class="w-full truncate text-sm text-foreground">{item().title}</Text>
                            <View class="min-w-0 flex-row items-center gap-1">
                              <Icon icon={Clock} size={11} class="shrink-0 text-muted-foreground" />
                              <Text class="min-w-0 truncate text-xs text-muted-foreground">
                                {item().message_count} 条消息
                                {item().last_active ? ` · ${fmtDateTime(item().last_active)}` : ""}
                              </Text>
                            </View>
                          </View>
                        </Button>
                        <Button
                          variant="ghost"
                          size="xs"
                          iconOnly
                          class="shrink-0"
                          accessibilityLabel={`删除会话 ${item().title}`}
                          disabled={conversationBusy()}
                          onPress={() => removeSession(item().session_id, item().title)}
                        >
                          <Icon icon={Trash2} size={14} class="text-destructive" />
                        </Button>
                      </View>
                    )}
                  </Each>
                </View>
              </If>
            </View>
            <View class="gap-2">
              <SectionHeading
                title="分析策略"
                meta={strategies() ? `${strategyItems().length} 个` : undefined}
                action={
                  <View class="flex-row items-center gap-1">
                    <Button
                      variant="ghost"
                      size="xs"
                      onPress={() => {
                        showStrategyForm.set(!showStrategyForm());
                        strategyFormError.set("");
                      }}
                      accessibilityLabel="新增自定义策略"
                    >
                      <Icon icon={Plus} size={14} class="text-current" />
                      <Text class="text-xs text-current">自定义</Text>
                    </Button>
                    <Button
                      variant="ghost"
                      size="xs"
                      iconOnly
                      accessibilityLabel="刷新策略列表"
                      onPress={() => strategies.refetch()}
                    >
                      <Icon icon={RefreshCw} size={14} class="text-current" />
                    </Button>
                  </View>
                }
              />
              <Dialog open={showStrategyForm()} onOpenChange={({ open }) => { if (!open) { showStrategyForm.set(false); strategyFormError.set(""); } }}>
                <DialogContent class="sm:max-w-[560px]" accessibilityLabel="新增自定义策略对话框">
                  <DialogHeader>
                    <DialogTitle>新增自定义策略</DialogTitle>
                    <DialogDescription>填写名称、分类与说明即可创建。</DialogDescription>
                  </DialogHeader>
                  <View class="gap-3">
                    <Field class="min-w-0">
                      <FieldLabel><Text>策略名称</Text></FieldLabel>
                      <Input
                        value={newStrategyName()}
                        onChange={({ value }) => { newStrategyName.set(value); if (strategyFormError()) strategyFormError.set(""); }}
                        placeholder="例如：我的均线策略"
                        accessibilityLabel="策略名称"
                        invalid={!!strategyFormError() && (strategyFormError().includes("名称") || strategyFormError().includes("空白"))}
                      />
                      <If when={strategyFormError() && (strategyFormError().includes("名称") || strategyFormError().includes("空白"))}>
                        <FieldError>{strategyFormError()}</FieldError>
                      </If>
                    </Field>
                    <Field class="min-w-0">
                      <FieldLabel><Text>分类</Text></FieldLabel>
                      <Select
                        items={STRATEGY_CATEGORY_ITEMS}
                        value={newStrategyCategory()}
                        onChange={({ value }) => newStrategyCategory.set(value ?? "")}
                        placeholder="选择分类"
                        accessibilityLabel="策略分类"
                      />
                    </Field>
                    <Field class="min-w-0">
                      <FieldLabel><Text>说明</Text></FieldLabel>
                      <Textarea
                        value={newStrategyDescription()}
                        onChange={({ value }) => newStrategyDescription.set(value)}
                        placeholder="用一句话说明策略适用的行情与逻辑（最多 120 字，超出会在卡片中折叠）"
                        accessibilityLabel="策略说明"
                        size="sm"
                        class="max-h-24"
                        maxLength={120}
                      />
                    </Field>
                    <Button variant="ghost" size="sm" onPress={() => strategyAdvanced.set(!strategyAdvanced())} accessibilityLabel="高级配置">
                      <Text class="text-xs text-current">{strategyAdvanced() ? "收起 YAML" : "高级配置（YAML）"}</Text>
                    </Button>
                    <If when={strategyAdvanced()}>
                      <Field class="min-w-0">
                        <FieldLabel><Text>策略 YAML</Text></FieldLabel>
                        <Textarea
                          value={newStrategyYaml()}
                          onChange={({ value }) => { newStrategyYaml.set(value); if (strategyFormError()) strategyFormError.set(""); }}
                          placeholder="例如：name: my_strategy; factors: []"
                          accessibilityLabel="策略 YAML"
                          size="sm"
                          class="max-h-32"
                          autoCapitalize="none"
                          autoCorrect={false}
                        />
                      </Field>
                    </If>
                    <If when={strategyFormError() && !strategyFormError().includes("名称") && !strategyFormError().includes("空白")}>
                      <FieldError>{strategyFormError()}</FieldError>
                    </If>
                  </View>
                  <DialogFooter>
                    <Button variant="ghost" onPress={() => { showStrategyForm.set(false); strategyFormError.set(""); }} accessibilityLabel="取消新增策略">
                      <Text class="text-sm text-current">取消</Text>
                    </Button>
                    <Button onPress={submitStrategy} loading={savingStrategy()} accessibilityLabel="保存自定义策略">
                      <Text class="text-sm text-current">保存策略</Text>
                    </Button>
                  </DialogFooter>
                </DialogContent>
              </Dialog>
              <If when={strategies.error()}>
                <ErrorAlert
                  title="无法加载策略列表"
                  error={strategies.error()}
                  onRetry={() => strategies.refetch()}
                />
              </If>
              <If when={!strategies.error() && (strategies.loading() || !strategies())}>
                <LoadingCard rows={3} label="正在加载策略" />
              </If>
              <If when={!strategies.error() && strategies() && strategyItems().length === 0}>
                <EmptyState
                  icon={Sparkles}
                  title="暂无可用策略"
                  description="暂未加载任何内置策略包。"
                  action={
                    <Button variant="outline" size="sm" onPress={() => strategies.refetch()}>
                      重新加载
                    </Button>
                  }
                />
              </If>
              <If when={!strategies.error() && strategyItems().length > 0}>
                <View class="gap-2">
                  <Each of={strategyItems()} key={(item) => item.id}>
                    {(item) => (
                      <StrategyCard
                        strategy={item()}
                        selected={selectedStrategy() === item().id}
                        isDefault={strategies()?.default_strategy_id === item().id}
                        onSelect={() => selectStrategy(item().id)}
                        onDelete={() => removeStrategy(item())}
                      />
                    )}
                  </Each>
                </View>
              </If>
            </View>

            <View class="gap-2">
              <SectionHeading
                title="可用技能"
                meta={skills() ? `${skills()!.skills.length} 个` : undefined}
                action={
                  <Button
                    variant="ghost"
                    size="xs"
                    iconOnly
                    accessibilityLabel="刷新技能列表"
                    onPress={() => skills.refetch()}
                  >
                    <Icon icon={RefreshCw} size={14} class="text-current" />
                  </Button>
                }
              />
              <If when={skills.error()}>
                <ErrorAlert title="无法加载技能列表" error={skills.error()} onRetry={() => skills.refetch()} />
              </If>
              <If when={skills.loading() && !skills()}>
                <LoadingCard rows={2} label="正在加载技能列表" />
              </If>
              <If when={skills() && skills()!.skills.length === 0}>
                <Text class="text-xs text-muted-foreground">后端未注册任何技能。</Text>
              </If>
              <If when={skills() && skills()!.skills.length > 0}>
                <View class="gap-1.5">
                  <Each of={skills()!.skills} key={(item) => item.id}>
                    {(item) => (
                      <View class="gap-1 rounded-(--radius-md) border border-border bg-card px-3 py-2">
                        <View class="w-full flex-row items-center justify-between gap-2">
                          <Text class="min-w-0 flex-1 truncate text-sm font-medium text-foreground">{item().name}</Text>
                          <If when={item().category}>
                            <Badge variant="outline">{strategyCategoryLabel(item().category)}</Badge>
                          </If>
                        </View>
                        <If when={item().description}>
                          <Text class="line-clamp-2 text-xs text-muted-foreground">{item().description}</Text>
                        </If>
                      </View>
                    )}
                  </Each>
                </View>
              </If>
            </View>

          </Scroll>
  );

  return (
    <View class="min-h-0 flex-1 flex-col">
      <View class="gap-3 px-4 pt-4 pb-3 md:px-6 md:pt-6">
        <If when={narrow()}>
          <Sheet
            open={sidebarOpen()}
            onOpenChange={({ open }) => sidebarOpen.set(open)}
            closeOnEscape
            onClose={() => { if (narrow()) sidebarTrigger?.focus(); }}
            trigger={<Button ref={(view) => { sidebarTrigger = view; }} variant="outline" size="sm" accessibilityLabel="打开会话、策略与技能"><Text class="text-sm text-current">会话、策略与技能</Text></Button>}
          >
            <SheetContent side="left" class="w-[340px] px-4 pt-12 pb-4" style={{ maxWidth: windowSize().width * 0.9 }}>
              <SheetHeader><SheetTitle>会话、策略与技能</SheetTitle></SheetHeader>
              {sidebar()}
            </SheetContent>
          </Sheet>
        </If>
        <PageHeader
          title="策略问股"
          description="选择内置策略，围绕个股与市场向 AI 助手提问并保留会话记录。"
          badge={headerBadge()}
        />
        <If when={workspace.context()}>
          <View class="gap-2 rounded-(--radius-sm) border border-border bg-card px-3 py-2">
            <Text class="text-xs font-medium text-foreground">
              首页带入{workspace.context()?.kind === "stock" ? "股票" : "问题"} · 尚未发送
            </Text>
            <Scroll class="max-h-20">
              <Text class="text-xs text-foreground" accessibilityLabel="首页带入内容">{workspace.context()?.text}</Text>
            </Scroll>
            <View class="flex-row flex-wrap items-center gap-2">
              <Button variant="outline" size="xs" disabled={conversationBusy()}
                accessibilityLabel="用首页内容替换当前草稿"
                onPress={() => {
                  const context = workspace.context();
                  if (!context) return;
                  draft.set(context.text);
                  workspace.context.set(null);
                  formError.set("");
                  panelMode.set("chat");
                }}>
                <Text class="text-xs text-current">替换当前草稿（不发送）</Text>
              </Button>
              <Button variant="ghost" size="xs" accessibilityLabel="取消首页带入" onPress={() => workspace.context.set(null)}>
                <Text class="text-xs text-current">取消带入（保留草稿）</Text>
              </Button>
            </View>
          </View>
        </If>
        <If when={status() && !status()?.available}>
          <Alert variant="warning" icon="info" role="none">
            <AlertTitle>Agent 后端当前不可用</AlertTitle>
            <AlertDescription>
              {status()?.message || "策略问股服务尚未就绪，请检查模型配置与后端服务。"}
            </AlertDescription>
          </Alert>
        </If>
      </View>

      <If when={unavailable() && isLlmNotConfigured(chatError())}>
        <View class="px-4 md:px-6">
          <Alert variant="warning" icon="info" role="none">
            <AlertTitle>尚未配置 LLM Provider</AlertTitle>
            <AlertDescription>
              {chatError() || status()?.message || "Agent 服务已启动，但未配置可用的 LLM Provider（例如缺少 OPENAI_API_KEY）。请在服务端配置模型凭据后重试。"}
            </AlertDescription>
          </Alert>
        </View>
      </If>
      <If when={unavailable() && !isLlmNotConfigured(chatError())}>
        <View class="px-4 md:px-6">
          <DisabledAlert
            title="策略问股不可用"
            detail="策略问股服务暂时不可用（HTTP 503）。请确认策略问股与模型服务已启用后重试。"
            onRetry={retryAll}
          />
        </View>
      </If>

      <If when={!unavailable()}>
        <View class="min-h-0 flex-1 flex-row gap-4 px-4 pb-4 md:px-6 md:pb-6">
          <If when={!narrow()}>
            <View class="w-[280px] shrink-0">{sidebar()}</View>
          </If>

          <View class="min-w-0 flex-1 overflow-hidden rounded-(--radius-md) border border-border bg-background">
            <View class={`${narrow() ? "flex-col items-stretch" : "flex-row items-center justify-between"} gap-2 border-b border-border bg-card px-3 py-2`}>
              <View class="min-w-0 flex-1 gap-0.5">
                <Text class="truncate text-sm font-semibold text-foreground">
                  {selectedStrategyInfo()?.name ?? "策略对话"}
                </Text>
                <Text class="truncate text-xs text-muted-foreground">
                  {activeSession() ? displaySessionId(activeSession()!) : "新会话"}
                  {selectedStrategyInfo() ? ` · ${selectedStrategyInfo()?.description}` : ""}
                </Text>
              </View>
              <View class="flex-row flex-wrap items-center justify-end gap-1">
                <ToggleGroup
                  variant="outline"
                  size="xs"
                  value={[panelMode()]}
                  onChange={({ value }) => {
                    const next = value[0];
                    if (next === "chat" || next === "research") panelMode.set(next);
                  }}
                  accessibilityLabel="对话模式"
                >
                  <ToggleGroupItem value="chat" accessibilityLabel="切换到策略对话">
                    <Text class="text-xs text-current">策略对话</Text>
                  </ToggleGroupItem>
                  <ToggleGroupItem value="research" accessibilityLabel="切换到深度研究">
                    <Text class="text-xs text-current">深度研究</Text>
                  </ToggleGroupItem>
                </ToggleGroup>
                <View class="mx-1 h-5 w-px bg-border" />
                <If when={windowSize().width >= 1100}>
                  <Button
                    variant="outline"
                    size="xs"
                    disabled={!activeSession()}
                    onPress={() => doExport("markdown")}
                    loading={exporting() === "markdown"}
                    accessibilityLabel="导出会话 Markdown"
                  >
                    <Text class="text-xs text-current">导出 Markdown</Text>
                  </Button>
                  <Button
                    variant="outline"
                    size="xs"
                    disabled={!activeSession()}
                    onPress={() => doExport("json")}
                    loading={exporting() === "json"}
                    accessibilityLabel="导出会话 JSON"
                  >
                    <Text class="text-xs text-current">导出 JSON</Text>
                  </Button>
                </If>
                <If when={windowSize().width < 1100}>
                  <DropdownMenu
                    trigger={
                      <Button variant="outline" size="xs" disabled={!activeSession()} accessibilityLabel="导出会话">
                        <Text class="text-xs text-current">导出</Text>
                        <Icon icon={ChevronDown} size={12} class="text-current" />
                      </Button>
                    }
                  >
                    <DropdownMenuItem onSelect={() => doExport("markdown")} accessibilityLabel="导出会话 Markdown">
                      导出 Markdown
                    </DropdownMenuItem>
                    <DropdownMenuItem onSelect={() => doExport("json")} accessibilityLabel="导出会话 JSON">
                      导出 JSON
                    </DropdownMenuItem>
                  </DropdownMenu>
                </If>
                <Button variant="outline" size="xs" onPress={newSession} disabled={conversationBusy()} accessibilityLabel="开始新会话">
                  <Icon icon={Plus} size={14} class="text-current" />
                  <Text class="text-xs text-current">新会话</Text>
                </Button>
              </View>
            </View>

            <If when={exportError()}>
              <View class="border-b border-border px-3 py-2">
                <Text class="text-xs text-destructive">导出失败：{exportError()}</Text>
              </View>
            </If>
            <If when={exportResult() !== null}>
              <View class="gap-1 border-b border-border bg-card px-3 py-2">
                <View class="flex-row items-center justify-between gap-2">
                  <Text class="text-xs font-medium text-foreground">
                    会话导出（{exportFormat() === "json" ? "JSON" : "Markdown"}）
                  </Text>
                  <Button
                    variant="ghost"
                    size="xs"
                    onPress={() => {
                      exportResult.set(null);
                      exportError.set(null);
                    }}
                    accessibilityLabel="关闭导出预览"
                  >
                    <Text class="text-xs text-current">关闭</Text>
                  </Button>
                </View>
                <Scroll class="max-h-40" contentClass="gap-0">
                  <Each of={(exportResult() ?? "").split("\n")} key={(line, index) => `${index}-${line}`}>
                    {(line) => (
                      <Text class="select-text font-mono text-xs text-foreground">{line() || " "}</Text>
                    )}
                  </Each>
                </Scroll>
              </View>
            </If>

            <If when={panelMode() === "chat"}>
            <Scroll class="min-h-0 flex-1" contentClass="gap-3 p-4">
                <If when={loadingSession()}>
                  <LoadingCard rows={2} label="正在加载会话消息" />
                </If>
                <If when={!loadingSession() && turns().length === 0}>
                  <EmptyState
                    icon={Bot}
                    title="开始新的策略对话"
                    description={
                      selectedStrategyInfo()
                        ? `已选择「${selectedStrategyInfo()?.name}」，在下方输入股票代码或问题开始对话。`
                        : "请选择左侧策略，在下方输入股票代码或问题开始对话。"
                    }
                  />
                </If>
                <If when={!loadingSession() && turns().length > 0}>
                  <Each of={turns()} key={(item) => item.id}>
                    {(item) => <MessageBubble turn={item()} />}
                  </Each>
                </If>
                <If when={pending() || background()}>
                  <View class="flex-row items-center gap-2" accessibilityLiveRegion="polite">
                    <Icon icon={Sparkles} size={14} class="text-muted-foreground" />
                    <Text class="text-xs text-muted-foreground">
                      {background() ? "后台任务执行中…" : "策略助手正在分析…"}
                    </Text>
                  </View>
                </If>
              </Scroll>
  
              <If when={chatError()}>
                <View class="border-t border-border px-3 py-2">
                  <View class="flex-row items-center gap-1.5 rounded-(--radius-sm) bg-destructive/10 px-2 py-1.5">
                    <Icon icon={CircleAlert} size={14} class="text-destructive" />
                    <Text class="min-w-0 flex-1 text-xs text-destructive">{chatError()}</Text>
                  </View>
                </View>
              </If>
  
              <View class="gap-1.5 border-t border-border bg-card px-3 py-3">
                <View class="flex-row items-center gap-2">
                  <View class="min-w-0 flex-1">
                    <Input
                      value={draft()}
                      onChange={({ value }) => {
                        draft.set(value);
                        if (formError()) formError.set("");
                      }}
                      onSubmit={() => send()}
                      placeholder="输入股票代码或问题，例如：分析 600519 的均线趋势"
                      accessibilityLabel="策略问股输入"
                      cleanable={true}
                      disabled={conversationBusy()}
                    />
                  </View>
                  <If when={pending() && !orchestrateMode()}>
                    <Button variant="outline" onPress={stopGeneration} accessibilityLabel="停止生成">
                      <Text class="text-sm text-current">停止</Text>
                    </Button>
                  </If>
                  <Button
                    onPress={() => send()}
                    loading={pending()}
                    disabled={conversationBusy()}
                    accessibilityLabel="发送问题"
                  >
                    <Icon icon={Sparkles} size={16} class="text-current" />
                    <Text class="text-sm text-current">发送</Text>
                  </Button>
                </View>
                <View class="flex-row flex-wrap items-center gap-2">
                  <Switch
                    checked={orchestrateMode()}
                    onChange={({ checked }) => orchestrateMode.set(checked)}
                    accessibilityLabel="多角色编排"
                    size="sm"
                  >
                    <Text class="text-xs text-foreground">多角色编排</Text>
                  </Switch>
                  <Button
                    variant="outline"
                    size="sm"
                    onPress={() => runBackground()}
                    loading={background()}
                    disabled={conversationBusy()}
                    accessibilityLabel="后台执行"
                  >
                    <Text class="text-xs text-current">后台执行</Text>
                  </Button>
                </View>
                <If when={formError()}>
                  <Text class="text-xs text-destructive">{formError()}</Text>
                </If>
                <Text class="text-xs text-muted-foreground">
                  {selectedStrategyInfo()
                    ? `当前策略：${selectedStrategyInfo()?.name}`
                    : "未选择策略，将由默认策略应答"}
                </Text>
              </View>
            </If>

            <If when={panelMode() === "research"}>
              <Scroll class="min-h-0 flex-1" contentClass="gap-3 p-4">
                <View class="gap-2 rounded-(--radius-md) border border-border bg-card p-3">
                  <Text class="text-sm font-semibold text-foreground">深度研究</Text>
                  <Text class="text-xs text-muted-foreground">提交研究问题，可选指定股票代码；系统将调用研究型技能并返回结构化结论与来源。</Text>
                  <Textarea
                    value={researchQuestion()}
                    onChange={({ value }) => {
                      researchQuestion.set(value);
                      if (researchError()) researchError.set("");
                    }}
                    placeholder="例如：分析 600519 当前的估值水平与主要风险"
                    accessibilityLabel="深度研究问题"
                    class="min-h-[96px]"
                  />
                  <Input
                    value={researchCode()}
                    onChange={({ value }) => researchCode.set(value)}
                    placeholder="可选股票代码，例如 600519"
                    accessibilityLabel="深度研究股票代码"
                  />
                  <View class="flex-row items-center gap-2">
                    <Button onPress={submitResearch} loading={researchBusy()} accessibilityLabel="开始深度研究">
                      <Text class="text-sm text-current">开始深度研究</Text>
                    </Button>
                  </View>
                  <If when={researchError()}>
                    <Text class="text-xs text-destructive">{researchError()}</Text>
                  </If>
                </View>
                <If when={researchBusy()}>
                  <LoadingCard rows={3} label="正在执行深度研究" />
                </If>
                <If when={researchResult() && researchResult()!.success}>
                  <View class="gap-2 rounded-(--radius-md) border border-border bg-card p-3">
                    <Text class="text-sm font-semibold text-foreground">研究结果</Text>
                    <Text class="select-text text-sm text-foreground">{researchResult()!.content || "（无内容）"}</Text>
                    <If when={(researchResult()!.sources?.length ?? 0) > 0}>
                      <Text class="text-xs font-medium text-muted-foreground">参考来源</Text>
                      <Each of={(researchResult()!.sources ?? []).map(researchSourceText)} key={(source, index) => `${index}-${source}`}>
                        {(source) => (
                          <Text class="select-text text-xs text-muted-foreground">
                            · {source()}
                          </Text>
                        )}
                      </Each>
                    </If>
                  </View>
                </If>
              </Scroll>
            </If>
          </View>
        </View>
      </If>

      <AlertDialog
        open={pendingDeleteSession() !== null}
        onOpenChange={({ open, reason }) => {
          if (!open && reason !== "select") pendingDeleteSession.set(null);
        }}
      >
        <AlertDialogContent size="sm">
          <AlertDialogHeader>
            <AlertDialogTitle>删除会话「{pendingDeleteSession()?.title ?? ""}」？</AlertDialogTitle>
            <AlertDialogDescription>会话及其消息记录将被永久删除，无法恢复。</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel accessibilityLabel="取消删除会话">取消</AlertDialogCancel>
            <AlertDialogAction accessibilityLabel="确认删除会话" onPress={doRemoveSession}>
              <Text class="text-sm text-current">删除会话</Text>
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      <AlertDialog
        open={pendingDeleteStrategy() !== null}
        onOpenChange={({ open, reason }) => {
          if (!open && reason !== "select") pendingDeleteStrategy.set(null);
        }}
      >
        <AlertDialogContent size="sm">
          <AlertDialogHeader>
            <AlertDialogTitle>删除策略「{pendingDeleteStrategy()?.name ?? ""}」？</AlertDialogTitle>
            <AlertDialogDescription>删除后该自定义策略将不可再用，无法恢复。</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel accessibilityLabel="取消删除策略">取消</AlertDialogCancel>
            <AlertDialogAction accessibilityLabel="确认删除策略" onPress={doRemoveStrategy} loading={!!deletingStrategy()}>
              <Text class="text-sm text-current">删除策略</Text>
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </View>
  );
}
