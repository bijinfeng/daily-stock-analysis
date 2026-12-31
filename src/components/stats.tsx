import { Text, View } from "nsh";
import { Icon } from "nsh-icon";
import { Skeleton, type BadgeVariant } from "nsh-ui";
import { SignedNumber } from "./market";

const TONE_CLASS: Record<string, string> = {
  up: "text-up",
  down: "text-down",
  flat: "text-flat",
  success: "text-success",
  warning: "text-warning",
  destructive: "text-destructive",
  info: "text-info",
  secondary: "text-foreground",
};

/**
 * Metric card: label, icon, a large numeric value and an optional hint.
 * Shows a skeleton while `loading` so the layout does not jump.
 */
export function StatTile(props: {
  label: string;
  value?: string;
  /** Signed return / change rendered with direction arrow and explicit sign. */
  signed?: number | null;
  percent?: boolean;
  hint?: string;
  icon?: string;
  tone?: BadgeVariant | "up" | "down" | "flat";
  loading?: boolean;
}) {
  const toneClass = () => TONE_CLASS[props.tone ?? "secondary"] ?? "text-foreground";
  return (
    <View class="min-w-[150px] flex-1 gap-1.5 rounded-(--radius-md) border border-border bg-card px-3 py-3">
      <View class="flex-row items-center justify-between gap-2">
        <Text class="truncate text-xs text-muted-foreground">{props.label}</Text>
        <If when={props.icon}>
          <Icon icon={props.icon ?? "info"} size={14} class="shrink-0 text-muted-foreground" />
        </If>
      </View>
      <If when={props.loading}>
        <Skeleton class="h-6 w-24" />
      </If>
      <If when={!props.loading && props.signed !== undefined}>
        <SignedNumber value={props.signed} percent={props.percent} size="lg" />
      </If>
      <If when={!props.loading && props.signed === undefined}>
        <Text class={`truncate font-mono text-xl font-semibold tabular-nums ${toneClass()}`}>
          {props.value ?? "—"}
        </Text>
      </If>
      <If when={props.hint}>
        <Text class="truncate text-xs text-muted-foreground">{props.hint}</Text>
      </If>
    </View>
  );
}

const METRIC_TONE_CLASS: Record<string, string> = {
  default: "text-foreground",
  up: "text-up",
  down: "text-down",
  flat: "text-flat",
  success: "text-success",
  warning: "text-warning",
  destructive: "text-destructive",
};

/**
 * Label-over-value cell used inside cards and detail sheets. Several sit in
 * a wrapped flex row so every page reads the same way.
 */
export function MetricCell(props: {
  label: string;
  value: string;
  tone?: "default" | "success" | "warning" | "destructive" | "up" | "down" | "flat";
}) {
  return (
    <View class="min-w-0 flex-1 gap-0.5">
      <Text class="truncate text-xs text-muted-foreground">{props.label}</Text>
      <Text class={`truncate font-mono text-sm font-semibold tabular-nums ${METRIC_TONE_CLASS[props.tone ?? "default"]}`}>
        {props.value}
      </Text>
    </View>
  );
}
