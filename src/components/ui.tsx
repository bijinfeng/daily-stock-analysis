import { Text } from "nsh";
import {
  Button as NshButton,
  Input as NshInput,
  NumberInput as NshNumberInput,
  Select as NshSelect,
  Switch as NshSwitch,
  TabsTrigger as NshTabsTrigger,
  Textarea as NshTextarea,
  ToggleGroupItem as NshToggleGroupItem,
  type ButtonProps,
  type InputProps,
  type NumberInputProps,
  type SelectProps,
  type SwitchProps,
  type TabsTriggerProps,
  type TextareaProps,
  type ToggleGroupItemProps,
} from "nsh-ui";

// The library's controls rely on a native ring that is not visible on the web
// build; add an explicit focus-visible outline on top of their own styles.
const FOCUS_RING = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring";
const FIELD_RING =
  "outline-1 -outline-offset-1 outline-input focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring focus-within:outline-2 focus-within:outline-offset-2 focus-within:outline-ring";

// Single-line controls take their height from `control-height` / `h-11`. The
// theme zeroes `input-border-width` so Input/NumberInput roots and inner
// fields are both 44px; FIELD_RING draws a 1px inset outline at rest for a
// clear edge in both themes, with the 2px focus ring replacing it on focus.

// Single-line form controls share one height so inputs, selects, number
// fields and default buttons line up in the same row.
export const CONTROL_H = "h-11";

export function Button(props: ButtonProps) {
  const height = !props.size || props.size === "md" ? CONTROL_H : "";
  return <NshButton {...props} class={`${FOCUS_RING} ${height} ${props.class ?? ""}`} />;
}

export function ToggleGroupItem(props: ToggleGroupItemProps) {
  return <NshToggleGroupItem {...props} class={`${FOCUS_RING} ${props.class ?? ""}`} />;
}

export function Input(props: InputProps) {
  const height = !props.size || props.size === "md" ? CONTROL_H : "";
  return <NshInput {...props} class={`${FIELD_RING} ${height} ${props.class ?? ""}`} />;
}

export function Textarea(props: TextareaProps) {
  return <NshTextarea {...props} class={`${FIELD_RING} ${props.class ?? ""}`} />;
}

export function NumberInput(props: NumberInputProps) {
  return (
    <NshNumberInput
      {...props}
      class={`${FIELD_RING} ${CONTROL_H} w-full min-w-0 ${props.class ?? ""}`}
      inputClass={`min-w-0 ${props.inputClass ?? ""}`}
    />
  );
}

export function Select(props: SelectProps) {
  const height = !props.size || props.size === "md" ? CONTROL_H : "";
  return (
    <NshSelect
      {...props}
      class={props.class ? `min-w-0 ${props.class}` : "w-full min-w-0"}
      placeholder={props.placeholder ?? "请选择"}
      searchPlaceholder={props.searchPlaceholder ?? "搜索"}
      empty={props.empty ?? <Text class="text-xs text-muted-foreground">没有匹配项</Text>}
      triggerClass={`${FIELD_RING} ${height} ${props.triggerClass ?? ""}`}
      contentStyle={{ maxWidth: 360, maxHeight: 300, ...(typeof props.contentStyle === "object" && props.contentStyle && !Array.isArray(props.contentStyle) ? props.contentStyle : {}) }}
    />
  );
}

export function Switch(props: SwitchProps) {
  return <NshSwitch {...props} class={`${FOCUS_RING} ${props.class ?? ""}`} />;
}

export function TabsTrigger(props: TabsTriggerProps & { selected?: boolean }) {
  return (
    <Text class={props.selected ? "text-foreground" : "text-muted-foreground"}>
      <NshTabsTrigger {...props} class={`${FOCUS_RING} ${props.class ?? ""}`} />
    </Text>
  );
}
