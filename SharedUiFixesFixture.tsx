import { Text, View, mount, signal } from "nsh";
import { Sheet, SheetContent, SheetHeader, SheetTitle, Tabs, TabsList, TabsContent } from "nsh-ui";
import { Button, TabsTrigger } from "./src/components/ui";

function App() {
  const tab = signal("one");
  const expanded = signal(false);
  return (
    <View class="gap-3 p-4 bg-background">
      <Tabs value={tab()} onChange={({ value }) => tab.set(value)}>
        <TabsList accessibilityLabel="共享标签" variant="line">
          <TabsTrigger value="one" selected={tab() === "one"}>第一项</TabsTrigger>
          <TabsTrigger value="two" selected={tab() === "two"}>第二项</TabsTrigger>
        </TabsList>
        <TabsContent value="one"><Text class="text-foreground">面板一</Text></TabsContent>
        <TabsContent value="two"><Text class="text-foreground">面板二</Text></TabsContent>
      </Tabs>
      <Button expandable expanded={expanded()} onPress={() => expanded.set(!expanded())} accessibilityLabel="展开数据源明细">
        {expanded() ? "收起明细" : "展开明细"}
      </Button>
      <If when={expanded()}><Text class="text-foreground">数据源明细</Text></If>
      <Button variant="destructive" accessibilityLabel="启用危险操作">启用危险操作</Button>
      <Button variant="destructive" disabled accessibilityLabel="禁用危险操作">禁用危险操作</Button>
      <Sheet trigger={<Button accessibilityLabel="打开共享导航">打开导航</Button>}>
        <SheetContent side="left" overlayClass="bg-overlay" closeButton={false}>
          <SheetHeader><SheetTitle>共享导航</SheetTitle></SheetHeader>
          <Text>导航内容</Text>
        </SheetContent>
      </Sheet>
    </View>
  );
}

mount(App);
