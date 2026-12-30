import { Text, View, type JSX } from "nsh";
import { Icon } from "nsh-icon";
import { RefreshCw } from "nsh-icon-lucide";
import {
  Alert,
  AlertAction,
  AlertDescription,
  AlertTitle,
  Empty,
  EmptyContent,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  Skeleton,
} from "nsh-ui";
import { Button } from "./ui";
import { errorMessage } from "../api";

/**
 * Inline error notice with a retry action, used by every data-backed page.
 * `title` names what failed; the message comes from the API error body.
 */
export function ErrorAlert(props: {
  title: string;
  error: unknown;
  onRetry: () => void;
  retryLabel?: string;
}) {
  return (
    <Alert variant="destructive" icon="triangle-alert" role="alert">
      <AlertTitle>{props.title}</AlertTitle>
      <AlertDescription>{errorMessage(props.error)}</AlertDescription>
      <AlertAction>
        <Button
          variant="outline"
          size="sm"
          onPress={props.onRetry}
          accessibilityLabel={props.retryLabel ?? "重试"}
        >
          <Icon icon={RefreshCw} size={14} class="text-current" />
          <Text class="text-sm text-current">重试</Text>
        </Button>
      </AlertAction>
    </Alert>
  );
}

/**
 * Degraded state for a disabled feature: the API answers 503 + `service_unavailable`.
 * Pages must show this instead of an empty table or a crash.
 */
export function DisabledAlert(props: {
  title?: string;
  detail?: string;
  onRetry?: () => void;
}) {
  return (
    <Alert variant="warning" icon="info">
      <AlertTitle>{props.title ? `${props.title} · 暂不可用` : "该功能暂不可用"}</AlertTitle>
      <AlertDescription>
        {props.detail ?? "该功能当前未启用，请联系管理员或检查系统配置后重试。"}
      </AlertDescription>
      <If when={props.onRetry}>
        <AlertAction>
          <Button variant="outline" size="sm" onPress={props.onRetry} accessibilityLabel="重试">
            <Icon icon={RefreshCw} size={14} class="text-current" />
            <Text class="text-sm text-current">重试</Text>
          </Button>
        </AlertAction>
      </If>
    </Alert>
  );
}

/**
 * Skeleton placeholder for a list-shaped panel while the request is pending.
 */
export function LoadingCard(props: { rows?: number; label?: string }) {
  const rows = () => props.rows ?? 4;
  return (
    <View
      class="gap-3 rounded-(--radius-md) border border-border bg-card p-4"
      accessibilityState={{ busy: true }}
      accessibilityLabel={props.label ?? "正在加载"}
    >
      <Skeleton class="h-4 w-40" />
      <Skeleton class="h-3 w-64" />
      <View class="gap-2 pt-1">
        <Each of={Array.from({ length: rows() }, (_, index) => index)} key={(index) => index}>
          {() => (
            <View class="flex-row items-center gap-3">
              <Skeleton class="h-8 w-8 rounded-(--radius-sm)" />
              <View class="flex-1 gap-1.5">
                <Skeleton class="h-3 w-2/5" />
                <Skeleton class="h-2.5 w-3/5" />
              </View>
              <Skeleton class="h-5 w-16 rounded-full" />
            </View>
          )}
        </Each>
      </View>
    </View>
  );
}

/**
 * Empty-state block shared by every data-backed page: icon, title,
 * description and an optional action, in a dashed frame.
 */
export function EmptyState(props: {
  icon: string;
  title: string;
  description?: string;
  action?: JSX.Element;
  class?: string;
}) {
  return (
    <Empty class={props.class ?? "border border-dashed border-border"}>
      <EmptyHeader>
        <EmptyMedia variant="icon">
          <Icon icon={props.icon} size={20} class="text-muted-foreground" />
        </EmptyMedia>
        <EmptyTitle>{props.title}</EmptyTitle>
        <If when={props.description}>
          <EmptyDescription>{props.description}</EmptyDescription>
        </If>
      </EmptyHeader>
      <If when={props.action}>
        <EmptyContent>{props.action}</EmptyContent>
      </If>
    </Empty>
  );
}
