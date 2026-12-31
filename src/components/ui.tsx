import { Text, platform, split } from "nsh";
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

// The theme owns control geometry. FIELD_RING draws a 1px inset outline at
// rest for a clear edge in both themes, with the 2px focus ring replacing it
// on focus. Keeping the size policy in tokens preserves the touch override.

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
  const touch = platform.idiom === "phone" || platform.idiom === "pad";
  const stepTarget = touch ? "min-w-(--touch-target) min-h-(--touch-target)" : "";
  return (
    <NshNumberInput
      {...props}
      class={`${FIELD_RING} w-full min-w-0 ${props.class ?? ""}`}
      inputClass={`min-w-0 ${props.inputClass ?? ""}`}
      controlsRight={touch ? false : props.controlsRight}
      decrementButtonClass={`${stepTarget} ${props.decrementButtonClass ?? ""}`}
      incrementButtonClass={`${stepTarget} ${props.incrementButtonClass ?? ""}`}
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
      triggerClass={`${FIELD_RING} ${props.triggerClass ?? ""}`}
      contentStyle={{ maxHeight: 300, ...(typeof props.contentStyle === "object" && props.contentStyle && !Array.isArray(props.contentStyle) ? props.contentStyle : {}) }}
    />
  );
}

export function Switch(props: SwitchProps) {
  return <NshSwitch {...props} class={`${FOCUS_RING} ${props.class ?? ""}`} />;
}

export function TabsTrigger(props: TabsTriggerProps & { selected?: boolean }) {
  const [appearance, tabsProps] = split(props, ["selected", "labelClass"]);
  return (
    <NshTabsTrigger
      {...tabsProps}
      labelClass={`${appearance.selected ? "text-foreground" : "text-muted-foreground"} ${appearance.labelClass ?? ""}`}
      class={`${FOCUS_RING} ${props.class ?? ""}`}
    />
  );
}
