import { Scroll, Text, View, resource, signal, windowSize } from "nsh";
import { Icon } from "nsh-icon";
import {
  Bell,
  Blocks,
  CircleAlert,
  CircleCheck,
  Clock,
  Database,
  FileUp,
  Gauge,
  Info,
  Palette,
  Plug,
  RefreshCw,
  Search,
  Server,
  SlidersHorizontal,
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
  FieldDescription,
  FieldLabel,
  Input,
  Select,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
  toast,
  type BadgeVariant,
  type SelectItem,
} from "nsh-ui";
import {
  fetchAuthStatus,
  fetchHealth,
  fetchPlugins,
  isServiceUnavailable,
  type Health,
  type PluginStatus,
} from "../api";
import { fmtDateTime, pluginFailureMessage, pluginStateLabel } from "../format";
import { DisabledAlert, ErrorAlert, LoadingCard, PageHeader, SectionHeading, StatTile } from "../components";
import {
  appLanguage,
  appearance,
  setAppLanguage,
  setAppearance,
  type Appearance,
  type AppLanguage,
} from "../store";

type SettingsSection =
  | "overview"
  | "plugins"
  | "appearance"
  | "notifications"
  | "integrations"
  | "legacy-import"
  | "about";

const PLACEHOLDER_MESSAGE = "尚未接入（后续阶段提供）";
// 960px 的窗口减去左侧主导航后只剩约 736px，设置页在这一档改用横向 Tabs。
const NARROW_WIDTH = 1100;

const APPEARANCE_OPTIONS: SelectItem[] = [
  { value: "system", title: "跟随系统" },
  { value: "light", title: "浅色" },
  { value: "dark", title: "深色" },
];

const LANGUAGE_OPTIONS: SelectItem[] = [
  { value: "system", title: "跟随系统" },
  { value: "zh-CN", title: "简体中文" },
  { value: "en", title: "English" },
];

const APPEARANCE_LABEL: Record<Appearance, string> = {
  system: "跟随系统",
  light: "浅色",
  dark: "深色",
};

const LANGUAGE_LABEL: Record<AppLanguage, string> = {
  system: "跟随系统",
  "zh-CN": "简体中文",
  en: "English",
};

const SETUP_STATE_LABEL: Record<string, string> = {
  enabled: "已启用登录保护",
  password_retained: "登录保护未开启，已保留密码",
  no_password: "登录保护未开启，尚未设置密码",
};

function formatUptime(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value) || value < 0) return "—";
  const total = Math.floor(value);
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;
  return `${hours} 时 ${minutes} 分 ${seconds} 秒`;
}

function setupStateLabel(value: string): string {
  return SETUP_STATE_LABEL[value] ?? (value || "未知");
}

function pluginStateTone(plugin: PluginStatus): BadgeVariant {
  const state = plugin.state;
  if (typeof state === "object" || state === "failed") return "destructive";
  if (state === "running") return "success";
  if (state === "disabled" || state === "stopped") return "secondary";
  if (state === "registered" || state === "initialized") return "info";
  return "secondary";
}

function healthTone(health: Health): BadgeVariant {
  return health.status.toLowerCase() === "ok" ? "success" : "warning";
}

function OverviewPanel() {
  const healthRefresh = signal(0);
  const authRefresh = signal(0);
  const health = resource(healthRefresh, async (_tick, { signal: abort }) => fetchHealth(abort));
  const auth = resource(authRefresh, async (_tick, { signal: abort }) => fetchAuthStatus(abort));

  return (
    <View class="gap-4">
      <SectionHeading
        title="系统状态"
        description="来自宿主健康检查与认证状态的实时读数。"
        badge={<Badge variant="secondary">宿主</Badge>}
      />

      <If when={health.error()}>
        <If when={isServiceUnavailable(health.error())}>
          <DisabledAlert title="健康检查不可用" onRetry={() => health.refetch()} />
        </If>
        <If when={!isServiceUnavailable(health.error())}>
          <ErrorAlert title="无法加载系统健康状态" error={health.error()} onRetry={() => health.refetch()} />
        </If>
      </If>
      <If when={health.loading() && !health()}>
        <LoadingCard rows={2} label="正在加载系统健康状态" />
      </If>
      <If when={health()}>
        <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-4">
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <View class="flex-row items-center gap-2">
              <View class="size-8 items-center justify-center rounded-(--radius-sm) bg-muted">
                <Icon icon={Server} size={16} class="text-muted-foreground" />
              </View>
              <View class="gap-0.5">
                <Text class="text-sm font-medium text-foreground">宿主服务</Text>
                <Text class="text-xs text-muted-foreground">/api/health</Text>
              </View>
            </View>
            <Badge variant={healthTone(health()!)} presentation="dot">
              {health()!.status || "unknown"}
            </Badge>
          </View>
          <View class="flex-row flex-wrap gap-3">
            <View class="min-w-[148px] flex-1 gap-1">
              <Text class="text-xs text-muted-foreground">版本</Text>
              <Text class="font-mono text-sm text-foreground">{health()!.version || "—"}</Text>
            </View>
            <View class="min-w-[148px] flex-1 gap-1">
              <View class="flex-row items-center gap-1.5">
                <Icon icon={Clock} size={12} class="text-muted-foreground" />
                <Text class="text-xs text-muted-foreground">运行时长</Text>
              </View>
              <Text class="font-mono text-sm tabular-nums text-foreground">
                {formatUptime(health()!.uptime_seconds)}
              </Text>
            </View>
            <View class="min-w-[188px] flex-1 gap-1">
              <Text class="text-xs text-muted-foreground">服务端时间</Text>
              <Text class="font-mono text-sm tabular-nums text-foreground">
                {fmtDateTime(health()!.timestamp)}
              </Text>
            </View>
          </View>
        </View>
      </If>

      <SectionHeading
        title="登录保护"
        description="查看认证开关与密码配置状态；当前阶段仅支持登录与退出。"
        badge={<Badge variant="secondary">认证</Badge>}
      />
      <If when={auth.error()}>
        <If when={isServiceUnavailable(auth.error())}>
          <DisabledAlert title="认证功能不可用" onRetry={() => auth.refetch()} />
        </If>
        <If when={!isServiceUnavailable(auth.error())}>
          <ErrorAlert title="无法加载认证状态" error={auth.error()} onRetry={() => auth.refetch()} />
        </If>
      </If>
      <If when={auth.loading() && !auth()}>
        <LoadingCard rows={2} label="正在加载认证状态" />
      </If>
      <If when={auth()}>
        <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-4">
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <View class="flex-row items-center gap-2">
              <View class="size-8 items-center justify-center rounded-(--radius-sm) bg-muted">
                <Icon icon={Gauge} size={16} class="text-muted-foreground" />
              </View>
              <View class="gap-0.5">
                <Text class="text-sm font-medium text-foreground">认证状态</Text>
                <Text class="text-xs text-muted-foreground">/api/auth/status</Text>
              </View>
            </View>
            <Badge variant={auth()!.authEnabled ? "success" : "secondary"} presentation="dot">
              {setupStateLabel(auth()!.setupState)}
            </Badge>
          </View>
          <View class="flex-row flex-wrap gap-2">
            <Badge variant={auth()!.authEnabled ? "success" : "secondary"}>
              {auth()!.authEnabled ? "认证已开启" : "认证未开启"}
            </Badge>
            <Badge variant={auth()!.passwordSet ? "success" : "warning"}>
              {auth()!.passwordSet ? "已设置密码" : "未设置密码"}
            </Badge>
            <Badge variant={auth()!.loggedIn ? "success" : "secondary"}>
              {auth()!.loggedIn ? "已登录" : "未登录"}
            </Badge>
            <Badge variant="secondary">
              {auth()!.passwordChangeable ? "支持改密" : "暂不支持改密"}
            </Badge>
          </View>
        </View>
      </If>
    </View>
  );
}

function PluginRow(props: { plugin: PluginStatus }) {
  const plugin = () => props.plugin;
  const failure = () => pluginFailureMessage(props.plugin.state);
  const stateTone = () => pluginStateTone(props.plugin);
  const capabilities = () => plugin().capabilities;
  const requires = () => plugin().requires;
  const provides = () => plugin().provides;
  return (
    <View class="gap-3 border-b border-border px-4 py-3 last:border-b-0">
      <View class="flex-row flex-wrap items-start justify-between gap-3">
        <View class="min-w-[180px] flex-1 gap-1">
          <View class="flex-row flex-wrap items-center gap-2">
            <Text class="truncate text-sm font-medium text-foreground">{plugin().name || plugin().id}</Text>
            <Badge variant="secondary">v{plugin().version || "—"}</Badge>
            <Badge variant={stateTone()} presentation="dot">
              {pluginStateLabel(plugin().state)}
            </Badge>
          </View>
          <Text class="truncate font-mono text-xs text-muted-foreground">{plugin().id}</Text>
          <If when={failure()}>
            <View class="flex-row items-start gap-1.5 rounded-(--radius-sm) bg-destructive-soft px-2 py-1.5">
              <Icon icon={CircleAlert} size={14} class="shrink-0 text-destructive" />
              <Text class="min-w-0 flex-1 text-xs text-destructive">{failure() ?? ""}</Text>
            </View>
          </If>
        </View>
        <View class="flex-row flex-wrap items-center gap-1.5">
          <Badge variant={plugin().enabled ? "success" : "secondary"}>
            {plugin().enabled ? "启用" : "禁用"}
          </Badge>
        </View>
      </View>

      <View class="flex-row flex-wrap gap-x-5 gap-y-2">
        <View class="min-w-[200px] flex-1 gap-1">
          <Text class="text-xs font-medium text-muted-foreground">provides</Text>
          <If when={provides().length > 0}>
            <View class="flex-row flex-wrap items-center gap-1">
              <Each of={provides()} key={(item) => item}>
                {(item) => <Badge variant="secondary">{item()}</Badge>}
              </Each>
            </View>
          </If>
          <If when={provides().length === 0}>
            <Text class="text-xs text-muted-foreground">—</Text>
          </If>
        </View>
        <View class="min-w-[200px] flex-1 gap-1">
          <Text class="text-xs font-medium text-muted-foreground">requires</Text>
          <If when={requires().length > 0}>
            <View class="flex-row flex-wrap items-center gap-1">
              <Each of={requires()} key={(item) => item}>
                {(item) => <Badge variant="outline">{item()}</Badge>}
              </Each>
            </View>
          </If>
          <If when={requires().length === 0}>
            <Text class="text-xs text-muted-foreground">—</Text>
          </If>
        </View>
        <View class="min-w-[240px] flex-[1.4] gap-1">
          <Text class="text-xs font-medium text-muted-foreground">
            capabilities（{capabilities().length}）
          </Text>
          <If when={capabilities().length > 0}>
            <View class="flex-row flex-wrap items-center gap-1">
              <Each of={capabilities()} key={(item) => item}>
                {(item) => <Badge variant="info">{item()}</Badge>}
              </Each>
            </View>
          </If>
          <If when={capabilities().length === 0}>
            <Text class="text-xs text-muted-foreground">—</Text>
          </If>
        </View>
      </View>
    </View>
  );
}

function PluginsPanel() {
  const query = signal("");
  const refreshTick = signal(0);
  const report = resource(refreshTick, async (_tick, { signal: abort }) => fetchPlugins(abort));

  const statuses = () => report()?.statuses ?? [];
  const startupOrder = () => report()?.startup_order ?? [];
  const filtered = () => {
    const needle = query().trim().toLowerCase();
    const rows = statuses();
    if (!needle) return rows;
    return rows.filter(
      (item) =>
        item.id.toLowerCase().includes(needle) || (item.name ?? "").toLowerCase().includes(needle),
    );
  };
  const countBy = (predicate: (item: PluginStatus) => boolean) =>
    statuses().filter(predicate).length;
  const total = () => statuses().length;
  const enabledCount = () => countBy((item) => item.enabled);
  const disabledCount = () => countBy((item) => !item.enabled);
  const failedCount = () =>
    countBy((item) => typeof item.state === "object" || item.state === "failed");

  return (
    <View class="gap-4">
      <SectionHeading
        title="插件中心"
        description="查看宿主上报的插件状态、依赖顺序与能力贡献。"
        badge={<Badge variant="secondary">只读</Badge>}
      />

      <Alert variant="default" icon="info" role="none">
        <AlertTitle>插件启停由宿主决定</AlertTitle>
        <AlertDescription>
          当前后端尚未提供启用/禁用接口，这里只展示宿主上报的只读状态。
        </AlertDescription>
      </Alert>

      <If when={report.error()}>
        <If when={isServiceUnavailable(report.error())}>
          <DisabledAlert title="插件中心不可用" onRetry={() => report.refetch()} />
        </If>
        <If when={!isServiceUnavailable(report.error())}>
          <ErrorAlert title="无法加载插件列表" error={report.error()} onRetry={() => report.refetch()} />
        </If>
      </If>
      <If when={report.loading() && !report()}>
        <LoadingCard rows={5} label="正在加载插件列表" />
      </If>

      <If when={report()}>
        <View class="flex-row flex-wrap gap-2">
          <StatTile hint="" label="插件总数" value={String(total())} icon={Blocks} />
          <StatTile hint="" label="启用" value={String(enabledCount())} tone="success" icon={CircleCheck} />
          <StatTile hint="" label="禁用" value={String(disabledCount())} tone="warning" icon={CircleAlert} />
          <StatTile hint="" label="失败" value={String(failedCount())} tone="destructive" icon={CircleAlert} />
        </View>

        <View class="gap-2 rounded-(--radius-md) border border-border bg-card p-3">
          <Field class="min-w-[220px] flex-1">
            <FieldLabel>
              <Text>搜索插件</Text>
            </FieldLabel>
            <Input
              value={query()}
              onChange={({ value }) => query.set(value)}
              placeholder="按插件 id 或 name 过滤"
              accessibilityLabel="搜索插件"
              cleanable={true}
            />
            <FieldDescription>
              显示 {filtered().length} / {total()} 个插件
            </FieldDescription>
          </Field>
          <View class="flex-row flex-wrap items-center gap-1.5">
            <Text class="text-xs text-muted-foreground">启动顺序</Text>
            <If when={startupOrder().length > 0}>
              <Each of={startupOrder()} key={(item, index) => `${index}-${item}`}>
                {(item, index) => (
                  <Badge variant="secondary">
                    {index() + 1}. {item()}
                  </Badge>
                )}
              </Each>
            </If>
            <If when={startupOrder().length === 0}>
              <Text class="text-xs text-muted-foreground">—</Text>
            </If>
          </View>
        </View>

        <If when={total() === 0}>
          <Empty class="border border-dashed border-border">
            <EmptyHeader>
              <EmptyMedia variant="icon">
                <Icon icon={Plug} size={20} class="text-muted-foreground" />
              </EmptyMedia>
              <EmptyTitle>暂无插件</EmptyTitle>
              <EmptyDescription>宿主尚未上报任何插件状态。</EmptyDescription>
            </EmptyHeader>
            <EmptyContent>
              <Button
                variant="outline"
                size="sm"
                onPress={() => report.refetch()}
                accessibilityLabel="重新加载插件列表"
              >
                <Icon icon={RefreshCw} size={14} class="text-current" />
                <Text class="text-sm text-current">重新加载</Text>
              </Button>
            </EmptyContent>
          </Empty>
        </If>
        <If when={total() > 0 && filtered().length === 0}>
          <Empty class="border border-dashed border-border">
            <EmptyHeader>
              <EmptyMedia variant="icon">
                <Icon icon={Search} size={20} class="text-muted-foreground" />
              </EmptyMedia>
              <EmptyTitle>没有匹配的插件</EmptyTitle>
              <EmptyDescription>换一个关键词，或清空搜索条件。</EmptyDescription>
            </EmptyHeader>
            <EmptyContent>
              <Button
                variant="outline"
                size="sm"
                onPress={() => query.set("")}
                accessibilityLabel="清空插件搜索"
              >
                清空搜索
              </Button>
            </EmptyContent>
          </Empty>
        </If>
        <If when={filtered().length > 0}>
          <View class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
            <View class="flex-row flex-wrap items-center justify-between gap-2 border-b border-border bg-muted px-4 py-2">
              <Text class="text-sm font-medium text-foreground">插件列表</Text>
              <Text class="text-xs text-muted-foreground">
                共 {total()} 个 · 只读状态由宿主维护
              </Text>
            </View>
            <Each of={filtered()} key={(item) => item.id}>
              {(item) => <PluginRow plugin={item()} />}
            </Each>
          </View>
        </If>
      </If>
    </View>
  );
}

function AppearancePanel() {
  return (
    <View class="gap-4">
      <SectionHeading
        title="外观与语言"
        description="外观与语言偏好保存在本机，并立即应用到整个工作台。"
        badge={<Badge variant="secondary">本机偏好</Badge>}
      />
      <View class="gap-4 rounded-(--radius-md) border border-border bg-card p-4">
        <Field class="max-w-[360px]">
          <FieldLabel>
            <Text>外观</Text>
          </FieldLabel>
          <Select
            items={APPEARANCE_OPTIONS}
            value={appearance()}
            onChange={({ value }) => {
              if (value === "system" || value === "light" || value === "dark") {
                setAppearance(value);
              }
            }}
            accessibilityLabel="外观"
          />
          <FieldDescription>
            当前：{APPEARANCE_LABEL[appearance()]}。跟随系统会响应操作系统的浅色/深色切换。
          </FieldDescription>
        </Field>

        <View class="h-px bg-border" />

        <Field class="max-w-[360px]">
          <FieldLabel>
            <Text>语言</Text>
          </FieldLabel>
          <Select
            items={LANGUAGE_OPTIONS}
            value={appLanguage()}
            onChange={({ value }) => {
              if (value === "system" || value === "zh-CN" || value === "en") {
                setAppLanguage(value);
                toast("语言偏好已更新", { kind: "success" });
              }
            }}
            accessibilityLabel="语言"
          />
          <FieldDescription>
            当前：{LANGUAGE_LABEL[appLanguage()]}。界面文案会随语言偏好切换。
          </FieldDescription>
        </Field>
      </View>

      <Alert variant="default" icon="info" role="none">
        <AlertTitle>跟随系统</AlertTitle>
        <AlertDescription>
          选择跟随系统时使用操作系统的外观与语言设置；其余选项仅影响本应用。
        </AlertDescription>
      </Alert>
    </View>
  );
}

function PlaceholderPanel(props: { title: string; description: string; icon: string }) {
  return (
    <View class="gap-4">
      <SectionHeading title={props.title} description={props.description} badge={<Badge variant="secondary">阶段 4/5</Badge>} />
      <Alert variant="info" icon="info">
        <AlertTitle>{PLACEHOLDER_MESSAGE}</AlertTitle>
        <AlertDescription>
          相关后端接口将在后续阶段接入；在此之前本页不读取、不写入、也不伪造任何配置数据。
        </AlertDescription>
      </Alert>
      <Empty class="border border-dashed border-border">
        <EmptyHeader>
          <EmptyMedia variant="icon">
            <Icon icon={props.icon} size={20} class="text-muted-foreground" />
          </EmptyMedia>
          <EmptyTitle>{PLACEHOLDER_MESSAGE}</EmptyTitle>
          <EmptyDescription>{props.description}</EmptyDescription>
        </EmptyHeader>
      </Empty>
    </View>
  );
}

function AboutPanel() {
  return (
    <View class="gap-4">
      <SectionHeading
        title="关于"
        description="Daily Stock Analysis 的应用信息与实现说明。"
        badge={<Badge variant="secondary">v1.0.0</Badge>}
      />
      <View class="gap-4 rounded-(--radius-md) border border-border bg-card p-4">
        <View class="flex-row items-center gap-3">
          <View class="size-11 items-center justify-center rounded-(--radius-md) bg-accent">
            <Icon icon={Gauge} size={22} class="text-accent-foreground" />
          </View>
          <View class="min-w-0 flex-1 gap-0.5">
            <Text class="truncate text-base font-semibold text-foreground">Daily Stock Analysis</Text>
            <Text class="text-xs text-muted-foreground">股票智能分析 · 决策工作台</Text>
          </View>
        </View>

        <View class="flex-row flex-wrap gap-3">
          <View class="min-w-[148px] flex-1 gap-1">
            <Text class="text-xs text-muted-foreground">应用名</Text>
            <Text class="text-sm text-foreground">Daily Stock Analysis</Text>
          </View>
          <View class="min-w-[148px] flex-1 gap-1">
            <Text class="text-xs text-muted-foreground">版本</Text>
            <Text class="font-mono text-sm text-foreground">1.0.0</Text>
          </View>
          <View class="min-w-[188px] flex-1 gap-1">
            <Text class="text-xs text-muted-foreground">技术栈</Text>
            <Text class="text-sm text-foreground">Rust 插件宿主 + NSH 界面</Text>
          </View>
        </View>

        <View class="h-px bg-border" />

        <View class="gap-2">
          <View class="flex-row items-center gap-2">
            <Icon icon={Info} size={14} class="text-muted-foreground" />
            <Text class="text-sm font-medium text-foreground">Rust + NSH 重写说明</Text>
          </View>
          <Text class="text-sm leading-5 text-muted-foreground">
            本应用是原 Python 版的 Rust/NSH 重写：业务能力下沉到 Rust 插件宿主，界面由
            NSH 以 TSX 编写。插件按依赖拓扑启动、隔离故障并向宿主上报状态；界面只通过
            统一 API 封装访问服务端，不直接读写本地数据库。
          </Text>
        </View>
      </View>
    </View>
  );
}

interface SectionItem {
  id: SettingsSection;
  label: string;
  icon: string;
}

const SECTION_GROUPS: { title: string; items: SectionItem[] }[] = [
  {
    title: "系统",
    items: [
      { id: "overview", label: "概览", icon: Gauge },
      { id: "plugins", label: "插件中心", icon: Plug },
      { id: "appearance", label: "外观与语言", icon: Palette },
    ],
  },
  {
    title: "集成",
    items: [
      { id: "notifications", label: "通知渠道", icon: Bell },
      { id: "integrations", label: "LLM 与数据源", icon: Database },
      { id: "legacy-import", label: "旧数据导入", icon: FileUp },
    ],
  },
  {
    title: "关于",
    items: [{ id: "about", label: "关于", icon: Info }],
  },
];

const ALL_SECTIONS: SectionItem[] = SECTION_GROUPS.flatMap((group) => group.items);

function sectionLabel(id: string): string {
  return ALL_SECTIONS.find((item) => item.id === id)?.label ?? id;
}

function SectionPanel(props: { section: SettingsSection }) {
  const section = () => props.section;
  return (
    <View class="gap-4">
      <If when={section() === "overview"}>
        <OverviewPanel />
      </If>
      <If when={section() === "plugins"}>
        <PluginsPanel />
      </If>
      <If when={section() === "appearance"}>
        <AppearancePanel />
      </If>
      <If when={section() === "notifications"}>
        <PlaceholderPanel
          title="通知渠道"
          description="邮件、Webhook 等通知渠道的配置与测试。"
          icon={Bell}
        />
      </If>
      <If when={section() === "integrations"}>
        <PlaceholderPanel
          title="LLM 与数据源"
          description="LLM Provider、行情与资讯数据源的密钥和优先级配置。"
          icon={Database}
        />
      </If>
      <If when={section() === "legacy-import"}>
        <PlaceholderPanel
          title="旧数据导入"
          description="从旧版 Python 工作区导入自选、历史报告与设置。"
          icon={FileUp}
        />
      </If>
      <If when={section() === "about"}>
        <AboutPanel />
      </If>
    </View>
  );
}

export function SettingsPage() {
  const section = signal<SettingsSection>("overview");
  const narrow = () => windowSize().width < NARROW_WIDTH;

  return (
    <Scroll class="flex-1 min-h-0" contentClass="gap-4 p-4 md:p-6">
      <PageHeader
        title="系统设置"
        description="系统状态、插件中心、外观语言与应用信息。"
        badge={<Badge variant="secondary" presentation="dot">NSH 0.11 · 混合模式</Badge>}
      />

      <If when={narrow()}>
        <Tabs
          value={section()}
          onChange={({ value }) => section.set(value as SettingsSection)}
          orientation="horizontal"
          class="w-full gap-4"
        >
          <TabsList variant="outline" size="sm" overflow="scroll" accessibilityLabel="设置分组">
            <Each of={ALL_SECTIONS} key={(item) => item.id}>
              {(item) => (
                <TabsTrigger value={item().id}>
                  <Icon icon={item().icon} size={14} class="shrink-0" />
                  <Text class="truncate">{item().label}</Text>
                </TabsTrigger>
              )}
            </Each>
          </TabsList>
          <TabsContent value={section()} class="min-w-0 flex-1">
            <SectionPanel section={section()} />
          </TabsContent>
        </Tabs>
      </If>
      <If when={!narrow()}>
        <Tabs
          value={section()}
          onChange={({ value }) => section.set(value as SettingsSection)}
          orientation="vertical"
          class="w-full flex-row gap-5"
        >
          <View class="w-[212px] shrink-0 gap-4 self-start rounded-(--radius-md) border border-border bg-card p-2">
            <Each of={SECTION_GROUPS} key={(group) => group.title}>
              {(group) => (
                <View class="gap-1">
                  <Text class="px-2 pb-1 text-xs font-medium text-muted-foreground">{group().title}</Text>
                  <TabsList variant="line" size="sm" accessibilityLabel={`${group().title}分组`}>
                    <Each of={group().items} key={(item) => item.id}>
                      {(item) => (
                        <TabsTrigger value={item().id} class="w-full justify-start">
                          <Icon icon={item().icon} size={14} class="shrink-0" />
                          <Text class="truncate">{item().label}</Text>
                        </TabsTrigger>
                      )}
                    </Each>
                  </TabsList>
                </View>
              )}
            </Each>
            <View class="mt-1 gap-1 border-t border-border px-2 pt-3">
              <View class="flex-row items-center gap-1.5">
                <Icon icon={SlidersHorizontal} size={12} class="text-muted-foreground" />
                <Text class="text-xs text-muted-foreground">当前分组</Text>
              </View>
              <Text class="text-sm font-medium text-foreground">{sectionLabel(section())}</Text>
            </View>
          </View>
          <TabsContent value={section()} class="min-w-0 flex-1">
            <SectionPanel section={section()} />
          </TabsContent>
        </Tabs>
      </If>
    </Scroll>
  );
}
