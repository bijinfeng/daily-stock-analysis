import { Text, View } from "nsh";
import { Icon } from "nsh-icon";
import { TrendingDown, TrendingUp } from "nsh-icon-lucide";
import { directionOf } from "../format";

/**
 * Signed numeric change with a direction arrow. Red means up / green means
 * down (Chinese market convention) and the sign is always rendered, so colour
 * is never the only carrier of meaning.
 */
export function SignedNumber(props: {
  value: number | null | undefined;
  percent?: boolean;
  size?: "sm" | "lg";
  digits?: number;
}) {
  const digits = () => props.digits ?? 2;
  const value = () => props.value ?? 0;
  const direction = () => directionOf(props.value);
  const color = () =>
    direction() === "up"
      ? "text-up"
      : direction() === "down"
        ? "text-down"
        : "text-flat";
  const tint = () =>
    direction() === "up"
      ? "bg-up-soft"
      : direction() === "down"
        ? "bg-down-soft"
        : "bg-flat-soft";
  const icon = () => (direction() === "up" ? TrendingUp : TrendingDown);
  const formatted = () => {
    if (props.value === null || props.value === undefined || !Number.isFinite(props.value)) return "—";
    const sign = value() > 0 ? "+" : value() < 0 ? "-" : "";
    const text = Math.abs(value()).toFixed(digits());
    return props.percent ? `${sign}${text}%` : `${sign}${text}`;
  };
  const size = () => (props.size === "lg" ? "px-2 py-1" : "px-1.5 py-0.5");
  if (props.value === null || props.value === undefined || !Number.isFinite(props.value)) {
    return <Text class="font-mono text-sm tabular-nums text-foreground">—</Text>;
  }
  return (
    <View class={`flex-row items-center gap-1 rounded-(--radius-sm) ${tint()} ${size()}`}>
      <If when={direction() !== "flat"}>
        <Icon icon={icon()} size={props.size === "lg" ? 16 : 13} class={color()} />
      </If>
      <Text
        class={`${color()} font-mono ${props.size === "lg" ? "text-base" : "text-xs"} font-medium tabular-nums`}
      >
        {formatted()}
      </Text>
    </View>
  );
}
