import { Text, View, mount, signal, type JSX, type ViewProps } from "nsh";
import { Button, Input, NumberInput, Select } from "./src/components/ui";

type RenderControl = (onLayout: NonNullable<ViewProps["onLayout"]>) => JSX.Element;

function Measured(props: { label: string; render: RenderControl }) {
  const height = signal<number | null>(null);
  return (
    <View class="gap-1">
      {props.render(({ bounds }) => height.set(bounds.size.height))}
      <Text>{`${props.label}:${height() ?? "pending"}`}</Text>
    </View>
  );
}

function App() {
  const selectValue = signal("one");
  const numberValue = signal<number | null>(1);
  return (
    <View class="gap-3 p-4">
      <Measured label="button-md" render={(onLayout) => <Button onLayout={onLayout}>默认按钮</Button>} />
      <Measured label="button-sm" render={(onLayout) => <Button size="sm" onLayout={onLayout}>小按钮</Button>} />
      <Measured label="button-xs" render={(onLayout) => <Button size="xs" onLayout={onLayout}>超小按钮</Button>} />
      <Measured label="input-md" render={(onLayout) => <Input value="输入" onLayout={onLayout} accessibilityLabel="测量输入" />} />
      <Measured
        label="select-md"
        render={(onLayout) => (
          <Select
            items={[{ value: "one", title: "一" }]}
            value={selectValue()}
            onChange={({ value }) => value && selectValue.set(value)}
            onLayout={onLayout}
            accessibilityLabel="测量选择"
          />
        )}
      />
      <Measured
        label="numberinput-md"
        render={(onLayout) => (
          <NumberInput
            value={numberValue()}
            onChange={({ value }) => numberValue.set(value)}
            onLayout={onLayout}
            accessibilityLabel="测量数字输入"
          />
        )}
      />
    </View>
  );
}

mount(App);
