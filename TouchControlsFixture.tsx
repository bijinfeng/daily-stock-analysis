import { Text, View, host, inputModality, mount, platform, signal } from "nsh";
import { Button, Input, NumberInput, Select } from "./src/components/ui";

// Isolated synthetic data only. Tests run the engine's platform simulation,
// not UIKit/Android views or a physical touchscreen.
function App() {
  const requested = host.params.size;
  const size = requested === "xs" || requested === "sm" || requested === "md" ? requested : undefined;
  const presses = signal(0);
  const misses = signal(0);
  const focus = signal("none");
  const blurs = signal(0);
  const value = signal("seed");
  const number = signal<number | null>(1);
  const selected = signal("one");
  const expanded = signal(false);
  return (
    <View testID="surface" class="flex-1 p-16 gap-8 bg-background">
      <View testID="miss-sentinel" class="absolute inset-0" onPress={() => misses.update((v) => v + 1)} />
      <Text>{`platform:${platform.os}:${platform.idiom}:${platform.desktop}`}</Text>
      <Button testID="button" size={size} onPress={() => presses.update((v) => v + 1)}>Touch action</Button>
      <Input testID="input" size={size} accessibilityLabel="Touch text" value={value()} onChange={({ value: next }) => value.set(next)} onFocus={() => focus.set("input")} onBlur={() => { focus.set("none"); blurs.update((v) => v + 1); }} />
      <Select testID="select" triggerTestID="select-trigger" size={size} accessibilityLabel="Touch choice" items={[{ value: "one", title: "Option one" }, { value: "two", title: "Option two" }]} value={selected()} onChange={({ value: next }) => next && selected.set(next)} onOpenChange={({ open }) => expanded.set(open)} />
      <NumberInput testID="number" size={size} accessibilityLabel="Touch number" value={number()} onChange={({ value: next }) => number.set(next)} onFocus={() => focus.set("number")} onBlur={() => { focus.set("none"); blurs.update((v) => v + 1); }} />
      <Text>{`presses:${presses()}`}</Text>
      <Text>{`misses:${misses()}`}</Text>
      <Text>{`focus:${focus()}`}</Text>
      <Text>{`blurs:${blurs()}`}</Text>
      <Text>{`selected:${selected()}`}</Text>
      <Text>{`expanded:${expanded()}`}</Text>
      <Text>{`modality:${inputModality()}`}</Text>
      <View testID="coordinate-probe" style={{ pointerEvents: "none" }} class="absolute inset-0" onPress={() => { throw new Error("Coordinate probe must route through hit testing"); }} />
    </View>
  );
}

mount(App);
