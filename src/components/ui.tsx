import {
  Button as NshButton,
  ToggleGroupItem as NshToggleGroupItem,
  type ButtonProps,
  type ToggleGroupItemProps,
} from "nsh-ui";

// The library's controls rely on a native ring that is not visible on the web
// build; add an explicit focus-visible outline on top of their own styles.
const FOCUS_RING = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring";

export function Button(props: ButtonProps) {
  return <NshButton {...props} class={`${FOCUS_RING} ${props.class ?? ""}`} />;
}

export function ToggleGroupItem(props: ToggleGroupItemProps) {
  return <NshToggleGroupItem {...props} class={`${FOCUS_RING} ${props.class ?? ""}`} />;
}
