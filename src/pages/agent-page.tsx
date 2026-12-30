import { Scroll, Text, View, resource, signal } from "nsh";
import { Icon } from "nsh-icon";
import {
  Bot,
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
  Badge,
  Button,
  Input,
  toast,
} from "nsh-ui";
import {
  deleteAgentSession,
  errorMessage,
  fetchAgentSessions,
  fetchAgentSessionMessages,
  fetchAgentStatus,
  fetchAgentStrategies,
  isServiceUnavailable,
  sendAgentChat,
  type AgentChatMessage,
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

interface ChatTurn {
  id: number;
  role: string;
  content: string;
}

let turnSeq = 0;

function turnOf(message: AgentChatMessage): ChatTurn {
  turnSeq += 1;
  return {
    id: turnSeq,
    role: String(message.role ?? "assistant"),
    content: String(message.content ?? ""),
  };
}

function turn(role: string, content: string): ChatTurn {
  turnSeq += 1;
  return { id: turnSeq, role, content };
}

function roleLabel(role: string): string {
  if (role === "user") return "我";
  if (role === "assistant") return "策略助手";
  return role;
}

function StrategyCard(props: { strategy: AgentStrategy; selected: boolean; isDefault: boolean; onSelect: () => void }) {
  return (
    <Button
      variant={props.selected ? "default" : "outline"}
      class="h-auto w-full justify-start px-3 py-2"
      onPress={props.onSelect}
      accessibilityLabel={`选择策略 ${props.strategy.name}`}
    >
      <View class="min-w-0 flex-1 items-start gap-1">
        <View class="w-full flex-row items-center justify-between gap-2">
          <Text class="min-w-0 flex-1 truncate text-sm font-medium text-current">{props.strategy.name}</Text>
          <If when={props.isDefault}>
            <Badge variant={props.selected ? "secondary" : "success"} presentation="dot">默认</Badge>
          </If>
        </View>
        <Text class="text-xs text-current opacity-80">{props.strategy.description}</Text>
        <If when={props.strategy.category}>
          <Text class="text-[11px] text-current opacity-70">{props.strategy.category}</Text>
        </If>
      </View>
    </Button>
  );
}

function MessageBubble(props: { turn: ChatTurn }) {
  const isUser = () => props.turn.role === "user";
  return (
    <View class={`w-full flex-row gap-2 ${isUser() ? "justify-end" : "justify-start"}`}>
      <If when={!isUser()}>
        <View class="size-7 shrink-0 items-center justify-center rounded-(--radius-sm) bg-muted">
          <Icon icon={Bot} size={14} class="text-muted-foreground" />
        </View>
      </If>
      <View class={`max-w-[80%] gap-1 rounded-(--radius-md) px-3 py-2 ${isUser() ? "bg-primary" : "border border-border bg-card"}`}>
        <Text class={`text-xs font-medium ${isUser() ? "text-primary-foreground" : "text-muted-foreground"}`}>
          {roleLabel(props.turn.role)}
        </Text>
        <Text class={`select-text text-sm ${isUser() ? "text-primary-foreground" : "text-foreground"}`}>
          {props.turn.content}
        </Text>
      </View>
    </View>
  );
}

export function AgentPage() {
  const refreshTick = signal(0);
  const sessionsTick = signal(0);
  const selectedStrategyId = signal("");
  const activeSession = signal<string | null>(null);
  const turns = signal<ChatTurn[]>([]);
  const draft = signal("");
  const pending = signal(false);
  const loadingSession = signal(false);
  const chatError = signal<string | null>(null);
  const formError = signal("");

  const strategies = resource(refreshTick, async (_tick, { signal: abort }) =>
    fetchAgentStrategies(abort),
  );
  const status = resource(refreshTick, async (_tick, { signal: abort }) =>
    fetchAgentStatus(abort),
  );
  const sessions = resource(sessionsTick, async (_tick, { signal: abort }) =>
    fetchAgentSessions({ limit: 50 }, abort),
  );

  const unavailable = () =>
    isServiceUnavailable(strategies.error()) || isServiceUnavailable(sessions.error());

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
    refreshTick.set(refreshTick() + 1);
    sessionsTick.set(sessionsTick() + 1);
  };
  const refreshSessions = () => sessionsTick.set(sessionsTick() + 1);

  const newSession = () => {
    activeSession.set(null);
    turns.set([]);
    chatError.set(null);
    formError.set("");
    draft.set("");
  };

  const openSession = async (sessionId: string) => {
    if (loadingSession()) return;
    activeSession.set(sessionId);
    turns.set([]);
    chatError.set(null);
    formError.set("");
    loadingSession.set(true);
    try {
      const detail = await fetchAgentSessionMessages(sessionId);
      turns.set((detail.messages ?? []).map(turnOf));
      const selected = detail.session_state?.selected_skill_ids;
      if (selected && selected.length > 0) selectedStrategyId.set(selected[0]);
    } catch (err) {
      chatError.set(errorMessage(err));
    } finally {
      loadingSession.set(false);
    }
  };

  const removeSession = async (sessionId: string, title: string) => {
    try {
      await deleteAgentSession(sessionId);
      if (activeSession() === sessionId) newSession();
      refreshSessions();
      toast("会话已删除", { kind: "success", description: title });
    } catch (err) {
      toast("删除会话失败", { kind: "error", description: errorMessage(err) });
    }
  };

  const selectStrategy = (id: string) => {
    selectedStrategyId.set(id);
  };

  const send = async () => {
    const text = draft().trim();
    if (!text) {
      formError.set("请输入股票代码或问题");
      return;
    }
    if (pending()) return;
    formError.set("");
    chatError.set(null);
    const strategy = selectedStrategy();
    turns.set([...turns(), turn("user", text)]);
    draft.set("");
    pending.set(true);
    try {
      const response = await sendAgentChat({
        message: text,
        session_id: activeSession(),
        skills: strategy ? [strategy] : null,
      });
      const content = response.content || response.error || "（空响应）";
      turns.set([...turns(), turn("assistant", content)]);
      if (response.session_id) activeSession.set(response.session_id);
      if (!response.success && response.error) chatError.set(response.error);
      refreshSessions();
    } catch (err) {
      chatError.set(errorMessage(err));
      toast("发送失败", { kind: "error", description: errorMessage(err) });
    } finally {
      pending.set(false);
    }
  };

  const headerBadge = () => {
    const info = status();
    if (info) {
      return (
        <Badge variant={info.available ? "success" : "secondary"} presentation="dot">
          {info.backend || "agent-core"}
        </Badge>
      );
    }
    return <Badge variant="secondary" presentation="dot">agent-core</Badge>;
  };

  return (
    <View class="min-h-0 flex-1 flex-col">
      <View class="gap-3 px-4 pt-4 pb-3 md:px-6 md:pt-6">
        <PageHeader
          title="策略问股"
          description="选择内置策略，围绕个股与市场向 AI 助手提问并保留会话记录。"
          badge={headerBadge()}
        />
        <If when={status() && !status()?.available}>
          <Alert variant="warning" icon="info" role="none">
            <AlertTitle>Agent 后端当前不可用</AlertTitle>
            <AlertDescription>
              {status()?.message || "agent-core 尚未就绪，请检查 LLM provider 与后端配置。"}
            </AlertDescription>
          </Alert>
        </If>
      </View>

      <If when={unavailable()}>
        <View class="px-4 md:px-6">
          <DisabledAlert
            title="策略问股不可用"
            detail="策略问股服务暂时不可用（HTTP 503）。请确认 agent-core 与 llm-core 插件已启用后重试。"
            onRetry={retryAll}
          />
        </View>
      </If>

      <If when={!unavailable()}>
        <View class="min-h-0 flex-1 flex-row gap-4 px-4 pb-4 md:px-6 md:pb-6">
          <Scroll class="w-[280px] shrink-0" contentClass="gap-4">
            <View class="gap-2">
              <SectionHeading
                title="分析策略"
                meta={strategies() ? `${strategyItems().length} 个` : undefined}
                action={
                  <Button
                    variant="ghost"
                    size="xs"
                    iconOnly
                    accessibilityLabel="刷新策略列表"
                    onPress={() => strategies.refetch()}
                  >
                    <Icon icon={RefreshCw} size={14} class="text-current" />
                  </Button>
                }
              />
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
                  description="agent-core 尚未加载任何内置策略包。"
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
                      />
                    )}
                  </Each>
                </View>
              </If>
            </View>

            <View class="gap-2">
              <SectionHeading
                title="历史会话"
                meta={sessions() ? `${sessionItems().length} 个` : undefined}
                action={
                  <Button variant="ghost" size="xs" onPress={newSession} accessibilityLabel="新建会话">
                    <Icon icon={Plus} size={14} class="text-current" />
                    <Text class="text-xs text-current">新会话</Text>
                  </Button>
                }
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
                          class="h-auto min-w-0 flex-1 justify-start px-2 py-1"
                          onPress={() => openSession(item().session_id)}
                          accessibilityLabel={`打开会话 ${item().title}`}
                        >
                          <View class="min-w-0 flex-1 items-start gap-0.5">
                            <Text class="w-full truncate text-sm text-foreground">{item().title}</Text>
                            <View class="flex-row items-center gap-1">
                              <Icon icon={Clock} size={11} class="text-muted-foreground" />
                              <Text class="text-[11px] text-muted-foreground">
                                {item().message_count} 条消息
                                {item().last_active ? ` · ${item().last_active}` : ""}
                              </Text>
                            </View>
                          </View>
                        </Button>
                        <Button
                          variant="ghost"
                          size="xs"
                          iconOnly
                          accessibilityLabel={`删除会话 ${item().title}`}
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
          </Scroll>

          <View class="min-w-0 flex-1 overflow-hidden rounded-(--radius-md) border border-border bg-background">
            <View class="flex-row items-center justify-between gap-2 border-b border-border bg-card px-3 py-2">
              <View class="min-w-0 flex-1 gap-0.5">
                <Text class="truncate text-sm font-semibold text-foreground">
                  {selectedStrategyInfo()?.name ?? "策略对话"}
                </Text>
                <Text class="truncate text-xs text-muted-foreground">
                  {activeSession() ? `会话 ${activeSession()}` : "新会话"}
                  {selectedStrategyInfo() ? ` · ${selectedStrategyInfo()?.description}` : ""}
                </Text>
              </View>
              <Button variant="outline" size="xs" onPress={newSession} accessibilityLabel="开始新会话">
                <Icon icon={Plus} size={14} class="text-current" />
                <Text class="text-xs text-current">新会话</Text>
              </Button>
            </View>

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
              <If when={pending()}>
                <View class="flex-row items-center gap-2">
                  <Icon icon={Sparkles} size={14} class="text-muted-foreground" />
                  <Text class="text-xs text-muted-foreground">策略助手正在分析…</Text>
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
                  />
                </View>
                <Button
                  onPress={() => send()}
                  loading={pending()}
                  disabled={pending()}
                  accessibilityLabel="发送问题"
                >
                  <Icon icon={Sparkles} size={16} class="text-current" />
                  <Text class="text-sm text-current">发送</Text>
                </Button>
              </View>
              <If when={formError()}>
                <Text class="text-xs text-destructive">{formError()}</Text>
              </If>
              <Text class="text-[11px] text-muted-foreground">
                {selectedStrategyInfo()
                  ? `当前策略：${selectedStrategyInfo()?.name}`
                  : "未选择策略，将由默认策略应答"}
              </Text>
            </View>
          </View>
        </View>
      </If>
    </View>
  );
}
