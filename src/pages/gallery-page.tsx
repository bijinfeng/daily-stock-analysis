import { Scroll, Text, View, signal } from "nsh";
import { Icon } from "nsh-icon";
import {
  Bell,
  Check,
  Copy,
  Ellipsis,
  Info,
  Plus,
  RefreshCw,
  Search,
  Settings,
  Sparkles,
  Trash2,
} from "nsh-icon-lucide";
import {
  Alert,
  AlertDescription,
  AlertTitle,
  Badge,
  Checkbox,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  DropdownMenu,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  Field,
  FieldDescription,
  FieldError,
  FieldLabel,
  Input,
  NumberInput,
  Popover,
  PopoverDescription,
  PopoverHeader,
  PopoverTitle,
  Progress,
  RadioGroup,
  RadioGroupItem,
  Select,
  Sheet,
  SheetClose,
  SheetContent,
  SheetDescription,
  SheetFooter,
  SheetHeader,
  SheetTitle,
  Skeleton,
  Slider,
  Switch,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
  Textarea,
  Tooltip,
  toast,
  type SelectItem,
} from "nsh-ui";
import { Button } from "../components/ui";
import {
  DisabledAlert,
  EmptyState,
  ErrorAlert,
  LoadingCard,
  MetricCell,
  PageHeader,
  SectionHeading,
  SignedNumber,
  StatTile,
} from "../components";
import { fmtPrice } from "../format";

const TOKENS: { name: string; cls: string; note: string }[] = [
  { name: "background", cls: "bg-background", note: "窗口与页面底色" },
  { name: "card", cls: "bg-card", note: "重复内容表面" },
  { name: "muted", cls: "bg-muted", note: "次级表面" },
  { name: "primary", cls: "bg-primary", note: "主操作与品牌强调" },
  { name: "secondary", cls: "bg-secondary", note: "次要操作" },
  { name: "accent", cls: "bg-accent", note: "悬停与选中" },
  { name: "destructive", cls: "bg-destructive", note: "删除与失败" },
  { name: "success", cls: "bg-success", note: "系统正常状态" },
  { name: "warning", cls: "bg-warning", note: "需注意的提示" },
  { name: "info", cls: "bg-info", note: "提示信息" },
  { name: "up", cls: "bg-up", note: "上涨（红）" },
  { name: "down", cls: "bg-down", note: "下跌（绿）" },
  { name: "flat", cls: "bg-flat", note: "平盘" },
  { name: "border", cls: "bg-border", note: "结构与分割线" },
];

const SELECT_ITEMS: SelectItem[] = [
  { value: "fifo", title: "FIFO 先进先出" },
  { value: "avg", title: "加权平均" },
];

// ---------------------------------------------------------------------------
// Foundations tab
// ---------------------------------------------------------------------------

function FoundationsTab() {
  return (
    <View class="gap-4">
      <SectionHeading title="语义 token" meta="theme.json" />
      <View class="flex-row flex-wrap gap-2">
        <Each of={TOKENS} key={(item) => item.name}>
          {(item) => (
            <View class="min-w-[176px] flex-1 flex-row items-center gap-2 rounded-(--radius-md) border border-border bg-card px-3 py-2">
              <View class={`size-8 flex-none rounded-(--radius-sm) border border-border ${item().cls}`} />
              <View class="min-w-0 flex-1 gap-0">
                <Text class="font-mono text-xs text-foreground">{item().name}</Text>
                <Text class="truncate text-xs text-muted-foreground">{item().note}</Text>
              </View>
            </View>
          )}
        </Each>
      </View>

      <SectionHeading title="按钮" meta="Button" />
      <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-3">
        <View class="flex-row flex-wrap items-center gap-2">
          <Button onPress={() => toast("主要操作", { kind: "success" })}>
            <Text class="text-sm text-current">主要操作</Text>
          </Button>
          <Button variant="secondary" onPress={() => {}}>
            <Text class="text-sm text-current">次要操作</Text>
          </Button>
          <Button variant="outline" onPress={() => {}}>
            <Text class="text-sm text-current">描边按钮</Text>
          </Button>
          <Button variant="ghost" onPress={() => {}}>
            <Text class="text-sm text-current">幽灵按钮</Text>
          </Button>
          <Button variant="destructive" onPress={() => {}}>
            <Text class="text-sm text-current">删除</Text>
          </Button>
          <Button variant="link" onPress={() => {}}>
            <Text class="text-sm text-current">链接按钮</Text>
          </Button>
        </View>
        <View class="flex-row flex-wrap items-center gap-2">
          <Button size="xs" onPress={() => {}}>
            <Text class="text-xs text-current">超小 xs</Text>
          </Button>
          <Button size="sm" onPress={() => {}}>
            <Text class="text-xs text-current">紧凑 sm</Text>
          </Button>
          <Button size="md" onPress={() => {}}>
            <Text class="text-sm text-current">默认 md</Text>
          </Button>
          <Button size="lg" onPress={() => {}}>
            <Text class="text-base text-current">触屏 lg</Text>
          </Button>
          <Button loading onPress={() => {}}>
            <Text class="text-sm text-current">提交中</Text>
          </Button>
          <Button disabled onPress={() => {}}>
            <Text class="text-sm text-current">已禁用</Text>
          </Button>
          <Button variant="outline" invalid onPress={() => {}}>
            <Text class="text-sm text-current">校验失败</Text>
          </Button>
        </View>
        <View class="flex-row flex-wrap items-center gap-2">
          <Button variant="outline" onPress={() => {}} accessibilityLabel="搜索示例">
            <Icon icon={Search} size={16} class="text-current" />
            <Text class="text-sm text-current">带图标</Text>
          </Button>
          <Button variant="ghost" iconOnly accessibilityLabel="更多操作" tooltip={<Tooltip>更多操作</Tooltip>} onPress={() => {}}>
            <Icon icon={Ellipsis} size={16} class="text-current" />
          </Button>
          <Button variant="ghost" iconOnly accessibilityLabel="刷新示例" tooltip={<Tooltip>刷新</Tooltip>} loading onPress={() => {}}>
            <Icon icon={RefreshCw} size={16} class="text-current" />
          </Button>
          <Button variant="outline" iconOnly disabled accessibilityLabel="禁用图标按钮" onPress={() => {}}>
            <Icon icon={Trash2} size={16} class="text-current" />
          </Button>
        </View>
      </View>

      <SectionHeading title="徽章与状态" meta="Badge" />
      <View class="flex-row flex-wrap items-center gap-2 rounded-(--radius-md) border border-border bg-card p-3">
        <Badge>默认</Badge>
        <Badge variant="secondary">次要</Badge>
        <Badge variant="outline">描边</Badge>
        <Badge variant="success" presentation="dot">正常</Badge>
        <Badge variant="warning" presentation="dot">预警</Badge>
        <Badge variant="destructive" presentation="dot">异常</Badge>
        <Badge variant="info" presentation="dot">提示</Badge>
      </View>

      <SectionHeading title="涨跌与数值" meta="红涨绿跌 + 符号" />
      <View class="flex-row flex-wrap items-center gap-4 rounded-(--radius-md) border border-border bg-card p-3">
        <View class="gap-1">
          <Text class="text-xs text-muted-foreground">上涨</Text>
          <SignedNumber value={12.34} percent={true} size="lg" />
        </View>
        <View class="gap-1">
          <Text class="text-xs text-muted-foreground">下跌</Text>
          <SignedNumber value={-5.67} percent={true} size="lg" />
        </View>
        <View class="gap-1">
          <Text class="text-xs text-muted-foreground">平盘</Text>
          <SignedNumber value={0} percent={true} size="lg" />
        </View>
        <View class="gap-1">
          <Text class="text-xs text-muted-foreground">金额</Text>
          <SignedNumber value={12800} size="lg" />
        </View>
        <Text class="text-xs text-muted-foreground">颜色、正负号与箭头同时表达方向，颜色不是唯一信号。</Text>
      </View>
    </View>
  );
}

// ---------------------------------------------------------------------------
// Forms tab
// ---------------------------------------------------------------------------

function FormsTab() {
  const code = signal("600519");
  const notes = signal("");
  const method = signal("fifo");
  const count = signal<number | null>(20);
  const checked = signal(true);
  const enabled = signal(true);
  const radio = signal("balanced");
  const threshold = signal(45);

  const sliderValue = () => {
    const value = threshold();
    return typeof value === "number" ? value : 0;
  };

  return (
    <View class="gap-4">
      <SectionHeading title="输入控件" meta="Field + Input / Select / NumberInput" />
      <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-3">
        <View class="flex-row flex-wrap items-start gap-3">
          <Field class="w-[180px] flex-none">
            <FieldLabel><Text>股票代码</Text></FieldLabel>
            <Input
              value={code()}
              onChange={({ value }) => code.set(value)}
              placeholder="例如 600519"
              accessibilityLabel="示例股票代码"
            />
            <FieldDescription>支持 A 股、港股与美股代码。</FieldDescription>
          </Field>
          <Field class="w-[180px] flex-none">
            <FieldLabel><Text>已禁用</Text></FieldLabel>
            <Input value="不可编辑" disabled={true} accessibilityLabel="示例禁用输入" />
            <FieldDescription>禁用状态保持可读对比度。</FieldDescription>
          </Field>
          <Field class="w-[180px] flex-none" invalid={true}>
            <FieldLabel><Text>校验失败</Text></FieldLabel>
            <Input value="6005" invalid={true} onChange={() => {}} accessibilityLabel="示例错误输入" />
            <FieldError>请输入 6 位股票代码</FieldError>
          </Field>
          <Field class="w-[180px] flex-none">
            <FieldLabel><Text>成本法</Text></FieldLabel>
            <Select
              items={SELECT_ITEMS}
              value={method()}
              onChange={({ value }) => { if (value) method.set(value); }}
              accessibilityLabel="示例成本法"
            />
            <FieldDescription>FIFO 与加权平均可切换。</FieldDescription>
          </Field>
          <Field class="w-[150px] flex-none">
            <FieldLabel><Text>处理上限</Text></FieldLabel>
            <NumberInput
              value={count()}
              onChange={({ value }) => count.set(value)}
              min={1}
              max={100}
              step={1}
              accessibilityLabel="示例数字输入"
            />
            <FieldDescription>带步进按钮的数字输入。</FieldDescription>
          </Field>
        </View>
        <Field>
          <FieldLabel><Text>备注</Text></FieldLabel>
          <Textarea
            value={notes()}
            onChange={({ value }) => notes.set(value)}
            placeholder="多行文本输入，用于策略说明或导入备注"
            accessibilityLabel="示例多行文本"
            size="sm"
          />
        </Field>
      </View>

      <SectionHeading title="选择控件" meta="Checkbox / Switch / RadioGroup" />
      <View class="flex-row flex-wrap items-center gap-x-6 gap-y-3 rounded-(--radius-md) border border-border bg-card p-3">
        <Checkbox
          checked={checked()}
          onChange={({ checked: next }) => checked.set(next)}
          accessibilityLabel="示例复选框"
        >
          <Text class="text-sm text-foreground">接收收盘后通知</Text>
        </Checkbox>
        <Checkbox checked={false} indeterminate={true} onChange={() => {}} accessibilityLabel="示例部分选中">
          <Text class="text-sm text-foreground">部分选中</Text>
        </Checkbox>
        <Checkbox checked={false} disabled={true} onChange={() => {}} accessibilityLabel="示例禁用复选框">
          <Text class="text-sm text-foreground">已禁用</Text>
        </Checkbox>
        <Switch
          checked={enabled()}
          onChange={({ checked: next }) => enabled.set(next)}
          accessibilityLabel="示例开关"
        >
          <Text class="text-sm text-foreground">启用风险覆盖</Text>
        </Switch>
        <View class="min-w-[180px] gap-1">
          <Text class="text-xs text-muted-foreground">风险偏好</Text>
          <RadioGroup value={radio()} onChange={({ value }) => radio.set(value)} accessibilityLabel="示例单选">
            <RadioGroupItem value="defensive">稳健</RadioGroupItem>
            <RadioGroupItem value="balanced">均衡</RadioGroupItem>
            <RadioGroupItem value="aggressive">进取</RadioGroupItem>
          </RadioGroup>
        </View>
      </View>

      <SectionHeading title="滑块" meta="Slider" />
      <View class="gap-2 rounded-(--radius-md) border border-border bg-card p-3">
        <View class="flex-row items-center justify-between gap-2">
          <Text class="text-sm text-foreground">单只股票集中度上限</Text>
          <Text class="font-mono text-sm tabular-nums text-foreground">{sliderValue()}%</Text>
        </View>
        <Slider
          value={threshold()}
          min={0}
          max={100}
          step={5}
          onChange={({ value }) => threshold.set(typeof value === "number" ? value : 0)}
          accessibilityLabel="示例滑块"
        />
        <Text class="text-xs text-muted-foreground">滑块支持鼠标拖动与方向键微调。</Text>
      </View>
    </View>
  );
}

// ---------------------------------------------------------------------------
// Data and feedback tab
// ---------------------------------------------------------------------------

function DataFeedbackTab() {
  return (
    <View class="gap-4">
      <SectionHeading title="提示条" meta="Alert" />
      <View class="gap-2">
        <Alert variant="info" icon="info" role="none">
          <AlertTitle>数据源已切换</AlertTitle>
          <AlertDescription>腾讯行情超时，已按回退顺序切换到 Tushare。</AlertDescription>
        </Alert>
        <Alert variant="success" icon="check" role="none">
          <AlertTitle>回测完成</AlertTitle>
          <AlertDescription>共处理 148 条归档建议，136 条完成评估。</AlertDescription>
        </Alert>
        <Alert variant="warning" icon="info" role="none">
          <AlertTitle>汇率数据可能过期</AlertTitle>
          <AlertDescription>港股与美股持仓按最近一次缓存汇率折算。</AlertDescription>
        </Alert>
        <Alert variant="destructive" icon="info">
          <AlertTitle>无法加载持仓快照</AlertTitle>
          <AlertDescription>组合插件未启用或数据库暂时不可写。</AlertDescription>
        </Alert>
      </View>

      <SectionHeading title="进度与骨架" meta="Progress / Skeleton" />
      <View class="flex-row flex-wrap gap-3">
        <View class="min-w-[260px] flex-1 gap-2 rounded-(--radius-md) border border-border bg-card p-3">
          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-sm text-foreground">回测任务进度</Text>
            <Text class="font-mono text-xs tabular-nums text-muted-foreground">64%</Text>
          </View>
          <Progress value={64} accessibilityLabel="回测任务进度 64%" trackClass="h-1.5" />
          <Progress indeterminate={true} accessibilityLabel="正在同步行情" trackClass="h-1.5" />
        </View>
        <View class="min-w-[260px] flex-1 gap-2 rounded-(--radius-md) border border-border bg-card p-3">
          <Skeleton class="h-5 w-32" />
          <Skeleton class="h-4 w-full" />
          <Skeleton class="h-4 w-2/3" />
          <LoadingCard rows={2} label="正在加载示例列表" />
        </View>
      </View>

      <SectionHeading title="状态组合" meta="src/components" />
      <View class="gap-2">
        <ErrorAlert
          title="无法加载行情数据"
          error={new Error("上游数据源 12 秒内未响应")}
          onRetry={() => toast("已触发重试", { kind: "info" })}
        />
        <DisabledAlert title="智能选股不可用" onRetry={() => toast("已触发重试", { kind: "info" })} />
        <EmptyState
          icon={Sparkles}
          title="还没有分析记录"
          description="录入股票代码或从自选列表选择标的，开始第一次分析。"
          action={
            <Button variant="outline" size="sm" onPress={() => toast("已创建示例任务", { kind: "success" })}>
              <Icon icon={Plus} size={14} class="text-current" />
              <Text class="text-sm text-current">示例操作</Text>
            </Button>
          }
        />
      </View>

      <SectionHeading title="指标与表格" meta="StatTile / MetricCell / Table" />
      <View class="flex-row flex-wrap gap-3">
        <StatTile label="总权益" value="76.62万" hint="现金 8.66万" icon={Sparkles} />
        <StatTile label="今日涨跌" signed={1.86} percent={true} hint="相对昨收" icon={Bell} />
        <StatTile label="最大回撤" value="9.83%" hint="窗口内峰值回撤" icon={Info} tone="warning" />
        <View class="min-w-[240px] flex-1 justify-center gap-2 rounded-(--radius-md) border border-border bg-card px-3 py-3">
          <View class="flex-row flex-wrap gap-3">
            <MetricCell label="账单周期" value="2026-12" />
            <MetricCell label="样本数" value="148" />
            <MetricCell label="命中率" value="68.4%" />
          </View>
        </View>
      </View>
      <View class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
        <Table size="sm" accessibilityLabel="组件画廊示例表格">
          <TableHeader>
            <TableRow>
              <TableHead class="w-[120px] flex-none px-3">代码</TableHead>
              <TableHead class="w-[140px] flex-none px-2">名称</TableHead>
              <TableHead class="w-[110px] flex-none items-end px-2">现价</TableHead>
              <TableHead class="w-[110px] flex-none items-end px-2">涨跌幅</TableHead>
              <TableHead class="w-[96px] flex-none px-2">状态</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            <Each
              of={[
                { code: "600519", name: "贵州茅台", price: 1728, change: 1.26, tone: "success" as const, status: "已估值" },
                { code: "000001", name: "平安银行", price: 11.4, change: -2.15, tone: "warning" as const, status: "估值过期" },
                { code: "AAPL", name: "苹果", price: 232.4, change: 0, tone: "destructive" as const, status: "无价格" },
              ]}
              key={(row) => row.code}
            >
              {(row) => (
                <TableRow>
                  <TableCell class="w-[120px] flex-none px-3">
                    <Text class="font-mono text-xs text-muted-foreground">{row().code}</Text>
                  </TableCell>
                  <TableCell class="w-[140px] flex-none px-2">
                    <Text class="truncate text-sm font-medium text-foreground">{row().name}</Text>
                  </TableCell>
                  <TableCell class="w-[110px] flex-none items-end px-2">
                    <Text class="font-mono text-sm tabular-nums text-foreground">{fmtPrice(row().price)}</Text>
                  </TableCell>
                  <TableCell class="w-[110px] flex-none items-end px-2">
                    <SignedNumber value={row().change} percent={true} size="sm" />
                  </TableCell>
                  <TableCell class="w-[96px] flex-none px-2">
                    <Badge variant={row().tone}>{row().status}</Badge>
                  </TableCell>
                </TableRow>
              )}
            </Each>
          </TableBody>
        </Table>
      </View>
    </View>
  );
}

// ---------------------------------------------------------------------------
// Overlays tab
// ---------------------------------------------------------------------------

function OverlaysTab() {
  const dialogOpen = signal(false);
  const sheetOpen = signal(false);
  const note = signal("");

  return (
    <View class="gap-4">
      <SectionHeading title="浮层与菜单" meta="键盘可达：Tab / Enter / Escape" />
      <View class="flex-row flex-wrap items-center gap-2 rounded-(--radius-md) border border-border bg-card p-3">
        <Button variant="outline" onPress={() => dialogOpen.set(true)} accessibilityLabel="打开对话框">
          <Text class="text-sm text-current">打开对话框</Text>
        </Button>
        <Sheet
          open={sheetOpen()}
          onOpenChange={({ open }) => sheetOpen.set(open)}
          trigger={
            <Button variant="outline" accessibilityLabel="打开左侧面板">
              <Text class="text-sm text-current">打开左侧面板</Text>
            </Button>
          }
        >
          <SheetContent side="left" class="w-80">
            <SheetHeader>
              <SheetTitle>左侧面板</SheetTitle>
              <SheetDescription>用于筛选、详情或移动端导航的抽屉。</SheetDescription>
            </SheetHeader>
            <View class="flex-1 gap-2 py-2">
              <Text class="text-sm text-foreground">面板内容</Text>
              <Text class="text-xs leading-5 text-muted-foreground">
                按 Escape 或在面板外按下即可关闭，关闭后焦点会回到触发按钮。
              </Text>
            </View>
            <SheetFooter>
              <SheetClose class="w-full">关闭面板</SheetClose>
            </SheetFooter>
          </SheetContent>
        </Sheet>

        <DropdownMenu
          trigger={
            <Button variant="outline" accessibilityLabel="打开操作菜单">
              <Text class="text-sm text-current">操作菜单</Text>
            </Button>
          }
        >
          <DropdownMenuLabel>组合操作</DropdownMenuLabel>
          <DropdownMenuItem icon="check" onSelect={() => toast("已选择：刷新估值", { kind: "success" })}>
            <Text class="text-sm text-current">刷新估值</Text>
          </DropdownMenuItem>
          <DropdownMenuItem icon="copy" onSelect={() => toast("已选择：复制报告", { kind: "info" })}>
            <Text class="text-sm text-current">复制报告</Text>
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          <DropdownMenuItem variant="destructive" icon="trash-2" onSelect={() => toast("已选择：删除记录", { kind: "warning" })}>
            <Text class="text-sm text-current">删除记录</Text>
          </DropdownMenuItem>
        </DropdownMenu>

        <Popover
          trigger={
            <Button variant="outline" accessibilityLabel="打开气泡卡片">
              <Text class="text-sm text-current">气泡卡片</Text>
            </Button>
          }
        >
          <PopoverHeader>
            <PopoverTitle>风险提示</PopoverTitle>
            <PopoverDescription>组合中单只股票占比超过 35% 的阈值。</PopoverDescription>
          </PopoverHeader>
          <MetricCell label="当前占比" value="45.11%" tone="destructive" />
        </Popover>

        <Button
          variant="ghost"
          iconOnly
          accessibilityLabel="复制示例"
          tooltip={<Tooltip>复制示例</Tooltip>}
          onPress={() => toast("已复制示例", { kind: "success" })}
        >
          <Icon icon={Copy} size={16} class="text-current" />
        </Button>
        <Button variant="outline" onPress={() => toast("示例提示已送达", { kind: "success", description: "轻提示会自动消失。" })} accessibilityLabel="触发轻提示">
          <Icon icon={Bell} size={16} class="text-current" />
          <Text class="text-sm text-current">触发轻提示</Text>
        </Button>
      </View>

      <SectionHeading title="状态与图标" meta="nsh-icon-lucide" />
      <View class="flex-row flex-wrap items-center gap-4 rounded-(--radius-md) border border-border bg-card p-3">
        <View class="flex-row items-center gap-2">
          <Icon icon={Check} size={16} class="text-success" />
          <Text class="text-xs text-muted-foreground">成功</Text>
        </View>
        <View class="flex-row items-center gap-2">
          <Icon icon={Info} size={16} class="text-info" />
          <Text class="text-xs text-muted-foreground">提示</Text>
        </View>
        <View class="flex-row items-center gap-2">
          <Icon icon={Settings} size={16} class="text-muted-foreground" />
          <Text class="text-xs text-muted-foreground">设置</Text>
        </View>
        <View class="flex-row items-center gap-2">
          <Icon icon={Trash2} size={16} class="text-destructive" />
          <Text class="text-xs text-muted-foreground">删除</Text>
        </View>
        <Text class="text-xs text-muted-foreground">图标统一来自 nsh-icon-lucide，独立图标按钮均带可访问名称。</Text>
      </View>

      <Dialog open={dialogOpen()} onOpenChange={({ open }) => dialogOpen.set(open)}>
        <DialogContent class="sm:max-w-[460px]">
          <DialogHeader>
            <DialogTitle>对话框示例</DialogTitle>
            <DialogDescription>模态确认或简短表单使用 Dialog，关闭后焦点回到触发按钮。</DialogDescription>
          </DialogHeader>
          <View class="gap-3 py-2">
            <Field>
              <FieldLabel><Text>备注</Text></FieldLabel>
              <Input
                value={note()}
                onChange={({ value }) => note.set(value)}
                placeholder="输入一段备注"
                accessibilityLabel="对话框备注"
              />
              <FieldDescription>按 Tab 可在输入框与按钮间移动焦点。</FieldDescription>
            </Field>
          </View>
          <DialogFooter>
            <Button variant="outline" onPress={() => dialogOpen.set(false)} accessibilityLabel="取消对话框">
              <Text class="text-sm text-current">取消</Text>
            </Button>
            <Button
              onPress={() => {
                dialogOpen.set(false);
                toast("对话框已确认", { kind: "success" });
              }}
              accessibilityLabel="确认对话框"
            >
              <Text class="text-sm text-current">确认</Text>
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </View>
  );
}

// ---------------------------------------------------------------------------
// Page
// ---------------------------------------------------------------------------

export function GalleryPage() {
  const tab = signal("foundations");
  return (
    <Scroll class="flex-1 min-h-0" contentClass="gap-4 p-4 md:p-6">
      <PageHeader
        title="组件画廊"
        description="内部开发用：nsh-ui 语义 token、控件状态与共享组合的验收页面，不面向终端用户。"
        badge={<Badge variant="secondary">开发</Badge>}
      />
      <Tabs value={tab()} onChange={({ value }) => tab.set(value)} class="min-h-0">
        <TabsList variant="line" size="sm" accessibilityLabel="画廊视图">
          <TabsTrigger value="foundations">基础</TabsTrigger>
          <TabsTrigger value="forms">表单</TabsTrigger>
          <TabsTrigger value="data">数据与反馈</TabsTrigger>
          <TabsTrigger value="overlays">弹层</TabsTrigger>
        </TabsList>
        <TabsContent value="foundations" class="min-w-0 pt-3">
          <FoundationsTab />
        </TabsContent>
        <TabsContent value="forms" class="min-w-0 pt-3">
          <FormsTab />
        </TabsContent>
        <TabsContent value="data" class="min-w-0 pt-3">
          <DataFeedbackTab />
        </TabsContent>
        <TabsContent value="overlays" class="min-w-0 pt-3">
          <OverlaysTab />
        </TabsContent>
      </Tabs>
    </Scroll>
  );
}
