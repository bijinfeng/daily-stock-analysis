import { Scroll, Text, View, effect, resource, signal, windowSize, type ScrollRef } from "nsh";
import { Icon } from "nsh-icon";
import {
  Bell,
  Blocks,
  CircleAlert,
  CircleCheck,
  Clock,
  Database,
  Download,
  FileUp,
  Gauge,
  Info,
  Palette,
  Plug,
  RefreshCw,
  Search,
  Server,
  ShieldCheck,
  SlidersHorizontal,
} from "nsh-icon-lucide";
import {
  Accordion,
  AccordionItem,
  AccordionPanel,
  AccordionTrigger,
  Alert,
  AlertAction,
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
  Empty,
  EmptyContent,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  Field,
  FieldDescription,
  FieldLabel,
  Progress,
  Tabs,
  TabsContent,
  TabsList,
  Tooltip,
  toast,
  type BadgeVariant,
  type SelectItem,
} from "nsh-ui";
import { Button, Input, NumberInput, Select, Switch, TabsTrigger, Textarea } from "../components/ui";
import {
  applyLegacyImport,
  request,
  type SystemConfigResponse,
  type SystemConfigUpdateResult,
  type SystemConfigImportResult,
  errorMessage,
  fetchAgentModels,
  fetchAgentStatus,
  fetchAuthStatus,
  fetchHealth,
  fetchNotifyChannels,
  fetchPlugins,
  fetchSchedulerStatus,
  fetchSystemConfig,
  fetchSystemConfigSchema,
  fetchSystemDoctor,
  exportSystemConfig,
  importSystemConfig,
  updateSystemConfig,
  updateAuthSettings,
  validateSystemConfig,
  runSchedulerNow,
  changePassword,
  isServiceUnavailable,
  scanLegacyImport,
  testNotifyChannel,
  validateLegacyImport,
  type AgentModel,
  type AgentStatus,
  type ConfigIssue,
  type ConfigItem,
  type ConfigSchemaField,
  type Health,
  type SchedulerRunResult,
  type SchedulerStatus,
  type SystemConfigExport,
  type SystemDoctor,
  type LegacyImportApplyResult,
  type LegacyImportItem,
  type LegacyImportScan,
  type LegacyImportValidateResult,
  type NotifyChannelInfo,
  type NotifyTestResult,
  type PluginStatus,
} from "../api";
import { fmtDateTime, pluginFailureMessage, pluginStateLabel } from "../format";
import { configDraftValue, configFailureMessage, configInputValue, isSensitiveConfig, redactConfigExport, schedulerOutcome, validHealthResponse } from "../settings-config";
import { navigate } from "../router";
import {
  checkForUpdate,
  currentAppVersion,
  discoveredUpdate,
  downloadUpdate,
  formatUpdateProgress,
  installAndRestart,
  installOnQuit,
  openUpdateUrl,
  setDiscoveredUpdate,
  updateProgressPercent,
  updaterErrorMessage,
  type AppUpdate,
  type UpdateProgress,
} from "../updater";
import { DisabledAlert, ErrorAlert, LoadingCard, PageHeader, SectionHeading, StatTile } from "../components";
import {
  appearance,
  setAppearance,
  type Appearance,
} from "../store";
import {
  clearServerOverride,
  getServerOverride,
  resolveServerBase,
  serverConfigRevision,
  serverSourceLabel,
  setServerOverride,
  validateServerBase,
} from "../server-config";
import {
  embeddedServerError,
  embeddedServerStatus,
  embeddedServerSupported,
  embeddedServerUrl,
  retryEmbeddedServer,
} from "../embedded-server";

type SettingsSection =
  | "overview"
  | "plugins"
  | "system-config"
  | "system-ops"
  | "appearance"
  | "server"
  | "notifications"
  | "integrations"
  | "legacy-import"
  | "about";

// 960px 的窗口减去左侧主导航后只剩约 736px，设置页在这一档改用横向 Tabs。
const NARROW_WIDTH = 1100;

const APPEARANCE_OPTIONS: SelectItem[] = [
  { value: "system", title: "跟随系统" },
  { value: "light", title: "浅色" },
  { value: "dark", title: "深色" },
];

const APPEARANCE_LABEL: Record<Appearance, string> = {
  system: "跟随系统",
  light: "浅色",
  dark: "深色",
};

const PASSWORD_MIN_LENGTH = 6;

const SETUP_STATE_LABEL: Record<string, string> = {
  enabled: "登录保护已开启",
  password_retained: "登录保护未开启（已设置密码）",
  no_password: "登录保护未开启",
};

function formatUptime(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value) || value < 0) return "—";
  const total = Math.floor(value);
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;
  const parts: string[] = [];
  if (hours > 0) parts.push(`${hours} 时`);
  if (hours > 0 || minutes > 0) parts.push(`${minutes} 分`);
  parts.push(`${seconds} 秒`);
  return parts.join(" ");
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
  const currentPassword = signal("");
  const newPassword = signal("");
  const confirmPassword = signal("");
  const changingPassword = signal(false);
  const passwordError = signal("");
  const authActionPassword = signal("");
  const authActionConfirm = signal("");
  const authActionBusy = signal(false);
  const authActionError = signal("");
  const confirmCloseOpen = signal(false);

  const setAuthEnabled = async (target: boolean) => {
    if (authActionBusy()) return;
    const current = auth()!;
    const secret = authActionPassword();
    const confirm = authActionConfirm();
    if (!target) {
      if (!secret.trim()) {
        authActionError.set("关闭登录保护前请输入当前密码");
        return;
      }
    } else if (current.passwordSet) {
      if (!secret.trim()) {
        authActionError.set("开启登录保护前请输入当前密码");
        return;
      }
    } else {
      if (!secret.trim()) {
        authActionError.set("请输入要设置的管理员密码");
        return;
      }
      if (secret.length < PASSWORD_MIN_LENGTH) {
        authActionError.set(`密码至少 ${PASSWORD_MIN_LENGTH} 位`);
        return;
      }
      if (secret !== confirm) {
        authActionError.set("两次输入的密码不一致");
        return;
      }
    }
    authActionError.set("");
    authActionBusy.set(true);
    try {
      if (target && !current.passwordSet) {
        await updateAuthSettings({ authEnabled: true, password: secret, passwordConfirm: confirm });
      } else {
        await updateAuthSettings({ authEnabled: target, currentPassword: secret });
      }
      authActionPassword.set("");
      authActionConfirm.set("");
      confirmCloseOpen.set(false);
      toast(target ? "登录保护已开启" : "登录保护已关闭", { kind: "success" });
      auth.refetch();
    } catch (err) {
      authActionError.set(errorMessage(err));
      confirmCloseOpen.set(false);
    } finally {
      authActionBusy.set(false);
    }
  };

  const submitPasswordChange = async () => {
    if (changingPassword()) return;
    if (!currentPassword().trim()) {
      passwordError.set("请输入当前密码");
      return;
    }
    if (!newPassword().trim()) {
      passwordError.set("请输入新密码");
      return;
    }
    if (newPassword().length < PASSWORD_MIN_LENGTH) {
      passwordError.set(`新密码至少 ${PASSWORD_MIN_LENGTH} 位`);
      return;
    }
    if (newPassword() !== confirmPassword()) {
      passwordError.set("两次输入的新密码不一致");
      return;
    }
    passwordError.set("");
    changingPassword.set(true);
    try {
      await changePassword({
        currentPassword: currentPassword(),
        newPassword: newPassword(),
        newPasswordConfirm: confirmPassword(),
      });
      currentPassword.set("");
      newPassword.set("");
      confirmPassword.set("");
      toast("管理员密码已修改", { kind: "success" });
      auth.refetch();
    } catch (err) {
      passwordError.set(errorMessage(err));
    } finally {
      changingPassword.set(false);
    }
  };

  return (
    <View class="gap-4">
      <SectionHeading
        title="服务状态"
        description="最近一次健康检查结果与运行信息。"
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
                <Text class="text-sm font-medium text-foreground">系统服务</Text>
                <Text class="text-xs text-muted-foreground">最近一次健康检查</Text>
              </View>
            </View>
            <Badge variant={healthTone(health()!)} presentation="dot">
              {healthTone(health()!) === "success" ? "正常" : "异常"}
            </Badge>
          </View>
          <View class="flex-row flex-wrap gap-3">
            <View class="min-w-[148px] flex-1 gap-1">
              <View class="flex-row items-center gap-1.5">
                <Icon icon={Clock} size={12} class="text-muted-foreground" />
                <Text class="text-xs text-muted-foreground">运行时长</Text>
              </View>
              <Text class="font-mono text-sm tabular-nums text-foreground">
                {formatUptime(health()!.uptimeSeconds ?? health()!.uptime_seconds)}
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
        description="管理登录保护与管理员密码。"
      />
      <If when={auth.error()}>
        <If when={isServiceUnavailable(auth.error())}>
          <DisabledAlert title="登录保护不可用" onRetry={() => auth.refetch()} />
        </If>
        <If when={!isServiceUnavailable(auth.error())}>
          <ErrorAlert title="无法加载登录保护状态" error={auth.error()} onRetry={() => auth.refetch()} />
        </If>
      </If>
      <If when={auth.loading() && !auth()}>
        <LoadingCard rows={2} label="正在加载登录保护状态" />
      </If>
      <If when={auth()}>
        <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-4">
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <View class="flex-row items-center gap-2">
              <View class="size-8 items-center justify-center rounded-(--radius-sm) bg-muted">
                <Icon icon={Gauge} size={16} class="text-muted-foreground" />
              </View>
              <View class="gap-0.5">
                <Text class="text-sm font-medium text-foreground">登录保护</Text>
              </View>
            </View>
            <Badge variant={auth()!.authEnabled ? "success" : "secondary"} presentation="dot">
              {auth()!.authEnabled ? "已开启" : "未开启"}
            </Badge>
          </View>
          <If when={auth()!.passwordSet && auth()!.authEnabled}>
            <View class="h-px bg-border" />
            <View class="gap-3">
              <Text class="text-sm font-medium text-foreground">修改密码</Text>
              <View class="flex-row flex-wrap gap-3">
                <Field class="min-w-[180px] flex-1">
                  <FieldLabel><Text>修改密码 · 当前密码</Text></FieldLabel>
                  <Input
                    value={currentPassword()}
                    onChange={({ value }) => { currentPassword.set(value); if (passwordError()) passwordError.set(""); }}
                    accessibilityLabel="当前密码"
                    masked={true}
                    autoComplete="current-password"
                  />
                </Field>
                <Field class="min-w-[180px] flex-1">
                  <FieldLabel><Text>新密码</Text></FieldLabel>
                  <Input
                    value={newPassword()}
                    onChange={({ value }) => { newPassword.set(value); if (passwordError()) passwordError.set(""); }}
                    accessibilityLabel="新密码"
                    masked={true}
                    autoComplete="new-password"
                  />
                  <FieldDescription>新密码至少 6 位。</FieldDescription>
                </Field>
                <Field class="min-w-[180px] flex-1">
                  <FieldLabel><Text>确认新密码</Text></FieldLabel>
                  <Input
                    value={confirmPassword()}
                    onChange={({ value }) => { confirmPassword.set(value); if (passwordError()) passwordError.set(""); }}
                    accessibilityLabel="确认新密码"
                    masked={true}
                    autoComplete="new-password"
                  />
                </Field>
              </View>
              <If when={passwordError()}>
                <Text class="text-xs text-destructive">{passwordError()}</Text>
              </If>
              <Button
                size="sm"
                onPress={submitPasswordChange}
                loading={changingPassword()}
                accessibilityLabel="修改密码"
                class="self-start"
              >
                <Text class="text-sm text-current">修改密码</Text>
              </Button>
            </View>
          </If>
          <View class="h-px bg-border" />
          <View class="gap-3">
            <Text class="text-sm font-medium text-foreground">登录保护设置</Text>
            <If when={auth()!.authEnabled}>
              <Field class="max-w-[420px]">
                <FieldLabel><Text>关闭登录保护 · 当前密码</Text></FieldLabel>
                <Input
                  value={authActionPassword()}
                  onChange={({ value }) => { authActionPassword.set(value); if (authActionError()) authActionError.set(""); }}
                  accessibilityLabel="登录保护当前密码"
                  masked={true}
                  autoComplete="current-password"
                />
              </Field>
              <Button
                variant="destructive"
                size="sm"
                onPress={() => confirmCloseOpen.set(true)}
                accessibilityLabel="关闭登录保护"
                class="self-start"
              >
                <Text class="text-sm text-current">关闭登录保护</Text>
              </Button>
              <AlertDialog open={confirmCloseOpen()} onOpenChange={({ open }) => confirmCloseOpen.set(open)}>
                <AlertDialogContent size="sm">
                  <AlertDialogHeader>
                    <AlertDialogTitle>关闭登录保护？</AlertDialogTitle>
                    <AlertDialogDescription>
                      关闭后，任何访问者无需密码即可进入工作台。
                    </AlertDialogDescription>
                  </AlertDialogHeader>
                  <AlertDialogFooter>
                    <AlertDialogCancel>取消</AlertDialogCancel>
                    <AlertDialogAction
                      variant="destructive"
                      loading={authActionBusy()}
                      accessibilityLabel="确认关闭登录保护"
                      onPress={() => setAuthEnabled(false)}
                    >
                      关闭登录保护
                    </AlertDialogAction>
                  </AlertDialogFooter>
                </AlertDialogContent>
              </AlertDialog>
            </If>
            <If when={!auth()!.authEnabled && auth()!.passwordSet}>
              <Field class="max-w-[420px]">
                <FieldLabel><Text>开启登录保护 · 当前密码</Text></FieldLabel>
                <Input
                  value={authActionPassword()}
                  onChange={({ value }) => { authActionPassword.set(value); if (authActionError()) authActionError.set(""); }}
                  accessibilityLabel="登录保护当前密码"
                  masked={true}
                  autoComplete="current-password"
                />
              </Field>
              <Button size="sm" loading={authActionBusy()} onPress={() => setAuthEnabled(true)} accessibilityLabel="开启登录保护" class="self-start">
                <Text class="text-sm text-current">开启登录保护</Text>
              </Button>
            </If>
            <If when={!auth()!.authEnabled && !auth()!.passwordSet}>
              <Field class="max-w-[420px]">
                <FieldLabel><Text>管理员密码 *</Text></FieldLabel>
                <Input
                  value={authActionPassword()}
                  onChange={({ value }) => { authActionPassword.set(value); if (authActionError()) authActionError.set(""); }}
                  accessibilityLabel="登录保护管理员密码"
                  masked={true}
                  autoComplete="new-password"
                />
              </Field>
              <Field class="max-w-[420px]">
                <FieldLabel><Text>确认密码 *</Text></FieldLabel>
                <Input
                  value={authActionConfirm()}
                  onChange={({ value }) => { authActionConfirm.set(value); if (authActionError()) authActionError.set(""); }}
                  accessibilityLabel="登录保护确认密码"
                  masked={true}
                  autoComplete="new-password"
                />
                <FieldDescription>密码至少 6 位；两次输入需一致。</FieldDescription>
              </Field>
              <Button size="sm" loading={authActionBusy()} onPress={() => setAuthEnabled(true)} accessibilityLabel="开启并设置密码" class="self-start">
                <Text class="text-sm text-current">开启并设置密码</Text>
              </Button>
            </If>
            <If when={authActionError()}>
              <Text class="text-xs text-destructive">{authActionError()}</Text>
            </If>
          </View>
        </View>
      </If>
    </View>
  );
}

const CORE_PLUGIN_LABEL: Record<string, string> = {
  "agent-core": "策略问股引擎",
  "alert-core": "提醒引擎",
  "analysis-core": "分析引擎",
  "backtest-core": "回测引擎",
  "bot-core": "机器人内核",
  "decision-signals-core": "决策信号引擎",
  "import-core": "旧数据导入",
  "llm-core": "LLM 服务",
  "market-core": "行情服务",
  "notify-core": "通知服务",
  "portfolio-core": "持仓服务",
  "screening-core": "选股引擎",
  "search-core": "搜索服务",
  "usage-core": "用量统计",
};

function pluginDisplayName(plugin: { id: string; name?: string | null }): string {
  return CORE_PLUGIN_LABEL[plugin.id] ?? plugin.name ?? plugin.id;
}

function PluginRow(props: { plugin: PluginStatus }) {
  const plugin = () => props.plugin;
  const failure = () => pluginFailureMessage(props.plugin.state);
  const stateTone = () => pluginStateTone(props.plugin);
  const capabilities = () => plugin().capabilities;
  const requires = () => plugin().requires;
  const provides = () => plugin().provides;
  const detailOpen = signal(false);
  return (
    <View class="gap-2 border-b border-border px-4 py-3 last:border-b-0">
      <View class="flex-row flex-wrap items-start justify-between gap-3">
        <View class="min-w-[180px] flex-1 gap-1">
          <View class="flex-row flex-wrap items-center gap-2">
            <Text class="truncate text-sm font-medium text-foreground">{pluginDisplayName(plugin())}</Text>
            <Badge variant="secondary">v{plugin().version || "—"}</Badge>
            <Badge variant={stateTone()} presentation="dot">
              {pluginStateLabel(plugin().state)}
            </Badge>
          </View>
          <If when={failure()}>
            <View class="flex-row items-start gap-1.5 rounded-(--radius-sm) bg-destructive-soft px-2 py-1.5">
              <Icon icon={CircleAlert} size={14} class="shrink-0 text-destructive" />
              <Text class="min-w-0 flex-1 text-xs text-destructive">{failure() ?? ""}</Text>
            </View>
          </If>
        </View>
        <Button
          variant="ghost"
          size="xs"
          onPress={() => detailOpen.set(!detailOpen())}
          accessibilityLabel={detailOpen() ? `收起 ${pluginDisplayName(plugin())} 技术详情` : `展开 ${pluginDisplayName(plugin())} 技术详情`}
        >
          <Text class="text-xs text-current">{detailOpen() ? "收起详情" : "技术详情"}</Text>
        </Button>
      </View>

      <If when={detailOpen()}>
        <View class="gap-2 rounded-(--radius-sm) bg-muted px-3 py-2">
          <View class="flex-row flex-wrap items-center gap-2">
            <Text class="font-mono text-xs text-muted-foreground">{plugin().id}</Text>
            <Badge variant={plugin().enabled ? "success" : "secondary"}>
              {plugin().enabled ? "启用" : "禁用"}
            </Badge>
          </View>
          <View class="flex-row flex-wrap gap-x-5 gap-y-2">
            <View class="min-w-[200px] flex-1 gap-1">
              <Text class="text-xs font-medium text-muted-foreground">提供</Text>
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
              <Text class="text-xs font-medium text-muted-foreground">依赖</Text>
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
                能力（{capabilities().length}）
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
      </If>
    </View>
  );
}

function PluginsPanel() {
  const query = signal("");
  const startupOpen = signal(false);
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
        item.id.toLowerCase().includes(needle) ||
        (item.name ?? "").toLowerCase().includes(needle) ||
        pluginDisplayName(item).toLowerCase().includes(needle),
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
        description="查看各插件的运行状态与依赖关系。"
        badge={<Badge variant="secondary">只读</Badge>}
      />

      <Alert variant="default" icon="info" role="none">
        <AlertTitle>插件由系统统一管理</AlertTitle>
        <AlertDescription>
          这里只展示各插件的当前状态；如需启用或停用插件，请联系管理员调整系统配置。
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
          <StatTile hint={`含禁用 ${disabledCount()} 个`} label="插件总数" value={String(total())} icon={Blocks} />
          <StatTile hint="随系统启动" label="启用" value={String(enabledCount())} tone="success" icon={CircleCheck} />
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
              placeholder="搜索插件名称"
              accessibilityLabel="搜索插件"
              cleanable={true}
            />
            <FieldDescription>
              显示 {filtered().length} / {total()} 个插件
            </FieldDescription>
          </Field>
          <View class="gap-1.5">
            <View class="flex-row flex-wrap items-center gap-2">
              <Text class="text-xs text-muted-foreground">启动顺序（{startupOrder().length} 个启用插件）</Text>
              <If when={startupOrder().length > 0}>
                <Button variant="ghost" size="xs" onPress={() => startupOpen.set(!startupOpen())} accessibilityLabel={startupOpen() ? "收起启动顺序" : "展开启动顺序"}>
                  <Text class="text-xs text-current">{startupOpen() ? "收起" : "展开"}</Text>
                </Button>
              </If>
            </View>
            <If when={startupOpen() && startupOrder().length > 0}>
              <View class="flex-row flex-wrap items-center gap-1.5">
                <Each of={startupOrder()} key={(item, index) => `${index}-${item}`}>
                  {(item, index) => (
                    <Badge variant="secondary">
                      {index() + 1}. {item()}
                    </Badge>
                  )}
                </Each>
              </View>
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
              <EmptyDescription>暂无可用插件。</EmptyDescription>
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
                共 {total()} 个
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

function configDisplayValue(value: unknown): string {
  if (value === null || value === undefined) return "";
  if (typeof value === "string") return value;
  if (typeof value === "number" || typeof value === "boolean") return String(value);
  return JSON.stringify(value);
}

function schemaDescription(fields: ConfigSchemaField[], key: string): string {
  const field = fields.find((item) => item.key === key);
  if (!field) return "";
  const parts: string[] = [];
  if (field.type) parts.push(field.type);
  if (field.required) parts.push("必填");
  const sensitive = isSensitiveConfig({ key, value: field.default }, field);
  if (sensitive) parts.push("敏感");
  if (!sensitive && field.default !== null && field.default !== undefined) parts.push(`默认 ${configDisplayValue(field.default)}`);
  if (field.description) parts.push(configFieldDescription(field.description));
  return parts.join(" · ");
}

function configFieldDescription(description: string): string {
  const text = description.trim();
  const map: Record<string, string> = {
    "Preferred LLM provider id": "首选 LLM 服务商",
    "Default generation model": "默认生成模型",
    "OpenAI-compatible base URL": "OpenAI 兼容接口地址",
    "API key for the default LLM provider": "服务商 API Key",
    "Agent chat backend id": "策略问股后端标识",
    "Enable the in-process scheduler": "启用定时调度",
    "Scheduled analysis interval in minutes": "调度任务间隔（分钟，正整数）",
    "Enable screening endpoints": "启用选股功能",
    "Allow online FX rate refresh for portfolio snapshots": "允许持仓快照在线刷新汇率",
    "Days of intelligence items kept before retention cleanup": "情报条目保留天数",
    "Require an admin session for protected APIs": "受保护接口需要管理员会话",
    "HTTP listen address": "HTTP 监听地址",
    "Tracing filter": "日志追踪过滤规则",
    "Log level": "日志级别",
    "Data directory": "数据目录",
    "Timezone": "时区",
  };
  return map[text] ?? text;
}

function errorStatus(error: unknown): number | null {
  if (typeof error === "object" && error !== null && "status" in error) {
    const status = (error as { status?: unknown }).status;
    return typeof status === "number" ? status : null;
  }
  return null;
}

// Settings-local extensions mirror system-api's schema/effective contract. The
// general API types stay unchanged until the rest of the client adopts it.
type SettingsField = ConfigSchemaField & { enum?: string[]; items?: { enum?: string[] }; allowed_keys?: string[] };
type EffectiveField = { key: string; status: "applied" | "restart_required" | "failed"; supported: boolean; reason: string };
type SettingsEffective = { fields: EffectiveField[]; reloaded: boolean; partially_applied: boolean; restart_required: boolean };
type SettingsConfig = SystemConfigResponse & { effective?: SettingsEffective; capabilities?: { raw_backup: boolean; raw_backup_reason?: string } };
type DraftProbe = { success: boolean; supported?: boolean; error_code?: string; retryable?: boolean; models?: string[] };

function effectiveLabel(field: EffectiveField): string {
  if (!field.supported) return "不支持";
  if (field.status === "applied") return "已生效";
  if (field.status === "restart_required") return "待重启";
  return "应用失败";
}
function effectiveTone(field: EffectiveField): BadgeVariant {
  if (!field.supported) return "secondary";
  return field.status === "applied" ? "success" : field.status === "restart_required" ? "warning" : "destructive";
}
function effectiveSummary(value?: SettingsEffective | null): string {
  if (!value || !value.fields.length) return "运行时生效状态未确认。";
  if (value.partially_applied) return "部分生效";
  if (value.reloaded) return "全部生效";
  if (value.restart_required) return "存在待重启配置";
  return "未确认生效，请查看逐项结果";
}
function settingsFailure(error: unknown): string {
  if (error && typeof error === "object" && "code" in error && error.code === "saved_secret_destination_changed") {
    return "目标已改变：请清空或替换旧密钥、密钥数组及认证请求头后重试。";
  }
  return configFailureMessage(error);
}

function SystemConfigPanel() {
  const refreshTick = signal(0);
  const config = resource(refreshTick, async (_tick, { signal: abort }) => fetchSystemConfig(abort) as Promise<SettingsConfig>);
  const schema = resource(async ({ signal: abort }) => fetchSystemConfigSchema(abort));
  const draft = signal<Record<string, string>>({});
  const addedKey = signal("");
  const addedValue = signal("");
  const issues = signal<ConfigIssue[]>([]);
  const message = signal("");
  const busy = signal("");
  const actionError = signal<unknown>(null);
  const retryAction = signal<"validate" | "export" | null>(null);
  const exportResult = signal<SystemConfigExport | null>(null);
  const importText = signal("");
  const showFieldHelp = signal(false);
  const importPreview = signal<{ content: string; version?: string; keys: string[]; ignored: number } | null>(null);
  const importConfirmOpen = signal(false);
  // A write result is evidence for that operation, not the subsequent GET's old
  // snapshot. Explicit refresh discards it and asks for current saved evidence.
  const operationEffective = signal<{ value?: SettingsEffective } | null>(null);
  const effective = () => operationEffective() ? operationEffective()!.value : config()?.effective;
  const probeMessage = signal("");
  const discoveredModels = signal<string[]>([]);
  const fields = (): SettingsField[] => (schema()?.fields ?? config()?.schema?.fields ?? []) as SettingsField[];
  const items = (): ConfigItem[] => config()?.items ?? [];
  const itemByKey = (key: string) => items().find((item) => item.key === key);
  const fieldByKey = (key: string) => fields().find((field) => field.key === key);
  const rows = (): ConfigItem[] => [
    ...items(),
    ...fields().filter((field) => !itemByKey(field.key)).map((field) => ({ key: field.key, value: field.default ?? "" })),
  ];
  const schemaReady = () => !!schema() || !!config()?.schema;
  const blocked = () => !!busy() || config.loading() || schema.loading() || !schemaReady();
  const isSecret = (item: ConfigItem) => isSensitiveConfig(item, fieldByKey(item.key));
  const fieldIssues = (key: string) => issues().filter((issue) => issue.key === key);
  const edit = (key: string, value: string) => {
    const next = { ...draft() };
    const original = itemByKey(key);
    const edited = configDraftValue(original ?? { key, value: null }, fieldByKey(key), value);
    if (edited === undefined) delete next[key];
    else next[key] = edited;
    draft.set(next);
    probeMessage.set("");
    discoveredModels.set([]);
    issues.set(issues().filter((issue) => issue.key !== key));
  };
  const clearSecret = (key: string) => {
    const type = fieldByKey(key)?.type;
    draft.set({ ...draft(), [key]: type === "array" ? "[]" : type === "object" ? "{}" : "" });
    issues.set(issues().filter((issue) => issue.key !== key));
    probeMessage.set("");
    discoveredModels.set([]);
  };

  const valueText = (item: ConfigItem): string => {
    const edits = draft();
    return item.key in edits ? edits[item.key] : configInputValue(item, fieldByKey(item.key));
  };

  const coerceValue = (key: string, raw: string): unknown => {
    const field = fields().find((item) => item.key === key);
    const type = field?.type ?? "string";
    if (type === "boolean") {
      const lower = raw.trim().toLowerCase();
      return lower === "true" || lower === "1" || lower === "yes";
    }
    if (type === "number") {
      const parsed = Number(raw);
      return Number.isFinite(parsed) ? parsed : raw;
    }
    if (type === "array" || type === "object") {
      try { return JSON.parse(raw); } catch { return raw; }
    }
    return raw;
  };
  const structured = (key: string): unknown => coerceValue(key, valueText(itemByKey(key) ?? { key, value: fieldByKey(key)?.default }));
  const fallbackIds = (): string[] => {
    const value = structured("llm_fallback_providers");
    return Array.isArray(value) ? value.filter((id): id is string => typeof id === "string") : [];
  };
  const fallbackOptions = () => (fieldByKey("llm_fallback_providers")?.items?.enum ?? []).filter(id => !fallbackIds().includes(id)).map(id => ({ value: id, title: id }));
  const moveFallback = (id: string) => {
    const ids = [...fallbackIds()];
    const index = ids.indexOf(id);
    if (index > 0) { [ids[index - 1], ids[index]] = [ids[index], ids[index - 1]]; edit("llm_fallback_providers", JSON.stringify(ids)); }
  };
  const pluginValues = (): Record<string, boolean> => {
    const value = structured("plugin_enabled");
    return value && typeof value === "object" && !Array.isArray(value) ? value as Record<string, boolean> : {};
  };

  const pendingItems = (): ConfigItem[] => {
    const edits = draft();
    const result: ConfigItem[] = Object.entries(edits)
      .filter(([key, raw]) => !(isSensitiveConfig(itemByKey(key) ?? { key, value: null }, fieldByKey(key)) && raw === "***"))
      .map(([key, raw]) => ({ key, value: coerceValue(key, raw) }));
    const key = addedKey().trim();
    if (key) result.push({ key, value: coerceValue(key, addedValue()) });
    return result;
  };

  const localValid = () => {
    const errors: ConfigIssue[] = [];
    for (const item of rows()) {
      const field = fieldByKey(item.key);
      const raw = valueText(item);
      const original = itemByKey(item.key);
      const existingSecret = original && isSecret(original) && (original.raw_value_exists ?? (original.value !== null && original.value !== undefined && original.value !== ""));
      if (item.key in draft() && (field?.type === "array" || field?.type === "object")) {
        const value = coerceValue(item.key, raw);
        const valid = field.type === "array"
          ? Array.isArray(value) && value.every(entry => typeof entry === "string" && (!field.items?.enum || field.items.enum.includes(entry)))
          : !!value && typeof value === "object" && !Array.isArray(value) && Object.entries(value).every(([key, entry]) => item.key === "plugin_enabled" ? typeof entry === "boolean" && (field.allowed_keys ?? []).includes(key) : typeof entry === "string");
        if (!valid) errors.push({ key: item.key, message: field.type === "array" ? "请输入字符串数组 JSON" : item.key === "plugin_enabled" ? "请选择已注册的 LLM 路由开关" : "请输入字符串值对象 JSON" });
      }
      if (item.key in draft() && field?.enum && !field.enum.includes(raw)) errors.push({ key: item.key, message: "请选择服务端提供的选项" });
      if (field?.required && !raw.trim() && !existingSecret) errors.push({ key: item.key, message: "此项为必填项" });
      if (field?.type === "number" && (item.key in draft() || raw.trim()) && (!raw.trim() || !Number.isFinite(Number(raw)))) errors.push({ key: item.key, message: "请输入有效数字" });
      if (item.key === "scheduler_interval_minutes" && raw.trim() && (!Number.isInteger(Number(raw)) || Number(raw) < 1)) errors.push({ key: item.key, message: "调度间隔必须为至少 1 分钟的整数" });
    }
    const key = addedKey().trim();
    if (key && rows().some((item) => item.key === key)) errors.push({ key, message: "该配置项已存在，请直接编辑上方字段" });
    issues.set(errors);
    if (errors.length) message.set("请修正字段旁的配置问题");
    return errors.length === 0;
  };

  const checkDraft = async (kind: "discover" | "smoke") => {
    if (blocked() || !localValid()) return;
    let body: Record<string, unknown>;
    if (kind === "smoke") {
      body = { items: pendingItems(), mode: "chat", model: valueText(itemByKey("llm_model") ?? { key: "llm_model", value: "" }) || undefined };
    } else {
      // Discovery accepts only explicit edits, never saved redacted credentials or an inferred protocol.
      const protocolValue = structured("llm_protocol");
      const protocol = typeof protocolValue === "string" ? protocolValue.trim() : "";
      if (!protocol) {
        probeMessage.set("请先显式选择协议后再发现模型；不会猜测默认协议。");
        return;
      }
      const key = draft().llm_api_key?.trim();
      const keys = draft().llm_api_keys ? (coerceValue("llm_api_keys", draft().llm_api_keys) as string[]).map(key => key.trim()).filter(Boolean) : [];
      const headers = draft().llm_extra_headers ? coerceValue("llm_extra_headers", draft().llm_extra_headers) as Record<string, string> : {};
      if (key === "***" || keys.includes("***") || Object.values(headers).includes("***") || (!key && !keys.length && protocol !== "ollama")) {
        probeMessage.set("模型发现需要显式草稿凭据；不会读取已保存的密钥。");
        return;
      }
      body = { protocol, base_url: structured("llm_base_url"), api_key: key || undefined, api_keys: keys, extra_headers: headers };
    }
    busy.set(kind);
    probeMessage.set("");
    discoveredModels.set([]);
    try {
      const result = await request<DraftProbe>(kind === "smoke" ? "/api/v1/system/config/generation-backends/smoke-test" : "/api/v1/system/config/llm/discover-models", { method: "POST", body });
      if (result.success) {
        if (kind === "discover") {
          discoveredModels.set(result.models ?? []);
          probeMessage.set(`已发现 ${result.models?.length ?? 0} 个模型；选择后仅修改草稿。`);
        } else probeMessage.set("草稿测试通过，仅验证 chat；未保存或应用。vision / tools 未测试。");
      } else if (result.supported === false || result.error_code === "unsupported") {
        probeMessage.set(kind === "smoke" ? "草稿测试不支持（unsupported），未保存或应用。" : "模型发现不支持（unsupported），请手动填写模型。");
      } else {
        // Never display provider messages or arbitrary diagnostics.
        const knownCodes = ["not_configured", "build_failed", "unauthorized", "rate_limited", "invalid_request", "upstream_error", "transport_error", "invalid_response", "budget_exceeded", "internal_error"];
        const code = knownCodes.includes(result.error_code ?? "") ? result.error_code : "request_failed";
        probeMessage.set(`${kind === "smoke" ? "草稿测试" : "模型发现"}失败（${code}）${result.retryable ? "，可手动重试" : ""}；未保存或应用。`);
      }
    } catch (error) {
      probeMessage.set(settingsFailure(error));
    } finally { busy.set(""); }
  };

  const validate = async () => {
    if (blocked() || !localValid()) return;
    const pending = pendingItems();
    if (pending.length === 0) {
      message.set("没有待校验的修改");
      return;
    }
    busy.set("validate");
    actionError.set(null);
    retryAction.set(null);
    message.set("");
    issues.set([]);
    try {
      const result = await validateSystemConfig(pending);
      issues.set(result.issues ?? []);
      message.set(result.valid ? "配置校验通过" : `发现 ${result.issues.length} 个配置问题`);
      toast(result.valid ? "配置校验通过" : "配置校验未通过", { kind: result.valid ? "success" : "error" });
    } catch (err) {
      actionError.set(err);
      retryAction.set("validate");
      message.set(configFailureMessage(err));
      toast("配置校验失败", { kind: "error" });
    } finally {
      busy.set("");
    }
  };

  const save = async () => {
    if (blocked() || !localValid()) return;
    const pending = pendingItems();
    if (pending.length === 0) {
      message.set("没有待保存的修改");
      return;
    }
    busy.set("save");
    actionError.set(null);
    retryAction.set(null);
    message.set("");
    issues.set([]);
    try {
      const result = await updateSystemConfig({
        config_version: config()?.config_version,
        items: pending,
      }) as SystemConfigUpdateResult & { effective?: SettingsEffective };
      operationEffective.set({ value: result.effective });
      draft.set({});
      addedKey.set("");
      addedValue.set("");
      message.set(`已保存 ${result.updated_count} 项配置。${effectiveSummary(result.effective)}`);
      toast("配置已保存", { kind: "success", description: `更新 ${result.updated_count} 项` });
      config.refetch();
    } catch (err) {
      actionError.set(err);
      const detail = settingsFailure(err);
      message.set(detail);
      toast("保存配置失败", { kind: "error", description: detail });
    } finally {
      busy.set("");
    }
  };

  const doExport = async () => {
    if (busy()) return;
    busy.set("export");
    actionError.set(null);
    retryAction.set(null);
    exportResult.set(null);
    try {
      const result = await exportSystemConfig();
      exportResult.set({ ...result, content: redactConfigExport(result.content, rows().map((item) => item.key)) });
      toast("已生成脱敏预览", { kind: "success" });
    } catch (err) {
      actionError.set(err);
      retryAction.set("export");
      toast("导出预览失败", { kind: "error" });
    } finally {
      busy.set("");
    }
  };

  const previewImport = () => {
    if (blocked()) return;
    actionError.set(null);
    retryAction.set(null);
    const keys = new Set<string>();
    let ignored = 0;
    for (const rawLine of importText().split(/\r\n|\n|\r/)) {
      const line = rawLine.trim().replace(/^export /, "");
      if (!line || line.startsWith("#")) continue;
      const equals = line.indexOf("=");
      const key = equals < 0 ? "" : line.slice(0, equals).trim().toLowerCase();
      if (!key) { ignored++; continue; }
      let value = line.slice(equals + 1).trim();
      if ((value.startsWith('"') && value.endsWith('"')) || (value.startsWith("'") && value.endsWith("'"))) value = value.slice(1, -1);
      if (isSensitiveConfig({ key, value }, fieldByKey(key)) && value === "***") {
        message.set("敏感配置包含掩码，不能作为真实凭据导入");
        return;
      }
      keys.add(key);
    }
    if (!keys.size) { message.set("未找到可导入的 .env 配置项（KEY=value）"); return; }
    importPreview.set({ content: importText(), version: config()?.config_version, keys: [...keys], ignored });
    importConfirmOpen.set(true);
  };

  const doImport = async () => {
    if (blocked() || !importPreview()) return;
    const preview = importPreview()!;
    const content = preview.content;
    if (!content.trim()) {
      message.set("请先粘贴要导入的配置内容");
      return;
    }
    busy.set("import");
    actionError.set(null);
    retryAction.set(null);
    importConfirmOpen.set(false);
    message.set("");
    try {
      const result = await importSystemConfig({
        content,
        config_version: preview.version,
      }) as SystemConfigImportResult & { effective?: SettingsEffective };
      operationEffective.set({ value: result.effective });
      importText.set("");
      draft.set({});
      message.set(`已导入 ${result.imported_count} 项配置`);
      toast("配置已导入", { kind: "success", description: `${result.imported_count} 项` });
      config.refetch();
    } catch (err) {
      actionError.set(err);
      const detail = settingsFailure(err);
      message.set(detail);
      toast("导入配置失败", { kind: "error", description: detail });
    } finally {
      busy.set("");
    }
  };

  return (
    <View class="gap-4">
      <SectionHeading
        title="系统配置"
        description="查看并编辑系统配置，支持校验、保存、导出与导入。"
        
      />

      <If when={config.error()}>
        <If when={isServiceUnavailable(config.error())}>
          <DisabledAlert title="系统配置不可用" onRetry={() => config.refetch()} />
        </If>
        <If when={!isServiceUnavailable(config.error())}>
          <ErrorAlert title="无法加载系统配置" error={config.error()} onRetry={() => config.refetch()} />
        </If>
      </If>
      <If when={config.loading() && !config()}>
        <LoadingCard rows={4} label="正在加载系统配置" />
      </If>
      <If when={schema.error()}>
        <If when={isServiceUnavailable(schema.error())}>
          <DisabledAlert title="配置字段定义不可用" detail="无法确认字段类型与敏感标记，恢复字段定义后才能写入配置。" onRetry={() => schema.refetch()} />
        </If>
        <If when={!isServiceUnavailable(schema.error())}>
          <ErrorAlert title="无法加载配置字段定义" error={schema.error()} onRetry={() => schema.refetch()} />
        </If>
      </If>
      <If when={schema.loading() && !schemaReady()}><LoadingCard rows={2} label="正在加载配置字段定义" /></If>
      <If when={actionError()}>
        <Alert variant={isServiceUnavailable(actionError()) ? "warning" : "destructive"} icon="triangle-alert" role="alert">
          <AlertTitle>{isServiceUnavailable(actionError()) ? "配置操作暂不可用（503）" : "配置操作未完成"}</AlertTitle>
          <AlertDescription>{settingsFailure(actionError())} 草稿保留在当前页；离开页面前请留意未保存的修改。</AlertDescription>
          <AlertAction>
            <Button variant="outline" size="sm" disabled={!!busy()} onPress={() => {
              if (errorStatus(actionError()) === 401) navigate("login");
              else if (retryAction() === "validate") void validate();
              else if (retryAction() === "export") void doExport();
              else { operationEffective.set(null); config.refetch(); schema.refetch(); }
            }} accessibilityLabel={errorStatus(actionError()) === 401 ? "重新登录以恢复配置操作" : retryAction() ? "重试配置只读操作" : "刷新并核对配置"}>
              {errorStatus(actionError()) === 401 ? "重新登录" : retryAction() ? "重试" : "刷新并核对"}
            </Button>
          </AlertAction>
        </Alert>
      </If>

      <If when={config() && !config.error() && schemaReady()}>
        <View class="gap-2 rounded-(--radius-md) border border-border bg-card p-3">
          <Text class="text-sm font-medium text-foreground">{effectiveSummary(effective())}</Text>
          <Text class="text-xs text-muted-foreground">逐项状态只对应已保存值，不代表当前草稿。不支持的配置不能通过重启生效。</Text>
          <Each of={(effective()?.fields ?? []).filter(field => !rows().some(item => item.key === field.key))} key={field => field.key}>
            {(field) => <View class="gap-1"><Badge variant={effectiveTone(field())} accessibilityLabel={`${field().key} · ${effectiveLabel(field())}`}>{field().key} · {effectiveLabel(field())}</Badge><Text class="text-xs text-muted-foreground">{field().reason}</Text></View>}
          </Each>
        </View>
        <If when={fieldByKey("llm_provider")}>
          <View class="gap-2 rounded-(--radius-md) border border-border bg-card p-3">
            <Text class="text-sm font-medium text-foreground">临时 LLM 草稿检查</Text>
            <Text class="text-xs text-muted-foreground">测试会向草稿目标发送请求，可能产生费用；不会保存配置或替换运行时。仅检查所选服务商，不验证环境备用服务商；Agent / Rig 仍由环境管理。</Text>
            <View class="flex-row flex-wrap gap-2">
              <Button variant="outline" size="sm" disabled={blocked()} loading={busy() === "smoke"} onPress={() => checkDraft("smoke")} accessibilityLabel="测试临时草稿">测试临时草稿</Button>
              <Button variant="outline" size="sm" disabled={blocked()} loading={busy() === "discover"} onPress={() => checkDraft("discover")} accessibilityLabel="发现草稿模型">发现模型</Button>
            </View>
            <If when={probeMessage()}><Text class="text-xs text-muted-foreground" role="status">{probeMessage()}</Text></If>
            <If when={discoveredModels().length > 0}>
              <Select items={discoveredModels().map(id => ({ value: id, title: id }))} value={null} placeholder="选择发现的模型" disabled={!!busy()} accessibilityLabel="发现的模型" onChange={({ value }) => { if (value && !busy()) edit("llm_model", value); }} />
            </If>
          </View>
        </If>
        <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-4">
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <Text class="text-sm font-medium text-foreground">配置项</Text>
            <Text class="max-w-[260px] truncate font-mono text-xs text-muted-foreground" accessibilityLabel={`配置版本 ${config()!.config_version}`}>版本 {config()!.config_version}</Text>
          </View>
          <If when={items().length === 0}>
            <Text class="text-xs text-muted-foreground">当前没有已保存的系统配置，可在下方新增。</Text>
          </If>
          <Each of={rows()} key={(item) => item.key}>
            {(item) => (
              <View class="gap-1 border-t border-border pt-3">
                <View class="flex-row flex-wrap items-center gap-2">
                  <Text class="font-mono text-xs font-medium text-foreground">{item().key}</Text>
                  <Each of={(effective()?.fields ?? []).filter(field => field.key === item().key)} key={field => field.key}>
                    {(field) => <Badge variant={effectiveTone(field())} accessibilityLabel={`${field().key} · ${effectiveLabel(field())}`}>{effectiveLabel(field())}</Badge>}
                  </Each>
                  <If when={isSecret(item())}>
                    <Badge variant="warning">敏感值已隐藏</Badge>
                  </If>
                  <If when={draft()[item().key] !== undefined}>
                    <Badge variant="info">已修改</Badge>
                  </If>
                </View>
                <If when={fieldByKey(item().key)?.type === "boolean" && !isSecret(item())}>
                  <Switch checked={valueText(item()) === "true"} onChange={({ checked }) => edit(item().key, String(checked))} disabled={!!busy()} accessibilityLabel={`配置值 ${item().key}`} />
                </If>
                <If when={fieldByKey(item().key)?.type === "number" && !isSecret(item())}>
                  <NumberInput value={valueText(item()).trim() ? Number(valueText(item())) : null} onChange={({ value }) => edit(item().key, value === null ? "" : String(value))} invalid={fieldIssues(item().key).length > 0} disabled={!!busy()} accessibilityLabel={`配置值 ${item().key}`} />
                </If>
                <If when={fieldByKey(item().key)?.enum && !isSecret(item())}>
                  <Select items={(fieldByKey(item().key)?.enum ?? []).map(value => ({ value, title: value }))} value={valueText(item()) || null} onChange={({ value }) => { if (value !== null) edit(item().key, value); }} disabled={!!busy() || !fieldByKey(item().key)?.enum?.length} invalid={fieldIssues(item().key).length > 0} accessibilityLabel={`配置值 ${item().key}`} placeholder="没有已注册的选项" />
                </If>
                <If when={item().key === "plugin_enabled" && fieldByKey(item().key)?.allowed_keys}>
                  <Each of={fieldByKey(item().key)?.allowed_keys ?? []} key={id => id}>
                    {(id) => <View class="flex-row items-center justify-between gap-2"><Text class="text-xs text-foreground">{id()}</Text><Switch checked={pluginValues()[id()] !== false} disabled={!!busy()} accessibilityLabel={`路由开关 ${id()}`} onChange={({ checked }) => edit("plugin_enabled", JSON.stringify({ ...pluginValues(), [id()]: checked }))} /></View>}
                  </Each>
                  <Text class="text-xs text-muted-foreground">仅控制已注册 LLM 服务商的路由；不是 worker 生命周期开关。所选服务商关闭时，插件开关不能覆盖它。</Text>
                </If>
                <If when={item().key === "llm_fallback_providers" && fieldByKey(item().key)?.items?.enum}>
                  <Each of={fallbackIds()} key={id => id}>
                    {(id, index) => <View class="flex-row flex-wrap items-center gap-2"><Text class="min-w-0 flex-1 text-xs text-foreground">{index() + 1}. {id()}</Text><Button size="xs" variant="ghost" disabled={!!busy() || index() === 0} accessibilityLabel={`提前备用 ${id()}`} onPress={() => moveFallback(id())}>提前</Button><Button size="xs" variant="ghost" disabled={!!busy()} accessibilityLabel={`移除备用 ${id()}`} onPress={() => edit("llm_fallback_providers", JSON.stringify(fallbackIds().filter(value => value !== id())))}>移除</Button></View>}
                  </Each>
                  <Select items={fallbackOptions()} value={null} accessibilityLabel="添加备用服务商" placeholder="添加备用服务商" disabled={!!busy() || !fallbackOptions().length} onChange={({ value }) => { if (value) edit("llm_fallback_providers", JSON.stringify([...fallbackIds(), value])); }} />
                  <Text class="text-xs text-muted-foreground">按顺序尝试其他已配置的注册服务商；这里只调整顺序，不为备用服务商设置凭据。</Text>
                </If>
                <If when={isSecret(item()) || (!["boolean", "number"].includes(fieldByKey(item().key)?.type ?? "string") && !fieldByKey(item().key)?.enum && !(item().key === "plugin_enabled" && fieldByKey(item().key)?.allowed_keys) && !(item().key === "llm_fallback_providers" && fieldByKey(item().key)?.items?.enum))}>
                  <Input value={valueText(item())} onChange={({ value }) => edit(item().key, value)} masked={isSecret(item())} autoCorrect={false} invalid={fieldIssues(item().key).length > 0} disabled={!!busy()} accessibilityLabel={`配置值 ${item().key}`} placeholder={isSecret(item()) ? "留空保留；使用清空按钮删除已保存值" : ["array", "object"].includes(fieldByKey(item().key)?.type ?? "") ? "输入 JSON" : "输入配置值"} />
                </If>
                <If when={isSecret(item())}>
                  <View class="flex-row flex-wrap items-center gap-2">
                    <Button variant="ghost" size="xs" disabled={!!busy()} accessibilityLabel={`清空敏感值 ${item().key}`} onPress={() => clearSecret(item().key)}>清空已保存值</Button>
                    <If when={draft()[item().key] === "" || draft()[item().key] === "[]" || draft()[item().key] === "{}"}><Text class="text-xs text-warning">保存后清空</Text></If>
                    <If when={item().key in draft()}><Button variant="ghost" size="xs" disabled={!!busy()} accessibilityLabel={`保留敏感值 ${item().key}`} onPress={() => edit(item().key, "")}>撤销敏感值修改</Button></If>
                  </View>
                  <If when={fieldByKey(item().key)?.type === "array"}><Text class="text-xs text-muted-foreground">JSON 字符串数组，按顺序轮换密钥；*** 按索引保留旧值，[] 清空。模型发现不接受掩码。</Text></If>
                  <If when={fieldByKey(item().key)?.type === "object"}><Text class="text-xs text-muted-foreground">JSON 对象，请求头值须为字符串；空对象清空，掩码保留原值。更换目标前清空或替换认证信息。</Text></If>
                </If>
                <Each of={(effective()?.fields ?? []).filter(field => field.key === item().key)} key={field => field.key}>
                  {(field) => <Text class="text-xs text-muted-foreground">{field().reason}</Text>}
                </Each>
                <Each of={fieldIssues(item().key)} key={(issue) => issue.key}>
                  {(issue) => <Text class="text-xs text-destructive" role="alert">{issue().message}</Text>}
                </Each>
                <If when={fieldByKey(item().key)?.type === "enum"}>
                  <Text class="text-xs text-muted-foreground">当前 schema 未提供枚举选项，使用文本兼容编辑。</Text>
                </If>
                <If when={schemaDescription(fields(), item().key).length > 0}>
                  <Text class="text-xs text-muted-foreground">
                    {configFieldDescription(schemaDescription(fields(), item().key))}
                  </Text>
                </If>
              </View>
            )}
          </Each>
        </View>

        <View class="gap-2 rounded-(--radius-md) border border-border bg-card p-4">
          <Text class="text-sm font-medium text-foreground">新增配置项</Text>
          <View class="flex-row flex-wrap gap-2">
            <Input
              value={addedKey()}
              onChange={({ value }) => addedKey.set(value)}
              placeholder="配置项名称，如 llm_provider"
              accessibilityLabel="新增配置键"
              disabled={blocked()}
              class="min-w-[180px] flex-1"
            />
            <Input
              value={addedValue()}
              onChange={({ value }) => addedValue.set(value)}
              placeholder="输入配置值（高级）"
              accessibilityLabel="新增配置值"
              masked={true}
              disabled={blocked()}
              autoCorrect={false}
              class="min-w-[180px] flex-1"
            />
          </View>
          <View class="flex-row flex-wrap items-center gap-2">
            <Button variant="outline" size="sm" loading={busy() === "validate"} disabled={blocked()} onPress={validate} accessibilityLabel="校验系统配置">
              <Text class="text-sm text-current">校验配置</Text>
            </Button>
            <Button size="sm" loading={busy() === "save"} disabled={blocked()} onPress={save} accessibilityLabel="保存系统配置">
              <Text class="text-sm text-current">保存配置</Text>
            </Button>
            <View class="flex-1" />
            <Button variant="ghost" size="sm" disabled={!!busy()} loading={config.loading() || schema.loading()} onPress={() => { operationEffective.set(null); config.refetch(); schema.refetch(); }} accessibilityLabel="刷新系统配置">
              <Text class="text-sm text-current">刷新</Text>
            </Button>
          </View>
          <If when={message()}>
            <Text class="text-xs text-muted-foreground">{message()}</Text>
          </If>
          <Each of={issues()} key={(issue) => issue.key}>
            {(issue) => (
              <Text class="text-xs text-destructive">{issue().key}：{issue().message}</Text>
            )}
          </Each>
        </View>

        <View class="gap-2 rounded-(--radius-md) border border-border bg-card p-4">
          <Text class="text-sm font-medium text-foreground">导入与导出配置</Text>
          <Text class="text-xs text-muted-foreground">导入会覆盖同名项，没有自动备份。普通导出由服务端递归脱敏，本页进一步隐藏所有值，不能用作凭据备份。</Text>
          <Text class="text-xs text-warning">原始备份不可用：缺少独立桌面授权。</Text>
          <Text class="text-xs text-muted-foreground">登录状态、关闭登录保护或桌面请求头都不能授权原始导入 / 导出。</Text>
          <Textarea
            autoCorrect={false}
            autoCapitalize="none"
            disabled={!!busy()}
            value={importText()}
            onChange={({ value }) => importText.set(value)}
            placeholder="粘贴 .env 格式内容，例如 LLM_PROVIDER=openai"
            accessibilityLabel="导入配置内容"
          />
          <View class="flex-row flex-wrap items-center gap-2">
            <Button variant="outline" size="sm" loading={busy() === "import"} disabled={blocked()} onPress={previewImport} accessibilityLabel="导入系统配置">
              <Text class="text-sm text-current">导入</Text>
            </Button>
            <Button variant="outline" size="sm" loading={busy() === "export"} disabled={!!busy()} onPress={doExport} accessibilityLabel="导出系统配置">
              <Text class="text-sm text-current">脱敏预览</Text>
            </Button>
          </View>
          <AlertDialog open={importConfirmOpen()} onOpenChange={({ open }) => importConfirmOpen.set(open)}>
            <AlertDialogContent size="sm">
              <AlertDialogHeader>
                <AlertDialogTitle>确认配置导入？</AlertDialogTitle>
                <AlertDialogDescription>仅预览键名，不显示配置值。最终确认后覆盖同名配置；未列出的配置保留。保存不代表生效，请核对导入后的逐项状态；不支持的配置不能通过重启生效。</AlertDialogDescription>
              </AlertDialogHeader>
              <Text class="text-sm text-foreground">覆盖 {importPreview()?.keys.filter((key) => !!itemByKey(key)).length ?? 0} 项 · 新增 {importPreview()?.keys.filter((key) => !itemByKey(key)).length ?? 0} 项</Text>
              <Scroll style={{ maxHeight: 200 }}>
                <View class="gap-1">
                  <Each of={importPreview()?.keys ?? []} key={(key) => key}>
                    {(key) => <Text class="text-xs text-foreground">{key()} · {itemByKey(key()) ? "覆盖" : "新增"}</Text>}
                  </Each>
                </View>
              </Scroll>
              <Text class="text-xs text-warning">高影响：可能改变登录保护、调度、连接或凭据；本操作没有自动备份，请先在服务端安全备份。重复键以最后一项为准。</Text>
              <If when={(importPreview()?.ignored ?? 0) > 0}><Text class="text-xs text-muted-foreground">忽略 {importPreview()?.ignored} 行非 KEY=value 内容（与服务端一致）。</Text></If>
              <AlertDialogFooter>
                <AlertDialogCancel accessibilityLabel="取消配置导入">取消</AlertDialogCancel>
                <AlertDialogAction accessibilityLabel="最终确认配置导入" disabled={!!busy()} onPress={doImport}>确认导入配置</AlertDialogAction>
              </AlertDialogFooter>
            </AlertDialogContent>
          </AlertDialog>
          <If when={exportResult()}>
            <View class="gap-1 border-t border-border pt-3">
              <Text class="text-xs font-medium text-muted-foreground">
                导出预览（所有值已隐藏，不能用作备份）
              </Text>
              <Each of={exportResult()!.content.split("\n")} key={(line, index) => `${index}-${line}`}>
                {(line) => <Text class="select-text font-mono text-xs text-foreground">{line() || " "}</Text>}
              </Each>
            </View>
          </If>
        </View>

        <View class="gap-2 rounded-(--radius-md) border border-border bg-card p-4">
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <Text class="text-sm font-medium text-foreground">配置字段说明</Text>
            <Button
              variant="ghost"
              size="xs"
              onPress={() => showFieldHelp.set(!showFieldHelp())}
              accessibilityLabel={showFieldHelp() ? "收起字段说明" : "展开字段说明"}
            >
              <Text class="text-xs text-current">{showFieldHelp() ? "收起" : "展开"}</Text>
            </Button>
          </View>
          <If when={showFieldHelp()}>
            <If when={fields().length === 0}>
              <Text class="text-xs text-muted-foreground">暂无字段说明。</Text>
            </If>
            <Each of={fields()} key={(field) => field.key}>
              {(field) => (
                <View class="flex-row flex-wrap items-baseline gap-2 border-t border-border pt-2">
                  <Text class="font-mono text-xs font-medium text-foreground">{field().key}</Text>
                  <Badge variant="secondary">{field().type}</Badge>
                  <Text class="min-w-[200px] flex-1 text-xs text-muted-foreground">
                    {configFieldDescription(field().description ?? "")}
                  </Text>
                </View>
              )}
            </Each>
          </If>
        </View>
      </If>
    </View>
  );
}

function doctorMessage(message: string | null | undefined): string {
  const text = (message ?? "").trim();
  if (!text) return "—";
  if (text === "SQLite integrity check passed") return "数据库完整性检查通过";
  if (text === "SQLite integrity check failed") return "数据库完整性检查失败";
  const providers = text.match(/^(\d+) provider\(s\) ready$/i);
  if (providers) return `${providers[1]} 个 LLM 服务可用`;
  if (text === "no enabled and configured LLM provider") return "尚未配置可用的 LLM 服务商";
  if (text === "llm registry is not attached") return "LLM 服务未就绪";
  if (text === "no notification channel configured" || text === "no notification channel is configured") {
    return "未配置通知渠道";
  }
  const channels = text.match(/^(\d+) notification channel\(s\) available$/i);
  if (channels) return `${channels[1]} 个通知渠道可用`;
  const symbols = text.match(/^(\d+) watchlist symbol\(s\)$/i);
  if (symbols) return Number(symbols[1]) === 0 ? "暂无自选股票" : `${symbols[1]} 只自选股票`;
  return text;
}

function doctorRow(check: { id: string; status: string; message?: string | null }) {
  const raw = (check.message ?? "").trim();
  if (check.status === "warn" && /^0 watchlist symbol\(s\)$/i.test(raw)) {
    return { tone: "secondary" as BadgeVariant, label: "无数据", message: "暂无自选股票" };
  }
  return {
    tone: doctorStatusTone(check.status),
    label: doctorStatusLabel(check.status),
    message: doctorMessage(check.message),
  };
}

const DOCTOR_CHECK_LABEL: Record<string, string> = {
  storage: "存储",
  llm: "模型",
  notifications: "通知渠道",
  watchlist: "自选股票",
};

function doctorCheckLabel(id: string): string {
  return DOCTOR_CHECK_LABEL[id] ?? id;
}

function doctorStatusLabel(status: string): string {
  if (status === "ok") return "正常";
  if (status === "warn") return "警告";
  if (status === "error") return "异常";
  return status || "未知";
}

function doctorStatusTone(status: string): BadgeVariant {
  if (status === "ok") return "success";
  if (status === "warn") return "warning";
  if (status === "error") return "destructive";
  return "secondary";
}

function SystemOpsPanel() {
  const refreshTick = signal(0);
  const doctor = resource(refreshTick, async (_tick, { signal: abort }) => fetchSystemDoctor(abort));
  const scheduler = resource(refreshTick, async (_tick, { signal: abort }) => fetchSchedulerStatus(abort));
  const notifyChannels = resource(refreshTick, async (_tick, { signal: abort }) => {
    try {
      return await fetchNotifyChannels(abort);
    } catch {
      return null;
    }
  });
  const doctorView = (check: { id: string; status: string; message?: string | null }) => {
    if (check.id === "notifications") {
      const rows = notifyChannels()?.channels ?? [];
      if (rows.length > 0) {
        const configured = rows.filter((item) => item.configured).length;
        return {
          tone: (configured > 0 ? "success" : "warning") as BadgeVariant,
          label: configured > 0 ? "正常" : "警告",
          message: `已配置 ${configured}/${rows.length} 个通知渠道`,
        };
      }
    }
    return doctorRow(check);
  };
  const running = signal(false);
  const runResult = signal<SchedulerRunResult | null>(null);
  const runError = signal("");
  const storageOpen = signal(false);

  const refresh = () => refreshTick.set(refreshTick() + 1);

  const runNow = async () => {
    if (running()) return;
    running.set(true);
    runError.set("");
    runResult.set(null);
    try {
      const result = await runSchedulerNow();
      runResult.set(result);
      const outcome = schedulerOutcome(result);
      if (outcome.kind === "error") runError.set(result.error || "调度请求未被接受，请核对状态后重试");
      toast(outcome.title, { kind: outcome.kind === "error" ? "error" : outcome.kind === "completed" ? "success" : "info" });
      scheduler.refetch();
    } catch (err) {
      const conflict = errorStatus(err) === 409;
      const detail = conflict ? "已有调度任务正在运行，请刷新状态后重试" : isServiceUnavailable(err) ? "调度服务暂不可用（503），请检查服务端并刷新状态后重试" : "运行结果未确认，请先刷新状态核对，避免重复触发。";
      runError.set(detail);
      toast(conflict ? "调度器正忙" : "触发调度失败", { kind: conflict ? "warning" : "error", description: detail });
    } finally {
      running.set(false);
    }
  };

  return (
    <View class="gap-4">
      <SectionHeading
        title="系统运维"
        description="查看自检诊断、调度状态，并手动执行一次调度任务（当前服务端通常为提醒评估）。"
        
      />

      <If when={doctor.error()}>
        <If when={isServiceUnavailable(doctor.error())}>
          <DisabledAlert title="运维诊断不可用" onRetry={() => doctor.refetch()} />
        </If>
        <If when={!isServiceUnavailable(doctor.error())}>
          <ErrorAlert title="无法加载系统诊断" error={doctor.error()} onRetry={() => doctor.refetch()} />
        </If>
      </If>
      <If when={doctor.loading() && !doctor()}>
        <LoadingCard rows={3} label="正在加载系统诊断" />
      </If>
      <If when={doctor() && !doctor.error()}>
        <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-4">
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <Text class="text-sm font-medium text-foreground">系统诊断</Text>
            <Badge variant={doctor()!.ok ? "success" : "warning"} presentation="dot">
              {doctor()!.ok ? "整体正常" : "存在待处理项"}
            </Badge>
          </View>
          <Text class="text-xs text-muted-foreground">生成时间 {fmtDateTime(doctor()!.generated_at)}</Text>
          <Each of={doctor()!.checks ?? []} key={(check) => check.id}>
            {(check) => (
              <View class="flex-row flex-wrap items-center gap-2 border-t border-border pt-2">
                <Badge variant={doctorView(check()).tone}>{doctorView(check()).label}</Badge>
                <Text class="w-[104px] text-xs font-medium text-foreground">{doctorCheckLabel(check().id)}</Text>
                <Text class="min-w-[200px] flex-1 text-xs text-muted-foreground">{doctorView(check()).message}</Text>
              </View>
            )}
          </Each>
          <If when={doctor()!.storage}>
            <View class="gap-1 border-t border-border pt-2">
              <View class="flex-row flex-wrap items-center gap-2">
                <Badge variant={doctor()!.storage?.integrity_ok ? "success" : "destructive"} presentation="dot">
                  {doctor()!.storage?.integrity_ok ? "数据库正常" : "数据库异常"}
                </Badge>
                <Text class="text-xs text-muted-foreground">
                  版本 {doctor()!.storage?.migrations_applied ?? 0}
                </Text>
                <Button
                  variant="ghost"
                  size="xs"
                  onPress={() => storageOpen.set(!storageOpen())}
                  accessibilityLabel={storageOpen() ? "收起存储详情" : "展开存储详情"}
                >
                  <Text class="text-xs text-current">{storageOpen() ? "收起详情" : "详情"}</Text>
                </Button>
              </View>
              <If when={storageOpen()}>
                <Text class="font-mono text-xs text-muted-foreground">
                  {doctor()!.storage?.path || "—"} · 已应用迁移 {doctor()!.storage?.migrations_applied ?? 0} 项 · 完整性 {doctor()!.storage?.integrity_ok ? "通过" : "异常"}
                </Text>
              </If>
            </View>
          </If>
        </View>
      </If>

      <If when={scheduler.error()}>
        <If when={isServiceUnavailable(scheduler.error())}>
          <DisabledAlert title="调度器不可用" onRetry={() => scheduler.refetch()} />
        </If>
        <If when={!isServiceUnavailable(scheduler.error())}>
          <ErrorAlert title="无法加载调度状态" error={scheduler.error()} onRetry={() => scheduler.refetch()} />
        </If>
      </If>
      <If when={scheduler.loading() && !scheduler()}>
        <LoadingCard rows={2} label="正在加载调度状态" />
      </If>
      <If when={scheduler() && !scheduler.error()}>
        <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-4">
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <Text class="text-sm font-medium text-foreground">定时调度</Text>
            <View class="flex-row flex-wrap items-center gap-2">
              <Badge variant={scheduler()!.enabled ? "success" : "secondary"} presentation="dot">
                {scheduler()!.enabled ? "已启用" : "未启用"}
              </Badge>
              <Badge variant={scheduler()!.running ? "info" : "secondary"}>
                {scheduler()!.running ? "运行中" : "空闲"}
              </Badge>
            </View>
          </View>
          <View class="flex-row flex-wrap gap-3">
            <View class="min-w-[140px] flex-1 gap-0.5">
              <Text class="text-xs text-muted-foreground">调度器</Text>
              <Text class="font-mono text-sm text-foreground">{scheduler()!.scheduler === "in-process" || !scheduler()!.scheduler ? "进程内" : scheduler()!.scheduler}</Text>
            </View>
            <View class="min-w-[140px] flex-1 gap-0.5">
              <Text class="text-xs text-muted-foreground">间隔</Text>
              <Text class="font-mono text-sm text-foreground">{scheduler()!.interval_minutes ?? "—"} 分钟</Text>
            </View>
            <View class="min-w-[180px] flex-1 gap-0.5">
              <Text class="text-xs text-muted-foreground">上次运行</Text>
              <Text class="font-mono text-sm text-foreground">{scheduler()!.last_run_at ? fmtDateTime(scheduler()!.last_run_at!) : "—"}</Text>
            </View>
            <View class="min-w-[180px] flex-1 gap-0.5">
              <Text class="text-xs text-muted-foreground">下次运行</Text>
              <Text class="font-mono text-sm text-foreground">{scheduler()!.next_run_at ? fmtDateTime(scheduler()!.next_run_at!) : "—"}</Text>
            </View>
          </View>
          <If when={scheduler()!.last_error}>
            <Text class="text-xs text-destructive">上次错误：{scheduler()!.last_error}</Text>
          </If>
          <View class="flex-row flex-wrap items-center gap-2">
            <Button size="sm" loading={running()} disabled={running() || scheduler.loading() || scheduler()!.running} onPress={runNow} accessibilityLabel="立即运行一次">
              <Text class="text-sm text-current">立即运行一次</Text>
            </Button>
            <Button variant="ghost" size="sm" disabled={running()} loading={doctor.loading() || scheduler.loading()} onPress={() => { doctor.refetch(); scheduler.refetch(); }} accessibilityLabel="刷新运维状态">
              <Text class="text-sm text-current">刷新</Text>
            </Button>
          </View>
          <Text class="text-xs text-muted-foreground">立即运行可能评估提醒并发送通知。接受请求不代表所有任务成功；当前接口无法确认真实 worker 是否接入，请结合执行明细和服务日志核对。</Text>
          {/* TODO: backend capability flag for a real attached Scheduler vs placeholder fallback. */}
          <If when={runError()}>
            <Text class="text-xs text-destructive">{runError()}</Text>
          </If>
          <If when={runResult()}>
            <View class="gap-1 border-t border-border pt-2">
              <Text class="text-xs font-medium text-foreground">
                {schedulerOutcome(runResult()!).title}
              </Text>
              <Text class="font-mono text-xs text-muted-foreground">task_id {runResult()!.task_id || "—"}</Text>
              <Each of={Object.entries(runResult()?.stats ?? {})} key={(entry) => entry[0]}>
                {(entry) => <Text class="text-xs text-muted-foreground">{entry()[0]}：{configDisplayValue(entry()[1])}</Text>}
              </Each>
              <If when={runResult()!.error}>
                <Text class="text-xs text-destructive">{runResult()!.error}</Text>
              </If>
            </View>
          </If>
        </View>
      </If>
    </View>
  );
}

function AppearancePanel() {
  return (
    <View class="gap-4">
      <SectionHeading
        title="外观"
        description="外观偏好保存在本机，并立即应用到整个工作台。"
        badge={<Badge variant="secondary">本机偏好</Badge>}
      />
      <View class="gap-4 rounded-(--radius-md) border border-border bg-card p-4">
        <Field class="w-full">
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
            当前：{APPEARANCE_LABEL[appearance()]}。跟随系统时，界面会随操作系统的浅色/深色自动切换。
          </FieldDescription>
        </Field>

      </View>

    </View>
  );
}

const CHANNEL_LABEL: Record<string, string> = {
  email: "邮件",
  wecom: "企业微信机器人",
  wecom_aibot: "企业微信智能机器人",
  wechat: "微信公众号",
  feishu: "飞书",
  dingtalk: "钉钉",
  telegram: "Telegram",
  webhook: "Webhook",
  serverchan: "Server酱",
  pushplus: "PushPlus",
  astrbot: "AstrBot",
  ntfy: "ntfy",
  gotify: "Gotify",
  pushover: "Pushover",
};

function channelLabel(item: { id: string; display_name?: string | null }): string {
  return CHANNEL_LABEL[item.id] || item.display_name || item.id;
}

function NotificationsPanel() {
  const refreshTick = signal(0);
  const channels = resource(refreshTick, async (_tick, { signal: abort }) =>
    fetchNotifyChannels(abort),
  );
  const title = signal("通知测试");
  const content = signal("这是一条来自股票智能分析的测试通知。");
  const testing = signal<string | null>(null);
  const lastTestChannel = signal<NotifyChannelInfo | null>(null);
  const result = signal<{
    channel: string;
    ok: boolean;
    summary: string;
    details: string[];
    technical: string[];
  } | null>(null);
  const detailOpen = signal(false);

  const rows = () => channels()?.channels ?? [];
  const configuredCount = () => rows().filter((item) => item.configured).length;

  const describeResult = (channel: string, response: NotifyTestResult) => {
    const attempts = response.attempts ?? [];
    const details = attempts.map((attempt) => {
      const label = CHANNEL_LABEL[attempt.channel] || attempt.channel;
      if (attempt.success) return `${label}：渠道已接受`;
      return `${label}：投递失败${attempt.retryable ? "（可重试）" : ""}`;
    });
    const technical = attempts
      .filter((attempt) => !attempt.success)
      .map((attempt) => {
        const code = attempt.error_code ? ` (${attempt.error_code})` : "";
        const diagnostics = attempt.diagnostics ? ` · ${attempt.diagnostics}` : "";
        return `${attempt.channel} · 失败${code}${diagnostics}`;
      });
    const delivered = Boolean(response.delivered);
    const suppressed = response.suppressed ?? null;
    const summary = delivered
      ? "测试通知已被渠道接受（不代表收件人已收到）"
      : suppressed
        ? `测试通知已抑制：${suppressed}`
        : attempts.length > 0
          ? "测试通知投递失败"
          : "测试通知未投递";
    return { channel, ok: delivered, summary, details, technical };
  };

  const sendTest = async (channel: NotifyChannelInfo) => {
    if (testing() || !channel.configured) return;
    lastTestChannel.set(channel);
    testing.set(channel.id);
    result.set(null);
    detailOpen.set(false);
    try {
      const response = await testNotifyChannel({
        channel: channel.id,
        title: title().trim() || undefined,
        content: content().trim() || undefined,
      });
      result.set(describeResult(channelLabel(channel), response));
    } catch (err) {
      result.set({
        channel: channelLabel(channel),
        ok: false,
        summary: isServiceUnavailable(err) ? "通知服务暂不可用，请稍后重试" : "测试通知请求失败",
        details: [],
        technical: [errorMessage(err)],
      });
    } finally {
      testing.set(null);
    }
  };

  return (
    <View class="gap-4">
      <SectionHeading
        title="通知渠道"
        description="测试服务端当前生效的通知配置，会向真实渠道发送消息；不测试尚未保存的草稿。"
        
      />

      <If when={channels.error()}>
        <If when={isServiceUnavailable(channels.error())}>
          <DisabledAlert title="通知渠道不可用" onRetry={() => channels.refetch()} />
        </If>
        <If when={!isServiceUnavailable(channels.error())}>
          <ErrorAlert
            title="无法加载通知渠道"
            error={channels.error()}
            onRetry={() => channels.refetch()}
          />
        </If>
      </If>
      <If when={channels.loading() && !channels()}>
        <LoadingCard rows={3} label="正在加载通知渠道" />
      </If>

      <If when={channels()}>
        <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-4">
          <Text class="text-sm font-medium text-foreground">测试消息内容</Text>
          <View class="flex-row flex-wrap gap-3">
            <Field class="min-w-[220px] flex-1">
              <FieldLabel>
                <Text>标题</Text>
              </FieldLabel>
              <Input
                value={title()}
                onChange={({ value }) => title.set(value)}
                placeholder="通知测试"
                accessibilityLabel="测试通知标题"
                disabled={testing() !== null}
              />
            </Field>
            <Field class="min-w-[260px] flex-[1.5]">
              <FieldLabel>
                <Text>正文</Text>
              </FieldLabel>
              <Input
                value={content()}
                onChange={({ value }) => content.set(value)}
                placeholder="测试通知正文"
                accessibilityLabel="测试通知内容"
                disabled={testing() !== null}
              />
            </Field>
          </View>
        </View>

        <If when={result()}>
          <Alert
            variant={result()!.ok ? "success" : "destructive"}
            icon={result()!.ok ? "check" : "triangle-alert"}
          >
            <AlertTitle>
              {result()!.channel} · {result()!.summary}
            </AlertTitle>
            <AlertDescription>
              {result()!.details.length > 0 ? result()!.details.join("；") : "测试请求未返回渠道结果。"} 重试可能重复发送，请先核对目标渠道；被抑制的请求不代表投递成功。
            </AlertDescription>
            <If when={!result()!.ok && lastTestChannel()}>
              <AlertAction><Button size="sm" variant="outline" disabled={testing() !== null} onPress={() => { if (lastTestChannel()) void sendTest(lastTestChannel()!); }} accessibilityLabel="重新发送测试通知">重新发送测试</Button></AlertAction>
            </If>
          </Alert>
        </If>
        <If when={result() && result()!.technical.length > 0}>
          <View class="gap-1">
            <Button
              variant="ghost"
              size="xs"
              onPress={() => detailOpen.set(!detailOpen())}
              accessibilityLabel={detailOpen() ? "收起错误详情" : "查看错误详情"}
              class="self-start"
            >
              <Text class="text-xs text-current">{detailOpen() ? "收起详情" : "查看详情"}</Text>
            </Button>
            <If when={detailOpen()}>
              <Text class="select-text font-mono text-xs text-muted-foreground">
                {result()!.technical.join("；")}
              </Text>
            </If>
          </View>
        </If>

        <If when={rows().length === 0}>
          <Empty class="border border-dashed border-border">
            <EmptyHeader>
              <EmptyMedia variant="icon">
                <Icon icon={Bell} size={20} class="text-muted-foreground" />
              </EmptyMedia>
              <EmptyTitle>暂无通知渠道</EmptyTitle>
              <EmptyDescription>系统尚未注册任何通知渠道。</EmptyDescription>
            </EmptyHeader>
            <EmptyContent>
              <Button
                variant="outline"
                size="sm"
                onPress={() => channels.refetch()}
                accessibilityLabel="重新加载通知渠道"
              >
                <Icon icon={RefreshCw} size={14} class="text-current" />
                <Text class="text-sm text-current">重新加载</Text>
              </Button>
            </EmptyContent>
          </Empty>
        </If>
        <If when={rows().length > 0 && configuredCount() === 0}>
          <Alert variant="warning" icon="info" role="none">
            <AlertTitle>尚未配置任何通知渠道</AlertTitle>
            <AlertDescription>
              请在服务端配置渠道凭据（如邮件 HTTP bridge、机器人 Webhook），重启后刷新再测试。
            </AlertDescription>
          </Alert>
        </If>
        <If when={rows().length > 0}>
          <View class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
            <Each of={rows()} key={(item) => item.id}>
              {(item) => (
                <View class="flex-row flex-wrap items-center justify-between gap-3 border-b border-border px-4 py-3 last:border-b-0">
                  <View class="min-w-[180px] flex-1 gap-0.5">
                    <View class="flex-row flex-wrap items-center gap-2">
                      <Text class="truncate text-sm font-medium text-foreground">
                        {channelLabel(item())}
                      </Text>
                      <Badge variant={item().configured ? "success" : "secondary"} presentation="dot">
                        {item().configured ? "已配置" : "未配置"}
                      </Badge>
                    </View>
                  </View>
                  <Button
                    variant="outline"
                    size="sm"
                    onPress={() => sendTest(item())}
                    loading={testing() === item().id}
                    disabled={!item().configured || (testing() !== null && testing() !== item().id)}
                    accessibilityLabel={`发送测试 ${channelLabel(item())}`}
                    tooltip={!item().configured ? <Tooltip>请先配置该渠道</Tooltip> : undefined}
                  >
                    <Text class="text-sm text-current">发送测试</Text>
                  </Button>
                </View>
              )}
            </Each>
          </View>
        </If>
      </If>
    </View>
  );
}

function providerDisplayName(value: string | null | undefined): string {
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
    dashscope: "通义千问 DashScope",
    moonshot: "Moonshot",
    local_cli: "本地 CLI",
    custom: "自定义",
    aihubmix: "AiHubMix",
    bedrock: "Amazon Bedrock",
    openrouter: "OpenRouter",
    azure: "Azure OpenAI",
    azure_openai: "Azure OpenAI",
    groq: "Groq",
    mistral: "Mistral",
    xai: "xAI",
    siliconflow: "硅基流动",
    zhipu: "智谱",
    minimax: "MiniMax",
    stepfun: "阶跃星辰",
    volcengine: "火山引擎",
    vertex: "Google Vertex",
    modelflare: "ModelFlare",
    anspire: "Anspire",
    requesty: "Requesty",
  };
  return map[raw.toLowerCase()] ?? raw;
}

function modelDisplayName(value: string | null | undefined): string {
  const raw = (value ?? "").trim();
  if (!raw) return "（未命名模型）";
  const map: Record<string, string> = {
    "gpt-4o-mini": "GPT-4o mini",
    "gpt-4o": "GPT-4o",
    "gpt-4.1-mini": "GPT-4.1 mini",
    "gpt-4.1": "GPT-4.1",
    "o3-mini": "o3-mini",
  };
  const lower = raw.toLowerCase();
  if (map[lower]) return map[lower];
  if (lower.startsWith("gpt-")) return `GPT-${raw.slice(4)}`;
  if (lower.startsWith("deepseek-")) return `DeepSeek-${raw.slice(9)}`;
  if (lower.startsWith("claude-")) return `Claude-${raw.slice(7)}`;
  if (lower.startsWith("gemini-")) return `Gemini-${raw.slice(7)}`;
  return raw;
}

function llmStatusMessage(message: string | null | undefined): string {
  const text = (message ?? "").trim();
  if (!text) return "—";
  const ready = text.match(/^(\d+) provider\(s\) ready$/i);
  if (ready) return `${ready[1]} 个 LLM 服务可用`;
  if (text === "no enabled and configured LLM provider") return "尚未配置可用的 LLM 服务商";
  const routed = text.match(/^([A-Za-z0-9_.-]+)\s*\/\s*(.+)$/);
  if (routed) return `${providerDisplayName(routed[1])} · ${modelDisplayName(routed[2])}`;
  return text;
}

function ModelRow(props: { model: AgentModel }) {
  const model = () => props.model;
  const modelName = () => modelDisplayName(model().model);
  return (
    <View class="flex-row flex-wrap items-center justify-between gap-3 border-b border-border px-4 py-3 last:border-b-0">
      <View class="min-w-[200px] flex-1 gap-0.5">
        <View class="flex-row flex-wrap items-center gap-2">
          <Text class="truncate text-sm font-medium text-foreground">{modelName()}</Text>
          <Badge variant="secondary">{providerDisplayName(model().provider)}</Badge>
          <If when={model().is_primary}>
            <Badge variant="success" presentation="dot">主模型</Badge>
          </If>
          <If when={model().is_fallback}>
            <Badge variant="info" presentation="dot">备用</Badge>
          </If>
        </View>
        <Text class="truncate text-xs text-muted-foreground">
          服务商：{providerDisplayName(model().provider)} · 来源：{providerDisplayName(model().source)}
        </Text>
      </View>
    </View>
  );
}

function DataSourceRow(props: { plugin: PluginStatus }) {
  const plugin = () => props.plugin;
  const failure = () => pluginFailureMessage(props.plugin.state);
  const providers = () => plugin().providers ?? [];
  const providerLabel = (value: string) => {
    const map: Record<string, string> = {
      quote: "实时行情",
      history: "历史行情",
      news: "资讯",
      fundamentals: "基本面",
      intraday: "分时",
    };
    return map[value.toLowerCase()] ?? value;
  };
  return (
    <View class="flex-row flex-wrap items-center justify-between gap-3 border-b border-border px-4 py-3 last:border-b-0">
      <View class="min-w-[200px] flex-1 gap-0.5">
        <View class="flex-row flex-wrap items-center gap-2">
          <Text class="truncate text-sm font-medium text-foreground">{plugin().name || plugin().id}</Text>
          <Badge variant="secondary">v{plugin().version || "—"}</Badge>
          <Badge variant={pluginStateTone(plugin())} presentation="dot">
            {pluginStateLabel(plugin().state)}
          </Badge>
          <Badge variant={plugin().enabled ? "success" : "secondary"}>
            {plugin().enabled ? "启用" : "禁用"}
          </Badge>
        </View>
        <If when={providers().length > 0}>
          <View class="flex-row flex-wrap items-center gap-1 pt-0.5">
            <Each of={providers()} key={(item) => item}>
              {(item) => <Badge variant="outline">{providerLabel(item())}</Badge>}
            </Each>
          </View>
        </If>
        <If when={failure()}>
          <Text class="text-xs text-destructive">{failure() ?? ""}</Text>
        </If>
      </View>
    </View>
  );
}

function IntegrationsPanel() {
  const refreshTick = signal(0);
  const status = resource(refreshTick, async (_tick, { signal: abort }) =>
    fetchAgentStatus(abort),
  );
  const models = resource(refreshTick, async (_tick, { signal: abort }) =>
    fetchAgentModels(abort),
  );
  const plugins = resource(refreshTick, async (_tick, { signal: abort }) => fetchPlugins(abort));

  const modelRows = () => models()?.models ?? [];
  const dataSources = () =>
    (plugins()?.statuses ?? []).filter(
      (plugin) =>
        plugin.id.startsWith("market") ||
        (plugin.providers ?? []).some((provider) => provider.startsWith("market")),
    );

  return (
    <View class="gap-4">
      <SectionHeading
        title="LLM 与数据源"
        description="查看 LLM 服务状态、可用模型与行情数据源。"
        badge={<Badge variant="secondary">只读</Badge>}
      />

      <View class="gap-2">
        <View class="flex-row flex-wrap items-center justify-between gap-2">
          <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>
            LLM 服务
          </Text>
          <Button
            variant="outline"
            size="sm"
            onPress={() => refreshTick.set(refreshTick() + 1)}
            loading={status.loading() || models.loading() || plugins.loading()}
            accessibilityLabel="刷新模型与数据源"
          >
            <Icon icon={RefreshCw} size={14} class="text-current" />
            <Text class="text-sm text-current">刷新</Text>
          </Button>
        </View>
        <If when={status.error()}>
          <If when={isServiceUnavailable(status.error())}>
            <DisabledAlert
              title="LLM 服务不可用"
              onRetry={() => status.refetch()}
            />
          </If>
          <If when={!isServiceUnavailable(status.error())}>
            <ErrorAlert
              title="无法加载 LLM 状态"
              error={status.error()}
              onRetry={() => status.refetch()}
            />
          </If>
        </If>
        <If when={status.loading() && !status()}>
          <LoadingCard rows={1} label="正在加载 LLM 状态" />
        </If>
        <If when={status()}>
          <View class="flex-row flex-wrap items-center justify-between gap-3 rounded-(--radius-md) border border-border bg-card p-4">
            <View class="min-w-[180px] flex-1 gap-1">
              <View class="flex-row flex-wrap items-center gap-2">
                <Text class="text-sm font-medium text-foreground">LLM 服务</Text>
                <Badge variant={status()!.available ? "success" : "warning"} presentation="dot">
                  {status()!.available ? "可用" : "未就绪"}
                </Badge>
                <If when={status()!.version}>
                  <Badge variant="secondary">v{status()!.version}</Badge>
                </If>
              </View>
              <Text class="text-xs text-muted-foreground">{llmStatusMessage(status()!.message)}</Text>
            </View>
          </View>
        </If>
      </View>

      <If when={models.error()}>
        <If when={isServiceUnavailable(models.error())}>
          <DisabledAlert title="模型列表不可用" onRetry={() => models.refetch()} />
        </If>
        <If when={!isServiceUnavailable(models.error())}>
          <ErrorAlert
            title="无法加载 LLM 模型"
            error={models.error()}
            onRetry={() => models.refetch()}
          />
        </If>
      </If>
      <If when={models.loading() && !models()}>
        <LoadingCard rows={2} label="正在加载 LLM 模型" />
      </If>
      <If when={models() && !models.error()}>
        <View class="gap-2">
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>
              可用模型
            </Text>
            <Text class="text-xs text-muted-foreground">共 {modelRows().length} 个</Text>
          </View>
          <If when={modelRows().length === 0}>
            <Empty class="border border-dashed border-border">
              <EmptyHeader>
                <EmptyMedia variant="icon">
                  <Icon icon={Database} size={20} class="text-muted-foreground" />
                </EmptyMedia>
                <EmptyTitle>暂无 LLM 模型</EmptyTitle>
                <EmptyDescription>尚未配置可用的 LLM 服务商或模型，请在「LLM 与数据源」检查配置。</EmptyDescription>
              </EmptyHeader>
            </Empty>
          </If>
          <If when={modelRows().length > 0}>
            <View class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
              <Each of={modelRows()} key={(item) => item.deployment_id}>
                {(item) => <ModelRow model={item()} />}
              </Each>
            </View>
          </If>
        </View>
      </If>

      <If when={plugins.error()}>
        <If when={isServiceUnavailable(plugins.error())}>
          <DisabledAlert title="数据源插件不可用" onRetry={() => plugins.refetch()} />
        </If>
        <If when={!isServiceUnavailable(plugins.error())}>
          <ErrorAlert
            title="无法加载数据源插件"
            error={plugins.error()}
            onRetry={() => plugins.refetch()}
          />
        </If>
      </If>
      <If when={plugins.loading() && !plugins()}>
        <LoadingCard rows={3} label="正在加载数据源插件" />
      </If>
      <If when={plugins() && !plugins.error()}>
        <View class="gap-2">
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>
              数据源插件
            </Text>
            <Text class="text-xs text-muted-foreground">共 {dataSources().length} 个</Text>
          </View>
          <If when={dataSources().length === 0}>
            <Empty class="border border-dashed border-border">
              <EmptyHeader>
                <EmptyMedia variant="icon">
                  <Icon icon={Server} size={20} class="text-muted-foreground" />
                </EmptyMedia>
                <EmptyTitle>暂无数据源插件</EmptyTitle>
                <EmptyDescription>暂无行情或资讯数据源。</EmptyDescription>
              </EmptyHeader>
            </Empty>
          </If>
          <If when={dataSources().length > 0}>
            <View class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
              <Each of={dataSources()} key={(item) => item.id}>
                {(item) => <DataSourceRow plugin={item()} />}
              </Each>
            </View>
          </If>
        </View>
      </If>
    </View>
  );
}

const LEGACY_KIND_LABEL: Record<string, string> = {
  env: "环境变量",
  database: "数据库",
  watchlist: "自选股票",
  strategies: "策略",
  oauth: "登录凭据",
  settings: "系统设置",
};

const IMPORT_KEY_LABEL: Record<string, string> = {
  watchlist: "自选股票",
  settings: "系统设置",
  llm_provider: "LLM 服务商",
  llm_model: "LLM 模型",
  stock_list: "股票列表",
  env_keys: "环境变量键",
  database_tables: "数据库表",
  oauth_tokens: "登录凭据",
  strategies: "策略",
};

function importEntryLabel(key: string): string {
  return IMPORT_KEY_LABEL[key] ?? key;
}

function LegacyItemRow(props: { item: LegacyImportItem }) {
  const item = () => props.item;
  const details = () => item().details ?? [];
  return (
    <View class="gap-1.5 border-b border-border px-4 py-3 last:border-b-0">
      <View class="flex-row flex-wrap items-center justify-between gap-2">
        <View class="min-w-[160px] flex-row flex-wrap items-center gap-2">
          <Badge variant="secondary">{LEGACY_KIND_LABEL[item().kind] ?? item().kind}</Badge>
          <Text class="truncate text-sm font-medium text-foreground">{item().summary}</Text>
        </View>
        <Badge variant={item().found ? "success" : "secondary"} presentation="dot">
          {item().found ? "已发现" : "未发现"}
        </Badge>
      </View>
      <If when={item().found}>
        <Text class="truncate font-mono text-xs text-muted-foreground">{item().path}</Text>
      </If>
      <If when={details().length > 0}>
        <View class="gap-0.5">
          <Each of={details()} key={(line, index) => `${index}-${line}`}>
            {(line) => <Text class="text-xs text-muted-foreground">· {legacyImportMessage(line())}</Text>}
          </Each>
        </View>
      </If>
    </View>
  );
}

function formatImportValue(value: unknown): string {
  if (value === null || value === undefined || value === "") return "—";
  if (typeof value === "string") return value;
  if (typeof value === "number" || typeof value === "boolean") return String(value);
  if (Array.isArray(value)) {
    return value.length > 0 ? value.map((item) => formatImportValue(item)).join("、") : "（空）";
  }
  if (typeof value === "object") {
    const entries = Object.entries(value as Record<string, unknown>);
    if (entries.length === 0) return "（空）";
    return entries
      .map(([key, entry]) => `${importEntryLabel(key)}：${formatImportValue(entry)}`)
      .join("；");
  }
  return String(value);
}

function legacyImportMessage(value: string): string {
  const text = value.trim();
  if ((text.startsWith("{") && text.endsWith("}")) || (text.startsWith("[") && text.endsWith("]"))) {
    try {
      return formatImportValue(JSON.parse(text));
    } catch {
      // Fall through to the plain text handling below.
    }
  }
  if (/^strategies:.*no custom strategy store/i.test(text)) {
    const match = text.match(/(\d+)\s*file\(s\)/i);
    return `策略：当前版本未接入自定义策略仓库，导入时将跳过${match ? ` ${match[1]} 个` : ""}策略文件`;
  }
  if (/^strategies:.*skipped/i.test(text)) {
    return "已跳过自定义策略（暂不支持导入）";
  }
  if (text === "oauth") return "登录凭据";
  if (text === "strategies") return "策略";
  if (/^oauth:.*no token files found/i.test(text)) return "登录凭据：未找到可导入的 token 文件";
  if (/looked in (.+)$/i.test(text)) return text.replace(/looked in (.+)$/i, "已查找 $1");
  if (/^oauth:/i.test(text)) return text.replace(/^oauth:\s*/i, "登录凭据：");
  if (/^strategies:/i.test(text)) return text.replace(/^strategies:\s*/i, "策略：");
  return text;
}

function importEntries(value: Record<string, unknown> | null | undefined): { key: string; value: string }[] {
  return Object.entries(value ?? {}).map(([key, entry]) => ({
    key: importEntryLabel(key),
    value: formatImportValue(entry),
  }));
}

function LegacyImportPanel() {
  const path = signal("");
  const scanning = signal(false);
  const validating = signal(false);
  const applying = signal(false);
  const scanResult = signal<LegacyImportScan | null>(null);
  const scanError = signal<unknown>(null);
  const validateResult = signal<LegacyImportValidateResult | null>(null);
  const validateError = signal<unknown>(null);
  const applyResult = signal<LegacyImportApplyResult | null>(null);
  const applyError = signal<unknown>(null);
  const confirmImportOpen = signal(false);
  const validatedPath = signal<string | undefined>(undefined);

  const requestPath = () => path().trim() || undefined;
  const scanItems = () => scanResult()?.items ?? [];
  const valid = () => validateResult()?.valid === true;
  const importedRows = () => importEntries(applyResult()?.imported);
  const willImportRows = () => importEntries(validateResult()?.will_import);
  const issues = () => validateResult()?.issues ?? [];

  const clearOutcome = () => {
    applyResult.set(null);
    applyError.set(null);
  };

  const doScan = async () => {
    if (busy()) return;
    scanning.set(true);
    scanError.set(null);
    validateResult.set(null);
    validateError.set(null);
    clearOutcome();
    try {
      scanResult.set(await scanLegacyImport(requestPath()));
    } catch (err) {
      scanResult.set(null);
      scanError.set(err);
    } finally {
      scanning.set(false);
    }
  };

  const doValidate = async () => {
    if (busy() || !scanResult()) return;
    validating.set(true);
    validateError.set(null);
    clearOutcome();
    try {
      const source = scanResult()!.source_path;
      validateResult.set(await validateLegacyImport({ path: source, kinds: ["env", "database", "strategies", "oauth"] }));
      validatedPath.set(source);
    } catch (err) {
      validateResult.set(null);
      validateError.set(err);
    } finally {
      validating.set(false);
    }
  };

  const doApply = async () => {
    if (busy() || !valid() || !validatedPath()) return;
    const source = validatedPath();
    applying.set(true);
    confirmImportOpen.set(false);
    applyError.set(null);
    applyResult.set(null);
    try {
      applyResult.set(await applyLegacyImport({ path: source, kinds: ["env", "database", "strategies", "oauth"], confirm: true }));
    } catch (err) {
      applyError.set(err);
    } finally {
      // Apply is not idempotent across kinds. Re-scan/revalidate before another attempt.
      validateResult.set(null);
      validatedPath.set(undefined);
      applying.set(false);
    }
  };

  const busy = () => scanning() || validating() || applying();

  return (
    <View class="gap-4">
      <SectionHeading
        title="旧数据导入"
        description="从旧版 Python 工作区目录检测并导入配置、数据库、策略与登录凭据。"
        
      />

      <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-4">
        <Field class="min-w-[260px] flex-1">
          <FieldLabel>
            <Text>旧版工作区路径</Text>
          </FieldLabel>
          <Input
            value={path()}
            onChange={({ value }) => { path.set(value); scanResult.set(null); validateResult.set(null); validatedPath.set(undefined); confirmImportOpen.set(false); scanError.set(null); validateError.set(null); clearOutcome(); }}
            disabled={busy()}
            placeholder="例如 /home/me/stock-analysis（目录）"
            accessibilityLabel="旧版工作区路径"
            cleanable={true}
          />
          <FieldDescription>
            仅接受旧版项目目录，不接受 .env 文件路径；留空探测默认目录，校验与导入锁定扫描返回的实际目录。
          </FieldDescription>
        </Field>
        <View class="flex-row flex-wrap items-center gap-2">
          <Button
            variant="outline"
            onPress={doScan}
            loading={scanning()}
            disabled={validating() || applying()}
            accessibilityLabel="扫描旧数据"
          >
            <Icon icon={Search} size={16} class="text-current" />
            <Text class="text-sm text-current">扫描</Text>
          </Button>
          <Button
            variant="outline"
            onPress={doValidate}
            loading={validating()}
            disabled={!scanResult() || scanning() || applying()}
            accessibilityLabel="校验旧数据导入"
          >
            <Icon icon={ShieldCheck} size={16} class="text-current" />
            <Text class="text-sm text-current">校验</Text>
          </Button>
          <Button
            onPress={() => confirmImportOpen.set(true)}
            loading={applying()}
            disabled={!valid() || scanning() || validating()}
            accessibilityLabel="确认导入旧数据"
          >
            <Icon icon={FileUp} size={16} class="text-current" />
            <Text class="text-sm text-current">确认导入</Text>
          </Button>
        </View>
      </View>

      <AlertDialog open={confirmImportOpen()} onOpenChange={({ open }) => confirmImportOpen.set(open)}>
        <AlertDialogContent size="sm">
          <AlertDialogHeader>
            <AlertDialogTitle>确认导入旧数据？</AlertDialogTitle>
            <AlertDialogDescription>将从已校验目录导入旧数据。确认后才写入，存在覆盖与部分写入风险；请阅读下方范围和风险。</AlertDialogDescription>
          </AlertDialogHeader>
          <Scroll class="min-h-0 flex-auto" contentClass="gap-2">
            <Text class="font-mono text-xs text-foreground">源目录：{validatedPath() || "—"}</Text>
            <Text class="text-xs text-foreground">范围：环境配置覆盖同名项、数据库按共同列合并并跳过冲突、策略同名跳过、登录凭据整体替换。导入前会备份数据库与配置，备份可能包含敏感凭据。</Text>
            <Text class="text-xs font-medium text-foreground">检测预览（数据库数量仅为已知表，不代表全部写入范围）</Text>
            <Each of={willImportRows()} key={(item) => item.key}>
              {(item) => <Text class="text-xs text-foreground">{item().key}：{item().value}</Text>}
            </Each>
            <Text class="text-xs text-warning">高影响：策略与登录凭据会实际导入。跨类型导入不是统一事务，失败可能已部分写入，没有自动撤销。已有数据库中的相同 ID 可能指向不同账户，请勿在未核对身份映射的业务库直接合并。</Text>
            <Text class="text-xs text-muted-foreground">跳过：未发现的数据、同名策略和数据库冲突行；备份路径请保密并核对恢复方案。</Text>
          </Scroll>
          <AlertDialogFooter>
            <AlertDialogCancel accessibilityLabel="取消旧数据导入">取消</AlertDialogCancel>
            <AlertDialogAction accessibilityLabel="最终确认旧数据导入" disabled={busy() || !valid()} onPress={doApply}>确认写入旧数据</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
      <If when={scanError()}>
        <Alert variant="destructive" icon="triangle-alert">
          <AlertTitle>
            {isServiceUnavailable(scanError()) ? "扫描失败 · 服务不可用" : "扫描失败"}
          </AlertTitle>
          <AlertDescription>{errorMessage(scanError())}</AlertDescription>
          <AlertAction><Button size="sm" variant="outline" disabled={busy()} onPress={doScan} accessibilityLabel="重试旧数据扫描">重试扫描</Button></AlertAction>
        </Alert>
      </If>

      <If when={scanResult()}>
        <View class="gap-3">
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <View class="min-w-[200px] flex-row flex-wrap items-center gap-2">
              <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>
                扫描结果
              </Text>
              <Badge variant={scanResult()!.exists ? "success" : "warning"} presentation="dot">
                {scanResult()!.exists ? "路径存在" : "路径不存在"}
              </Badge>
            </View>
            <Text class="truncate font-mono text-xs text-muted-foreground">
              {scanResult()!.source_path}
            </Text>
          </View>
          <If when={scanItems().every((item) => !item.found)}>
            <Empty class="border border-dashed border-border">
              <EmptyHeader>
                <EmptyMedia variant="icon">
                  <Icon icon={FileUp} size={20} class="text-muted-foreground" />
                </EmptyMedia>
                <EmptyTitle>未扫描到旧版数据项</EmptyTitle>
                <EmptyDescription>请检查路径是否正确，或留空使用默认路径重试。</EmptyDescription>
              </EmptyHeader>
            </Empty>
          </If>
          <If when={!scanItems().every((item) => !item.found)}>
            <View class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
              <Each of={scanItems()} key={(item) => `${item.kind}-${item.path}`}>
                {(item) => <LegacyItemRow item={item()} />}
              </Each>
            </View>
          </If>
        </View>
      </If>

      <If when={validateError()}>
        <Alert variant="destructive" icon="triangle-alert">
          <AlertTitle>
            {isServiceUnavailable(validateError()) ? "校验失败 · 服务不可用" : "校验失败"}
          </AlertTitle>
          <AlertDescription>{errorMessage(validateError())}</AlertDescription>
          <AlertAction><Button size="sm" variant="outline" disabled={busy()} onPress={doValidate} accessibilityLabel="重试旧数据校验">重试校验</Button></AlertAction>
        </Alert>
      </If>

      <If when={validateResult()}>
        <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-4">
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>
              校验结果
            </Text>
            <Badge variant={valid() ? "success" : "destructive"} presentation="dot">
              {valid() ? "可以导入" : "存在阻塞问题"}
            </Badge>
          </View>
          <If when={issues().length > 0}>
            <View class="gap-1">
              <Each of={issues()} key={(issue, index) => `${index}-${issue}`}>
                {(issue) => (
                  <View class="flex-row items-start gap-1.5">
                    <Icon icon={CircleAlert} size={14} class="shrink-0 text-destructive" />
                    <Text class="min-w-0 flex-1 text-xs text-destructive">{legacyImportMessage(issue())}</Text>
                  </View>
                )}
              </Each>
            </View>
          </If>
          <If when={issues().length === 0}>
            <Text class="text-xs text-muted-foreground">未发现阻塞问题。</Text>
          </If>
          <If when={willImportRows().length > 0}>
            <View class="gap-1">
              <Text class="text-xs font-medium text-muted-foreground">将导入</Text>
              <Each of={willImportRows()} key={(item) => item.key}>
                {(item) => (
                  <View class="flex-row flex-wrap items-start justify-between gap-2">
                    <Text class="font-mono text-xs text-muted-foreground">{item().key}</Text>
                    <Text class="min-w-0 flex-1 text-right font-mono text-xs text-foreground">
                      {item().value}
                    </Text>
                  </View>
                )}
              </Each>
            </View>
          </If>
        </View>
      </If>

      <If when={applyError()}>
        <Alert variant="destructive" icon="triangle-alert">
          <AlertTitle>
            {isServiceUnavailable(applyError()) ? "导入失败 · 服务不可用" : "导入失败"}
          </AlertTitle>
          <AlertDescription>{errorMessage(applyError())}。可能已部分写入，请先核对目标数据与备份，再重新扫描、校验并确认，勿直接重复提交。</AlertDescription>
          <AlertAction><Button size="sm" variant="outline" disabled={busy()} onPress={doScan} accessibilityLabel="重新扫描并核对导入">重新扫描</Button></AlertAction>
        </Alert>
      </If>

      <If when={applyResult()}>
        <Alert variant="success" icon="check">
          <AlertTitle>旧数据导入完成</AlertTitle>
          <AlertDescription>
            备份路径：{applyResult()!.backup_path || "—"}
          </AlertDescription>
        </Alert>
      </If>
      <If when={applyResult()}>
        <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-4">
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <Text class="text-sm font-semibold text-foreground" role="header" accessibilityLevel={2}>
              导入明细
            </Text>
            <Text class="truncate font-mono text-xs text-muted-foreground">
              备份：{applyResult()!.backup_path || "—"}
            </Text>
          </View>
          <If when={importedRows().length > 0}>
            <View class="gap-1">
              <Each of={importedRows()} key={(item) => item.key}>
                {(item) => (
                  <View class="flex-row flex-wrap items-start justify-between gap-2">
                    <Text class="font-mono text-xs text-muted-foreground">{item().key}</Text>
                    <Text class="min-w-0 flex-1 text-right font-mono text-xs text-foreground">
                      {item().value}
                    </Text>
                  </View>
                )}
              </Each>
            </View>
          </If>
          <If when={importedRows().length === 0}>
            <Text class="text-xs text-muted-foreground">本次没有写入任何条目。</Text>
          </If>
          <If when={(applyResult()?.skipped.length ?? 0) > 0}>
            <View class="gap-1">
              <Text class="text-xs font-medium text-muted-foreground">已跳过</Text>
              <View class="flex-row flex-wrap gap-1">
                <Each of={applyResult()!.skipped} key={(item, index) => `${index}-${item}`}>
                  {(item) => <Badge variant="secondary">{legacyImportMessage(item())}</Badge>}
                </Each>
              </View>
            </View>
          </If>
        </View>
      </If>

      <If when={!busy() && !scanResult() && !scanError()}>
        <Alert variant="info" icon="info" role="none">
          <AlertTitle>导入流程：扫描 → 校验 → 确认导入</AlertTitle>
          <AlertDescription>
            请先扫描并核对可导入的数据，确认无误后再执行导入。
          </AlertDescription>
        </Alert>
      </If>
    </View>
  );
}


function ServerConnectionPanel() {
  const revision = () => serverConfigRevision();
  const resolution = () => {
    revision();
    return resolveServerBase();
  };
  const defaultDraft = () => {
    const override = getServerOverride();
    if (override !== null) return override;
    return resolution().source === "embedded" ? "" : resolution().base;
  };
  const draft = signal(defaultDraft());
  const inputError = signal("");
  const testState = signal<{ kind: "idle" | "testing" | "ok" | "error"; text: string }>({
    kind: "idle",
    text: "",
  });
  const guideOpen = signal<string[]>([]);

  const displayBase = () => resolution().base || "当前站点同源";
  const sourceLabel = () => serverSourceLabel(resolution().source);
  const desktop = () => embeddedServerSupported();
  const customActive = () => getServerOverride() !== null;
  const embeddedRunning = () => desktop() && embeddedServerStatus() === "running";
  const embeddedStarting = () => desktop() && embeddedServerStatus() === "starting";
  const embeddedFailed = () => desktop() && embeddedServerStatus() === "failed";
  const startEmbedded = () => {
    void retryEmbeddedServer().catch(() => {});
  };
  const switchToEmbedded = () => {
    clearServerOverride();
    inputError.set("");
    testState.set({ kind: "idle", text: "" });
    draft.set("");
    if (desktop() && embeddedServerStatus() !== "running") {
      startEmbedded();
    }
    toast("已切回本机内嵌服务端", { kind: "success" });
  };

  const runTest = async () => {
    if (testing()) return;
    const checked = validateServerBase(draft());
    if (!checked.ok) {
      inputError.set(checked.error || "服务端地址格式无效");
      testState.set({ kind: "idle", text: "" });
      return;
    }
    inputError.set("");
    const target =
      checked.value || (desktop() && embeddedRunning() ? embeddedServerUrl() : "");
    const label = target || "当前站点同源";
    testState.set({ kind: "testing", text: "正在测试连接…" });
    const controller = new AbortController();
    let timedOut = false;
    const timer = setTimeout(() => {
      timedOut = true;
      controller.abort();
    }, 5000);
    try {
      const response = await fetch(`${target}/api/health`, {
        method: "GET",
        credentials: "include",
        signal: controller.signal,
      });
      if (!response.ok) {
        testState.set({
          kind: "error",
          text: `服务端返回异常状态（HTTP ${response.status}），请确认地址指向 dsa-server`,
        });
        return;
      }
      let health: Partial<Health> | null = null;
      try {
        health = (await response.json()) as Partial<Health>;
      } catch {
        health = null;
      }
      if (!validHealthResponse(health)) {
        testState.set({ kind: "error", text: "健康检查未返回有效的 status=ok，不能确认服务正常；请检查地址与服务端日志后重试。" });
        return;
      }
      const version = health?.version || "—";
      const uptime = formatUptime(health?.uptimeSeconds ?? health?.uptime_seconds);
      testState.set({
        kind: "ok",
        text: `连接正常 · 版本 ${version} · 运行时长 ${uptime}（不代表数据库、模型或通知已就绪）`,
      });
    } catch (err) {
      if (timedOut) {
        testState.set({ kind: "error", text: "连接超时（5 秒内未响应），请检查服务端地址或网络" });
        return;
      }
      const name = err instanceof Error ? err.name : "";
      if (name === "AbortError") {
        testState.set({ kind: "error", text: "连接测试已取消" });
      } else {
        testState.set({
          kind: "error",
          text: `无法连接到服务端 ${label}，请确认服务端已启动且地址正确`,
        });
      }
    } finally {
      clearTimeout(timer);
    }
  };

  const save = () => {
    const checked = validateServerBase(draft());
    if (!checked.ok) {
      inputError.set(checked.error || "服务端地址格式无效");
      return;
    }
    inputError.set("");
    const unreachable = testState().kind === "error";
    try {
      const saved = setServerOverride(checked.value);
      draft.set(saved);
      testState.set({ kind: "idle", text: "" });
      if (unreachable) {
        toast("服务器地址已保存", { kind: "warning", description: "当前地址暂时无法连接，请确认服务端已启动" });
      } else {
        toast("服务器地址已保存", { kind: "success" });
      }
    } catch (err) {
      inputError.set(errorMessage(err));
    }
  };

  const restore = () => {
    clearServerOverride();
    inputError.set("");
    testState.set({ kind: "idle", text: "" });
    draft.set(defaultDraft());
    toast("已恢复默认服务器地址", { kind: "success" });
  };

  const testing = () => testState().kind === "testing";

  return (
    <View class="gap-4">
      <SectionHeading
        title="服务器连接"
        description="选择服务模式，配置客户端连接的服务端地址并测试连通性。"
      />

      <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-4">
        <View class="flex-row flex-wrap items-center justify-between gap-2">
          <View class="gap-1">
            <Text class="text-sm font-medium text-foreground">当前生效地址</Text>
            <Text class="font-mono text-sm text-foreground">{displayBase()}</Text>
          </View>
          <If when={sourceLabel() !== displayBase()}>
            <Badge
              variant={
                resolution().source === "custom" || resolution().source === "embedded"
                  ? "info"
                  : "secondary"
              }
            >
              {`来源：${sourceLabel()}`}
            </Badge>
          </If>
        </View>
        <Text class="text-xs text-muted-foreground">
          桌面端默认使用内嵌服务端；保存自定义地址后优先使用自定义地址。
        </Text>
      </View>

      <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-4">
        <Text class="text-sm font-medium text-foreground">服务模式</Text>
        <If when={desktop()}>
          <View class="gap-3 rounded-(--radius-sm) border border-border p-3">
            <View class="flex-row flex-wrap items-center justify-between gap-2">
              <View class="gap-1">
                <Text class="text-sm font-medium text-foreground">本机内嵌服务端（桌面默认）</Text>
                <If when={embeddedRunning()}>
                  <Text class="font-mono text-xs text-foreground">{`运行中 ${embeddedServerUrl()}`}</Text>
                </If>
                <If when={embeddedStarting()}>
                  <Text class="text-xs text-muted-foreground">启动中…</Text>
                </If>
                <If when={embeddedFailed()}>
                  <Text class="text-xs text-destructive" role="alert">
                    {`启动失败：${embeddedServerError()}`}
                  </Text>
                </If>
                <If when={!embeddedRunning() && !embeddedStarting() && !embeddedFailed()}>
                  <Text class="text-xs text-muted-foreground">尚未启动</Text>
                </If>
              </View>
              <Badge
                variant={
                  embeddedRunning()
                    ? "success"
                    : embeddedFailed()
                      ? "destructive"
                      : embeddedStarting()
                        ? "info"
                        : "secondary"
                }
                presentation="dot"
              >
                {embeddedRunning()
                  ? "运行中"
                  : embeddedFailed()
                    ? "启动失败"
                    : embeddedStarting()
                      ? "启动中"
                      : "未启动"}
              </Badge>
            </View>
            <Text class="text-xs text-muted-foreground">
              桌面客户端默认自动启动内嵌服务端，无需手动运行 dsa-server；保存自定义地址后优先使用远程服务端。
            </Text>
            <View class="flex-row flex-wrap items-center gap-2">
              <If when={embeddedFailed()}>
                <Button
                  variant="outline"
                  onPress={startEmbedded}
                  accessibilityLabel="重试内嵌服务端"
                >
                  <Icon icon={RefreshCw} size={14} class="text-current" />
                  <Text class="text-sm text-current">重试启动</Text>
                </Button>
              </If>
              <If when={!embeddedRunning() && !embeddedStarting() && !embeddedFailed()}>
                <Button
                  variant="outline"
                  onPress={startEmbedded}
                  accessibilityLabel="启动内嵌服务端"
                >
                  <Text class="text-sm text-current">启动内嵌服务端</Text>
                </Button>
              </If>
              <Button
                variant={customActive() ? "default" : "outline"}
                onPress={switchToEmbedded}
                disabled={!customActive() && !embeddedFailed()}
                accessibilityLabel="切回本机内嵌"
              >
                <Text class="text-sm text-current">切回本机内嵌</Text>
              </Button>
            </View>
          </View>
        </If>
        <If when={!desktop()}>
          <View class="gap-1 rounded-(--radius-sm) border border-border p-3">
            <Text class="text-sm font-medium text-foreground">当前站点同源</Text>
            <Text class="text-xs text-muted-foreground">
              Web 版使用当前站点同源服务端或下方自定义地址，不支持内嵌服务端。
            </Text>
          </View>
        </If>

        <View class="gap-3 rounded-(--radius-sm) border border-border p-3">
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <Text class="text-sm font-medium text-foreground">自定义服务器地址</Text>
            <Badge variant={customActive() ? "info" : "secondary"}>
              {customActive() ? "当前使用" : "未启用"}
            </Badge>
          </View>
          <Field>
            <FieldLabel>
              <Text>服务端地址</Text>
            </FieldLabel>
            <Input
              value={draft()}
              onChange={({ value }) => {
                draft.set(value);
                if (inputError()) inputError.set("");
                if (testState().kind !== "idle") testState.set({ kind: "idle", text: "" });
              }}
              placeholder="http://127.0.0.1:8000 或 http://192.168.1.10:8000"
              accessibilityLabel="服务端地址"
              disabled={testing()}
              autoComplete="url"
            />
            <FieldDescription>
              以 http:// 或 https:// 开头；留空使用当前站点同源地址，末尾斜杠会自动去除。
            </FieldDescription>
          </Field>
          <If when={inputError()}>
            <Text class="text-xs text-destructive" role="alert">{inputError()}</Text>
          </If>
          <View class="flex-row flex-wrap items-center gap-2">
            <Button
              variant="ghost"
              onPress={restore}
              disabled={testing()}
              accessibilityLabel="恢复默认服务器地址"
            >
              <Text class="text-sm text-current">恢复默认</Text>
            </Button>
            <View class="flex-1" />
            <Button
              variant="outline"
              onPress={runTest}
              loading={testing()}
              disabled={testing()}
              accessibilityLabel="测试连接"
            >
              <Icon icon={RefreshCw} size={14} class="text-current" />
              <Text class="text-sm text-current">{testing() ? "测试中…" : "测试连接"}</Text>
            </Button>
            <Button onPress={save} disabled={testing()} accessibilityLabel="保存服务器地址">
              <Text class="text-sm text-current">保存</Text>
            </Button>
          </View>
          <If when={testState().kind === "ok"}>
            <Alert variant="success" icon="circle-check">
              <AlertTitle>连接成功</AlertTitle>
              <AlertDescription>{testState().text}</AlertDescription>
            </Alert>
          </If>
          <If when={testState().kind === "error"}>
            <Alert variant="destructive" icon="triangle-alert" role="alert">
              <AlertTitle>连接失败</AlertTitle>
              <AlertDescription>{testState().text}</AlertDescription>
            </Alert>
          </If>
          <If when={testState().kind === "testing"}>
            <View class="flex-row items-center gap-2">
              <Progress indeterminate trackClass="w-32" accessibilityLabel="正在测试连接" />
              <Text class="text-xs text-muted-foreground">{testState().text}</Text>
            </View>
          </If>
        </View>
      </View>

      <View class="gap-2 rounded-(--radius-md) border border-border bg-card p-4">
        <Text class="text-sm font-medium text-foreground">首次部署？</Text>
        <Accordion value={guideOpen()} onChange={({ value }) => guideOpen.set(value)}>
          <AccordionItem value="server-guide">
            <AccordionTrigger>如何启动服务端</AccordionTrigger>
            <AccordionPanel>
              <View class="gap-3">
                <Text class="text-sm text-muted-foreground">
                  桌面客户端默认自动启动内嵌服务端，通常无需手动安装；仅在连接远程服务端或内嵌启动失败时参考以下方式：
                </Text>
                <Text class="text-sm text-muted-foreground">
                  本机手动运行：使用 Docker 启动服务端（默认监听 8000 端口）：
                </Text>
                <View class="rounded-(--radius-sm) bg-muted px-3 py-2">
                  <Text class="font-mono text-xs text-foreground">
                    docker run --rm -p 8000:8000 ghcr.io/bijinfeng/daily-stock-analysis:latest
                  </Text>
                </View>
                <Text class="text-sm text-muted-foreground">
                  也可以从 Release 下载 dsa-server 包，解压后直接运行，默认使用 8000 端口。
                </Text>
                <Text class="text-sm text-muted-foreground">
                  如果服务端运行在其他机器上，请在上方填写远程服务端地址，例如 http://192.168.1.10:8000。
                </Text>
              </View>
            </AccordionPanel>
          </AccordionItem>
        </Accordion>
      </View>
    </View>
  );
}

type UpdatePhase =
  | "idle"
  | "checking"
  | "up-to-date"
  | "available"
  | "downloading"
  | "installing"
  | "installed"
  | "installed-on-quit"
  | "error";

function AboutPanel() {
  const health = resource(async ({ signal: abort }) => fetchHealth(abort));
  const version = () => currentAppVersion(health()?.version || "—");
  const techOpen = signal(false);

  const phase = signal<UpdatePhase>(discoveredUpdate() ? "available" : "idle");
  const update = signal<AppUpdate | null>(discoveredUpdate());
  const progress = signal<UpdateProgress | null>(null);
  const errorText = signal("");
  const notice = signal("");
  const lastAction = signal<"check" | "restart" | "quit" | "open">("check");
  const controller = signal<AbortController | null>(null);

  effect(() => {
    const found = discoveredUpdate();
    if (found && update() === null && phase() === "idle") {
      update.set(found);
      phase.set("available");
    }
  });

  const busy = () =>
    phase() === "checking" || phase() === "downloading" || phase() === "installing";
  const percent = () => updateProgressPercent(progress());
  const progressText = () => formatUpdateProgress(progress());

  const runCheck = async () => {
    if (busy()) return;
    lastAction.set("check");
    errorText.set("");
    notice.set("");
    progress.set(null);
    controller.set(null);
    phase.set("checking");
    try {
      const result = await checkForUpdate();
      if (result) {
        update.set(result);
        setDiscoveredUpdate(result);
        phase.set("available");
      } else {
        update.set(null);
        setDiscoveredUpdate(null);
        phase.set("up-to-date");
      }
    } catch (err) {
      phase.set("error");
      errorText.set(updaterErrorMessage(err, "检查更新"));
    }
  };

  const startUpdate = async (mode: "restart" | "quit") => {
    const current = update();
    if (!current || !current.canInstall || busy()) return;
    lastAction.set(mode);
    errorText.set("");
    notice.set("");
    progress.set({ received: 0, total: null });
    const ctrl = new AbortController();
    controller.set(ctrl);
    phase.set("downloading");
    try {
      await downloadUpdate((p) => {
        if (controller() === ctrl) {
          progress.set({ received: p.received, total: p.total ?? null });
        }
      }, ctrl.signal);
      if (ctrl.signal.aborted || controller() !== ctrl) {
        if (controller() === ctrl) {
          controller.set(null);
          progress.set(null);
          phase.set("available");
        }
        return;
      }
      controller.set(null);
      phase.set("installing");
      if (mode === "restart") {
        await installAndRestart();
        setDiscoveredUpdate(null);
        phase.set("installed");
      } else {
        await installOnQuit();
        setDiscoveredUpdate(null);
        phase.set("installed-on-quit");
      }
    } catch (err) {
      if (controller() !== ctrl) return;
      controller.set(null);
      progress.set(null);
      const errName = (err as { name?: string } | null)?.name;
      if (ctrl.signal.aborted || errName === "AbortError") {
        phase.set("available");
        notice.set("已取消下载");
        return;
      }
      phase.set("error");
      errorText.set(updaterErrorMessage(err, "下载更新"));
    }
  };

  const cancelDownload = () => {
    const ctrl = controller();
    if (!ctrl) return;
    ctrl.abort();
    controller.set(null);
    progress.set(null);
    phase.set("available");
    notice.set("已取消下载");
  };

  const openDownloadPage = async () => {
    const current = update();
    if (!current) return;
    lastAction.set("open");
    errorText.set("");
    try {
      const result = await openUpdateUrl(current.url);
      if (!result?.opened) {
        errorText.set(`无法自动打开下载页面，请手动访问：${current.url}`);
      }
    } catch (err) {
      errorText.set(updaterErrorMessage(err, "打开发布页面"));
    }
  };

  const retry = () => {
    const action = lastAction();
    if (action === "check") runCheck();
    else if (action === "open") openDownloadPage();
    else startUpdate(action);
  };

  const showAvailable = () =>
    !!update() && phase() !== "checking" && phase() !== "up-to-date";

  return (
    <View class="gap-4">
      <View class="gap-4 rounded-(--radius-md) border border-border bg-card p-4">
        <View class="flex-row items-center gap-3">
          <View class="size-11 items-center justify-center rounded-(--radius-md) bg-accent">
            <Icon icon={Gauge} size={20} class="text-accent-foreground" />
          </View>
          <View class="min-w-0 flex-1 gap-0.5">
            <Text class="truncate text-base font-semibold text-foreground">股票智能分析</Text>
            <Text class="text-xs text-muted-foreground">Daily Stock Analysis</Text>
          </View>
        </View>

        <View class="flex-row flex-wrap gap-3">
          <View class="min-w-[148px] flex-1 gap-1">
            <Text class="text-xs text-muted-foreground">开源许可</Text>
            <Text class="text-sm text-foreground">MIT License</Text>
          </View>
          <View class="min-w-[188px] flex-1 gap-1">
            <Text class="text-xs text-muted-foreground">技术栈</Text>
            <Text class="text-sm text-foreground">Rust + NSH</Text>
          </View>
        </View>

        <View class="h-px bg-border" />

        <View class="gap-2">
          <View class="flex-row items-center justify-between gap-2">
            <View class="flex-row items-center gap-2">
              <Icon icon={Info} size={14} class="text-muted-foreground" />
              <Text class="text-sm font-medium text-foreground">技术说明</Text>
            </View>
            <Button
              variant="ghost"
              size="xs"
              onPress={() => techOpen.set(!techOpen())}
              accessibilityLabel={techOpen() ? "收起技术说明" : "展开技术说明"}
            >
              <Text class="text-xs text-current">{techOpen() ? "收起" : "展开"}</Text>
            </Button>
          </View>
          <If when={techOpen()}>
            <Text class="text-sm leading-5 text-muted-foreground">
              本应用是原 Python 版的 Rust/NSH 重写：业务能力由 Rust 插件提供，界面以 TSX 编写；界面通过统一 API 访问服务端，不直接读写本地数据库。
            </Text>
          </If>
        </View>
      </View>

      <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-4" accessibilityLabel="软件更新">
        <View class="flex-row flex-wrap items-center justify-between gap-2">
          <View class="min-w-[180px] flex-1 gap-0.5">
            <Text class="text-sm font-semibold text-foreground">软件更新</Text>
          </View>
          <Button
            variant="outline"
            size="sm"
            onPress={runCheck}
            loading={phase() === "checking"}
            disabled={busy()}
            accessibilityLabel="检查更新"
          >
            <Icon icon={RefreshCw} size={14} class="text-current" />
            <Text class="text-sm text-current">检查更新</Text>
          </Button>
        </View>

        <View class="flex-row items-start gap-1.5 rounded-(--radius-sm) bg-muted/60 px-2.5 py-2">
          <Icon icon={Download} size={13} class="shrink-0 text-muted-foreground" />
          <Text class="min-w-0 flex-1 text-xs leading-5 text-muted-foreground">
            优先使用差分更新，更快更省流量；差分不可用时自动回退完整安装包。下载和安装过程不会打断当前操作。
          </Text>
        </View>


        <If when={phase() === "checking"}>
          <View class="flex-row items-center gap-2" accessibilityLiveRegion="polite">
            <Icon icon={RefreshCw} size={14} class="text-muted-foreground" />
            <Text class="text-xs text-muted-foreground">正在检查更新…</Text>
          </View>
        </If>

        <If when={phase() === "up-to-date"}>
          <View class="flex-row items-start gap-2" accessibilityLiveRegion="polite">
            <Icon icon={CircleCheck} size={16} class="shrink-0 text-success" />
            <View class="min-w-0 flex-1 gap-0.5">
              <Text class="text-sm font-medium text-foreground">当前已是最新版本</Text>
              <Text class="text-xs text-muted-foreground">若使用 Web 版或开发模式，应用会随部署或构建自动更新。</Text>
            </View>
          </View>
        </If>

        <If when={showAvailable()}>
          <View class="gap-3">
            <View class="flex-row flex-wrap items-center gap-2">
              <Badge variant={phase() === "installed" || phase() === "installed-on-quit" ? "success" : "secondary"}>
                {phase() === "installed"
                  ? "更新已安装"
                  : phase() === "installed-on-quit"
                    ? "退出时安装"
                    : `发现新版本 v${update()?.version ?? ""}`}
              </Badge>
              <If when={update()?.shell}>
                <Badge variant="outline">运行时更新</Badge>
              </If>
            </View>

            <If when={update()?.notes && update()!.notes!.trim().length > 0}>
              <View class="gap-1 rounded-(--radius-sm) border border-border bg-background p-3">
                <Text class="text-xs font-medium text-muted-foreground">更新说明</Text>
                <Scroll class="max-h-40" contentClass="gap-1">
                  <Each of={update()!.notes!.trim().split("\n")} key={(line, index) => `${index}-${line}`}>
                    {(line) => (
                      <Text class="select-text text-xs leading-5 text-foreground">{line() || " "}</Text>
                    )}
                  </Each>
                </Scroll>
              </View>
            </If>
            <If when={!update()?.notes || update()!.notes!.trim().length === 0}>
              <Text class="text-xs text-muted-foreground">暂无更新说明。</Text>
            </If>

            <If when={phase() === "downloading"}>
              <View class="gap-1.5 rounded-(--radius-sm) border border-border bg-background p-3" accessibilityLiveRegion="polite">
                <View class="flex-row items-center justify-between gap-2">
                  <Text class="text-xs font-medium text-foreground">正在下载 v{update()?.version}</Text>
                  <Text class="font-mono text-xs tabular-nums text-muted-foreground">{progressText()}</Text>
                </View>
                <Progress
                  value={percent() ?? 0}
                  indeterminate={percent() === null}
                  accessibilityLabel={`正在下载更新 ${percent() !== null ? `${percent()}%` : ""}`}
                  trackClass="h-2"
                />
                <View class="flex-row items-center justify-between gap-2">
                  <Text class="text-xs text-muted-foreground">正在下载更新，优先使用差分更新，请保持网络连接。</Text>
                  <Button variant="outline" size="xs" onPress={cancelDownload} accessibilityLabel="取消下载">
                    <Text class="text-xs text-current">取消下载</Text>
                  </Button>
                </View>
              </View>
            </If>

            <If when={phase() === "installing"}>
              <View class="gap-2 rounded-(--radius-sm) border border-border bg-background p-3" accessibilityLiveRegion="polite">
                <View class="flex-row items-center gap-2">
                  <Icon icon={Download} size={14} class="text-primary" />
                  <Text class="text-xs font-medium text-foreground">
                    {lastAction() === "quit" ? "正在准备退出时安装…" : "正在安装更新并重启…"}
                  </Text>
                </View>
                <Progress indeterminate accessibilityLabel="正在安装更新" trackClass="h-2" />
              </View>
            </If>

            <If when={phase() === "installed"}>
              <View class="flex-row items-center gap-2 rounded-(--radius-sm) bg-success-soft px-3 py-2" accessibilityLiveRegion="polite">
                <Icon icon={CircleCheck} size={16} class="shrink-0 text-success" />
                <Text class="min-w-0 flex-1 text-xs text-success">更新已安装，应用正在重启。</Text>
              </View>
            </If>

            <If when={phase() === "installed-on-quit"}>
              <View class="flex-row items-center gap-2 rounded-(--radius-sm) bg-success-soft px-3 py-2" accessibilityLiveRegion="polite">
                <Icon icon={CircleCheck} size={16} class="shrink-0 text-success" />
                <Text class="min-w-0 flex-1 text-xs text-success">已安排在退出时安装，下次启动自动使用新版本。</Text>
              </View>
            </If>

            <If when={notice().length > 0 && phase() === "available"}>
              <Text class="text-xs text-muted-foreground">{notice()}</Text>
            </If>

            <If when={update()?.canInstall}>
              <View class="flex-row flex-wrap items-center gap-2">
                <Button
                  onPress={() => startUpdate("restart")}
                  loading={busy() && lastAction() === "restart"}
                  disabled={busy()}
                  accessibilityLabel="下载并更新（重启）"
                >
                  <Icon icon={Download} size={16} class="text-current" />
                  <Text class="text-sm text-current">下载并更新（重启）</Text>
                </Button>
                <Button
                  variant="outline"
                  onPress={() => startUpdate("quit")}
                  loading={busy() && lastAction() === "quit"}
                  disabled={busy()}
                  accessibilityLabel="退出时安装"
                >
                  <Text class="text-sm text-current">退出时安装</Text>
                </Button>
              </View>
            </If>

            <If when={!update()?.canInstall}>
              <View class="gap-2">
                <Text class="text-xs text-muted-foreground">
                  当前平台不支持应用内自动安装，请前往发布页面下载对应安装包。
                </Text>
                <Button onPress={openDownloadPage} accessibilityLabel="前往下载">
                  <Icon icon={Download} size={16} class="text-current" />
                  <Text class="text-sm text-current">前往下载</Text>
                </Button>
                <Text class="line-clamp-2 select-text text-xs text-muted-foreground">{update()?.url}</Text>
              </View>
            </If>
          </View>
        </If>

        <If when={phase() === "error" || errorText().length > 0}>
          <View class="flex-row items-start gap-2 rounded-(--radius-sm) bg-destructive/10 px-3 py-2" accessibilityLiveRegion="polite">
            <Icon icon={CircleAlert} size={16} class="shrink-0 text-destructive" />
            <View class="min-w-0 flex-1 gap-2">
              <Text class="min-w-0 text-xs text-destructive">{errorText()}</Text>
              <Button variant="outline" size="xs" onPress={retry} accessibilityLabel="重试更新操作">
                <Icon icon={RefreshCw} size={12} class="text-current" />
                <Text class="text-xs text-current">重试</Text>
              </Button>
            </View>
          </View>
        </If>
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
      { id: "system-config", label: "系统配置", icon: SlidersHorizontal },
      { id: "system-ops", label: "系统运维", icon: Server },
      { id: "appearance", label: "外观", icon: Palette },
      { id: "server", label: "服务器连接", icon: Server },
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
    title: "应用",
    items: [{ id: "about", label: "关于", icon: Info }],
  },
];

const ALL_SECTIONS: SectionItem[] = SECTION_GROUPS.flatMap((group) => group.items);

const SECTION_OPTIONS: SelectItem[] = ALL_SECTIONS.map((item) => ({
  value: item.id,
  title: item.label,
}));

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
      <If when={section() === "system-config"}>
        <SystemConfigPanel />
      </If>
      <If when={section() === "system-ops"}>
        <SystemOpsPanel />
      </If>
      <If when={section() === "appearance"}>
        <AppearancePanel />
      </If>
      <If when={section() === "server"}>
        <ServerConnectionPanel />
      </If>
      <If when={section() === "notifications"}>
        <NotificationsPanel />
      </If>
      <If when={section() === "integrations"}>
        <IntegrationsPanel />
      </If>
      <If when={section() === "legacy-import"}>
        <LegacyImportPanel />
      </If>
      <If when={section() === "about"}>
        <AboutPanel />
      </If>
    </View>
  );
}

const requestedSection = signal<SettingsSection>("overview");
const requestedRevision = signal(0);

/** Lets the shell open a specific settings tab (e.g. 插件中心 → 插件中心). */
export function openSettingsSection(next: SettingsSection) {
  requestedSection.set(next);
  requestedRevision.set(requestedRevision() + 1);
}

export function SettingsPage() {
  const initialSection = requestedSection();
  requestedSection.set("overview");
  const section = signal<SettingsSection>(initialSection);
  const pageScroll = signal<ScrollRef | null>(null);
  effect(() => {
    section();
    pageScroll()?.scrollTo({ y: 0, animated: false });
  });
  const narrow = () => windowSize().width < NARROW_WIDTH;
  let seenRevision = requestedRevision();
  effect(() => {
    const revision = requestedRevision();
    if (revision === seenRevision) return;
    seenRevision = revision;
    const next = requestedSection();
    requestedSection.set("overview");
    section.set(next);
  });

  return (
    <Scroll ref={pageScroll} class="flex-1 min-h-0" contentClass="gap-4 p-4 md:p-6">
      <PageHeader
        title="系统设置"
      />

      <If when={narrow()}>
        <View class="w-full gap-4">
          <Field class="w-full max-w-[320px]">
            <Text class="text-xs font-medium text-muted-foreground">设置分组</Text>
            <Select
              items={SECTION_OPTIONS}
              value={section()}
              onChange={({ value }) => section.set(value as SettingsSection)}
              accessibilityLabel="设置分组"
            />
          </Field>
          <SectionPanel section={section()} />
        </View>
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
                        <TabsTrigger value={item().id} selected={section() === item().id} class="w-full justify-start">
                          <Icon icon={item().icon} size={14} class="shrink-0" />
                          <Text class="truncate">{item().label}</Text>
                        </TabsTrigger>
                      )}
                    </Each>
                  </TabsList>
                </View>
              )}
            </Each>
          </View>
          <TabsContent value={section()} class="min-w-0 flex-1">
            <SectionPanel section={section()} />
          </TabsContent>
        </Tabs>
      </If>
    </Scroll>
  );
}
