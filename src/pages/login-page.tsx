import { Scroll, Text, View, resource, signal, type AutoComplete } from "nsh";
import { Icon } from "nsh-icon";
import {
  ArrowRight,
  CircleAlert,
  KeyRound,
  Lock,
  LogIn,
  LogOut,
  RefreshCw,
  ShieldCheck,
} from "nsh-icon-lucide";
import {
  Alert,
  AlertDescription,
  AlertTitle,
  Badge,
  Empty,
  EmptyContent,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  Field,
  FieldDescription,
  FieldError,
  FieldLabel,
  InputGroup,
  InputGroupAddon,
  InputGroupPasswordToggle,
  Skeleton,
  toast,
} from "nsh-ui";
import { Button, Input } from "../components/ui";
import {
  errorMessage,
  fetchAuthStatus,
  isServiceUnavailable,
  login,
  logout,
  updateAuthSettings,
} from "../api";
import { DisabledAlert, ErrorAlert } from "../components";

const PASSWORD_MIN_LENGTH = 6;

const SETUP_STATE_LABEL: Record<string, string> = {
  enabled: "登录保护已开启",
  password_retained: "登录保护未开启（已设置密码）",
  no_password: "登录保护未开启",
};

function setupStateLabel(value: string): string {
  return SETUP_STATE_LABEL[value] ?? (value || "未知状态");
}

function PanelHeader(props: { title: string; icon: string; tone?: "default" | "success" | "warning" }) {
  const toneClass = () => {
    if (props.tone === "success") return "bg-success-soft text-success";
    if (props.tone === "warning") return "bg-warning-soft text-warning";
    return "bg-muted text-muted-foreground";
  };
  return (
    <View class="flex-row items-center gap-2.5">
      <View class={`size-9 items-center justify-center rounded-(--radius-sm) ${toneClass()}`}>
        <Icon icon={props.icon} size={20} class="text-current" />
      </View>
      <View class="min-w-0 flex-1 gap-0.5">
        <Text class="truncate text-base font-semibold text-foreground" role="header" accessibilityLevel={2}>
          {props.title}
        </Text>
      </View>
    </View>
  );
}

function LoadingPanel() {
  return (
    <View class="gap-3" accessibilityState={{ busy: true }} accessibilityLabel="正在加载登录状态">
      <View class="flex-row items-center gap-2.5">
        <Skeleton class="size-9 rounded-(--radius-sm)" />
        <View class="flex-1 gap-1.5">
          <Skeleton class="h-4 w-28" />
          <Skeleton class="h-2.5 w-40" />
        </View>
      </View>
      <Skeleton class="h-3 w-full" />
      <Skeleton class="h-8 w-full rounded-(--radius-sm)" />
      <Skeleton class="h-8 w-full rounded-(--radius-sm)" />
    </View>
  );
}

function PasswordInput(props: {
  value: string;
  onChange: (value: string) => void;
  onSubmit?: () => void;
  placeholder: string;
  accessibilityLabel: string;
  autoComplete: AutoComplete;
}) {
  return (
    <View class="rounded-(--radius-md) focus-within:outline-2 focus-within:outline-offset-2 focus-within:outline-ring">
      <InputGroup>
        <Input
          value={props.value}
          onChange={({ value }) => props.onChange(value)}
          onSubmit={props.onSubmit}
          placeholder={props.placeholder}
          accessibilityLabel={props.accessibilityLabel}
          masked={true}
          autoComplete={props.autoComplete}
          maxLength={256}
          class="focus-visible:outline-0 focus-within:outline-0"
        />
        <InputGroupAddon align="inlineEnd">
          <InputGroupPasswordToggle accessibilityLabel="显示或隐藏密码" />
        </InputGroupAddon>
      </InputGroup>
    </View>
  );
}

function DisabledLoginPanel(props: { onEnter?: () => void }) {
  return (
    <View class="gap-4">
      <PanelHeader title="当前未开启登录保护" icon={ShieldCheck} tone="success" />
      <Text class="text-sm leading-5 text-muted-foreground">
        登录保护未开启，本机访问无需输入密码。你仍然可以进入工作台。
      </Text>
      <View class="flex-row items-center gap-2 rounded-(--radius-sm) bg-success-soft px-2.5 py-2">
        <Icon icon={ShieldCheck} size={14} class="shrink-0 text-success" />
        <Text class="min-w-0 flex-1 text-xs text-success">当前访问不受登录保护限制。</Text>
      </View>
      <Button
        class="w-full"
        onPress={() => {
          toast("已进入工作台", { kind: "success" });
          props.onEnter?.();
        }}
        accessibilityLabel="进入工作台"
      >
        <Icon icon={ArrowRight} size={16} class="text-current" />
        <Text class="text-sm text-current">进入工作台</Text>
      </Button>
    </View>
  );
}

function LoggedInPanel(props: {
  busy: boolean;
  message: string;
  onEnter?: () => void;
  onLogout: () => void;
}) {
  return (
    <View class="gap-4">
      <PanelHeader title="已登录" icon={ShieldCheck} tone="success" />
      <Text class="text-sm leading-5 text-muted-foreground">
        当前会话已通过登录验证，可以直接进入工作台。
      </Text>
      <If when={props.message}>
        <View class="flex-row items-start gap-1.5 rounded-(--radius-sm) bg-destructive-soft px-2.5 py-2">
          <Icon icon={CircleAlert} size={14} class="shrink-0 text-destructive" />
          <Text class="min-w-0 flex-1 text-xs text-destructive">{props.message}</Text>
        </View>
      </If>
      <View class="flex-row flex-wrap gap-2">
        <Button class="min-w-[128px] flex-1" onPress={props.onEnter} accessibilityLabel="进入工作台">
          <Icon icon={ArrowRight} size={16} class="text-current" />
          <Text class="text-sm text-current">进入工作台</Text>
        </Button>
        <Button
          variant="outline"
          class="min-w-[128px] flex-1"
          loading={props.busy}
          onPress={props.onLogout}
          accessibilityLabel="退出登录"
        >
          <Icon icon={LogOut} size={16} class="text-current" />
          <Text class="text-sm text-current">退出登录</Text>
        </Button>
      </View>
    </View>
  );
}

function NoPasswordPanel(props: { setupState: string; onRetry: () => void }) {
  return (
    <View class="gap-4">
      <PanelHeader title="尚未设置登录密码" icon={Lock} tone="warning" />
      <Empty class="border-0 p-2">
        <EmptyHeader>
          <EmptyMedia variant="icon">
            <Icon icon={KeyRound} size={20} class="text-muted-foreground" />
          </EmptyMedia>
          <EmptyTitle>暂无可用于登录的密码</EmptyTitle>
          <EmptyDescription>
            登录保护已开启，但尚未设置管理员密码（{setupStateLabel(props.setupState)}）。
          </EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button variant="outline" size="sm" onPress={props.onRetry} accessibilityLabel="重新检查登录状态">
            <Icon icon={RefreshCw} size={14} class="text-current" />
            <Text class="text-sm text-current">重新检查</Text>
          </Button>
        </EmptyContent>
      </Empty>
    </View>
  );
}

export function LoginPage(props: { onEnter?: () => void; onLogout?: () => void }) {
  const refreshTick = signal(0);
  const password = signal("");
  const setupPassword = signal("");
  const setupConfirm = signal("");
  const setupPasswordError = signal("");
  const setupConfirmError = signal("");
  const setupError = signal("");
  const setupSubmitting = signal(false);
  const validation = signal("");
  const submitting = signal(false);
  const loginError = signal("");
  const loginDisabled = signal(false);
  const loggingOut = signal(false);
  const logoutError = signal("");

  const status = resource(refreshTick, async (_tick, { signal: abort }) => fetchAuthStatus(abort));

  const settingPassword = () =>
    Boolean(status()?.authEnabled && !status()?.loggedIn && !status()?.passwordSet);

  const dismissMessages = () => {
    loginError.set("");
    loginDisabled.set(false);
    logoutError.set("");
  };

  const submit = async () => {
    if (submitting()) return;
    const value = password();
    if (!value) {
      validation.set("请输入管理员密码");
      return;
    }
    validation.set("");
    loginError.set("");
    loginDisabled.set(false);
    submitting.set(true);
    try {
      const result = await login(value);
      if (result.authEnabled === false) {
        // 服务端已关闭登录保护：按未开启保护处理，直接进入工作台。
        password.set("");
        toast("当前未开启登录保护", { kind: "info" });
        props.onEnter?.();
        status.refetch();
        return;
      }
      password.set("");
      toast("登录成功", { kind: "success" });
      props.onEnter?.();
      status.refetch();
    } catch (error) {
      if (isServiceUnavailable(error)) {
        loginDisabled.set(true);
      }
      const message = errorMessage(error);
      loginError.set(/密码错误|密码不正确|invalid password|incorrect password/i.test(message) ? "密码不正确，请重试" : message);
    } finally {
      submitting.set(false);
    }
  };

  const submitSetup = async () => {
    if (setupSubmitting()) return;
    const value = setupPassword();
    const confirm = setupConfirm();
    setupPasswordError.set("");
    setupConfirmError.set("");
    let invalid = false;
    if (!value) {
      setupPasswordError.set("请输入要设置的管理员密码");
      invalid = true;
    } else if (value.length < PASSWORD_MIN_LENGTH) {
      setupPasswordError.set(`密码长度不足，至少需要 ${PASSWORD_MIN_LENGTH} 位`);
      invalid = true;
    }
    if (!confirm) {
      setupConfirmError.set("请再次输入管理员密码");
      invalid = true;
    } else if (value && value !== confirm) {
      setupConfirmError.set("两次输入的密码不一致");
      invalid = true;
    }
    if (invalid) return;
    setupError.set("");
    setupSubmitting.set(true);
    try {
      await updateAuthSettings({
        authEnabled: true,
        password: value,
        passwordConfirm: confirm,
      });
      await login(value);
      setupPassword.set("");
      setupConfirm.set("");
      toast("管理员密码已设置，登录成功", { kind: "success" });
      props.onEnter?.();
      status.refetch();
    } catch (error) {
      setupError.set(errorMessage(error));
    } finally {
      setupSubmitting.set(false);
    }
  };

  const doLogout = async () => {
    if (loggingOut()) return;
    dismissMessages();
    loggingOut.set(true);
    try {
      await logout();
      toast("已退出登录", { kind: "success" });
      props.onLogout?.();
      status.refetch();
    } catch (error) {
      logoutError.set(errorMessage(error));
    } finally {
      loggingOut.set(false);
    }
  };

  const retry = () => {
    dismissMessages();
    status.refetch();
  };

  return (
    <Scroll
      class="flex-1 min-h-0"
      contentClass="gap-4 p-4 md:p-6"
      contentStyle={{ flexGrow: 1, justifyContent: "center" }}
    >
      <View class="w-full items-center gap-4">
        <View class="w-full max-w-[360px] gap-3">
          <View class="flex-row items-center gap-2.5 px-1">
            <View class="size-8 items-center justify-center rounded-(--radius-sm) bg-accent">
              <Icon icon={settingPassword() ? KeyRound : LogIn} size={16} class="text-accent-foreground" />
            </View>
            <View class="min-w-0 flex-1 gap-0.5">
              <Text class="truncate text-xl font-semibold text-foreground" role="header" accessibilityLevel={1}>
                {settingPassword() ? "首次设置" : "登录"}
              </Text>
              <Text class="truncate text-sm text-muted-foreground">
                {settingPassword() ? "首次使用，请先设置管理员密码" : "登录以进入工作台"}
              </Text>
            </View>
            <Badge variant="secondary" presentation="dot">登录保护</Badge>
          </View>

          <View class="gap-4 rounded-(--radius-md) border border-border bg-card p-4">
            <If when={status.loading() && !status()}>
              <LoadingPanel />
            </If>

            <If when={status.error() && isServiceUnavailable(status.error())}>
              <DisabledAlert detail="登录服务暂不可用，请稍后重试。" onRetry={retry} />
            </If>
            <If when={status.error() && !isServiceUnavailable(status.error())}>
              <ErrorAlert title="无法获取登录状态" error={status.error()} onRetry={retry} retryLabel="重试加载登录状态" />
            </If>

            <If when={status() && !status.error()}>
              <If when={!status()!.authEnabled}>
                <DisabledLoginPanel onEnter={props.onEnter} />
              </If>

              <If when={status()!.authEnabled && status()!.loggedIn}>
                <LoggedInPanel
                  busy={loggingOut()}
                  message={logoutError()}
                  onEnter={props.onEnter}
                  onLogout={doLogout}
                />
              </If>

              <If when={status()!.authEnabled && !status()!.loggedIn && !status()!.passwordSet}>
                <View class="gap-4">
                  <PanelHeader title="创建管理员密码" icon={KeyRound} tone="warning" />
                  <Text class="text-sm leading-5 text-muted-foreground">
                    登录保护已开启但尚未设置管理员密码。请先设置密码并完成登录。
                  </Text>
                  <Field invalid={setupPasswordError().length > 0}>
                    <FieldLabel><Text>管理员密码</Text></FieldLabel>
                    <PasswordInput
                      value={setupPassword()}
                      onChange={(value) => {
                        setupPassword.set(value);
                        if (setupPasswordError()) setupPasswordError.set("");
                        if (setupConfirmError()) setupConfirmError.set("");
                        if (setupError()) setupError.set("");
                      }}
                      placeholder="至少 6 位"
                      accessibilityLabel="管理员密码"
                      autoComplete="new-password"
                    />
                    <If when={setupPasswordError().length === 0}>
                      <FieldDescription>密码至少 6 位。</FieldDescription>
                    </If>
                    <FieldError>{setupPasswordError()}</FieldError>
                  </Field>
                  <Field invalid={setupConfirmError().length > 0}>
                    <FieldLabel><Text>确认密码</Text></FieldLabel>
                    <PasswordInput
                      value={setupConfirm()}
                      onChange={(value) => {
                        setupConfirm.set(value);
                        if (setupConfirmError()) setupConfirmError.set("");
                        if (setupError()) setupError.set("");
                      }}
                      onSubmit={submitSetup}
                      placeholder="请再次输入管理员密码"
                      accessibilityLabel="确认密码"
                      autoComplete="new-password"
                    />
                    <FieldError>{setupConfirmError()}</FieldError>
                  </Field>
                  <If when={setupError()}>
                    <Alert variant="destructive" icon="triangle-alert" role="alert">
                      <AlertTitle>设置管理员密码失败</AlertTitle>
                      <AlertDescription>{setupError()}</AlertDescription>
                    </Alert>
                  </If>
                  <Button
                    class="w-full"
                    loading={setupSubmitting()}
                    disabled={!setupPassword() || !setupConfirm() || setupSubmitting()}
                    onPress={submitSetup}
                    accessibilityLabel="设置管理员密码"
                  >
                    <Icon icon={KeyRound} size={16} class="text-current" />
                    <Text class="text-sm text-current">设置管理员密码</Text>
                  </Button>
                  <Button variant="outline" size="sm" onPress={retry} accessibilityLabel="重新检查登录状态">
                    <Icon icon={RefreshCw} size={14} class="text-current" />
                    <Text class="text-sm text-current">重新检查</Text>
                  </Button>
                </View>
              </If>

              <If when={status()!.authEnabled && !status()!.loggedIn && status()!.passwordSet}>
                <View class="gap-4">
                  <PanelHeader title="输入管理员密码" icon={Lock} />
                  <Field invalid={validation().length > 0}>
                    <FieldLabel>
                      <Text>管理员密码</Text>
                    </FieldLabel>
                    <PasswordInput
                      value={password()}
                      onChange={(value) => {
                        password.set(value);
                        if (validation()) validation.set("");
                        if (loginError()) loginError.set("");
                      }}
                      onSubmit={submit}
                      placeholder="请输入管理员密码"
                      accessibilityLabel="管理员密码"
                      autoComplete="password"
                    />
                    <FieldDescription>
                      密码仅用于本次登录校验，不会保存在本地。
                    </FieldDescription>
                    <FieldError>{validation()}</FieldError>
                  </Field>

                  <If when={loginError()}>
                    <Alert
                      variant={loginDisabled() ? "warning" : "destructive"}
                      icon={loginDisabled() ? "info" : "triangle-alert"}
                      role="alert"
                    >
                      <AlertTitle>{loginDisabled() ? "登录服务暂不可用" : "登录失败"}</AlertTitle>
                      <AlertDescription>{loginError()}</AlertDescription>
                    </Alert>
                  </If>

                  <Button
                    class="w-full"
                    loading={submitting()}
                    disabled={!password() || submitting()}
                    onPress={submit}
                    accessibilityLabel="登录"
                  >
                    <Icon icon={LogIn} size={16} class="text-current" />
                    <Text class="text-sm text-current">登录</Text>
                  </Button>
                </View>
              </If>
            </If>
          </View>

          <View class="flex-row flex-wrap items-center justify-center gap-1.5 px-1">
            <Icon icon={ShieldCheck} size={12} class="text-muted-foreground" />
            <Text class="text-xs text-muted-foreground">
              {status()?.setupState ? setupStateLabel(status()!.setupState) : "会话状态由服务端管理"}
            </Text>
          </View>
        </View>
      </View>
    </Scroll>
  );
}
