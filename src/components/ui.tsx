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
  "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring focus-within:outline-2 focus-within:outline-offset-2 focus-within:outline-ring";

export function Button(props: ButtonProps) {
  return <NshButton {...props} class={`${FOCUS_RING} ${props.class ?? ""}`} />;
}

export function ToggleGroupItem(props: ToggleGroupItemProps) {
  return <NshToggleGroupItem {...props} class={`${FOCUS_RING} ${props.class ?? ""}`} />;
}

export function Input(props: InputProps) {
  return <NshInput {...props} class={`${FIELD_RING} ${props.class ?? ""}`} />;
}

export function Textarea(props: TextareaProps) {
  return <NshTextarea {...props} class={`${FIELD_RING} ${props.class ?? ""}`} />;
}

export function NumberInput(props: NumberInputProps) {
  return (
    <NshNumberInput
      {...props}
      class={`${FIELD_RING} w-full min-w-0 ${props.class ?? ""}`}
      inputClass={`min-w-0 ${props.inputClass ?? ""}`}
    />
  );
}

export function Select(props: SelectProps) {
  return (
    <NshSelect
      {...props}
      class={props.class ? `min-w-0 ${props.class}` : "w-full min-w-0"}
      placeholder={props.placeholder ?? "请选择"}
      searchPlaceholder={props.searchPlaceholder ?? "搜索"}
      empty={props.empty ?? <Text class="text-xs text-muted-foreground">没有匹配项</Text>}
      triggerClass={`${FOCUS_RING} ${props.triggerClass ?? ""}`}
      contentStyle={{ maxWidth: 360, maxHeight: 300, ...(typeof props.contentStyle === "object" && props.contentStyle && !Array.isArray(props.contentStyle) ? props.contentStyle : {}) }}
    />
  );
}

export function Switch(props: SwitchProps) {
  return <NshSwitch {...props} class={`${FOCUS_RING} ${props.class ?? ""}`} />;
}

export function TabsTrigger(props: TabsTriggerProps) {
  return <NshTabsTrigger {...props} class={`${FOCUS_RING} ${props.class ?? ""}`} />;
}
