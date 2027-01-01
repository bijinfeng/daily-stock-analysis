import { Scroll, Text, View, resource, signal, type ScrollRef } from "nsh";
import { Icon } from "nsh-icon";
import {
  Briefcase,
  ChevronLeft,
  ChevronRight,
  CircleAlert,
  FileUp,
  Plus,
  RefreshCw,
  ShieldAlert,
  Trash2,
  Wallet,
} from "nsh-icon-lucide";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Badge,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Field,
  FieldDescription,
  FieldError,
  FieldLabel,
  FileUpload,
  FileUploadDropzone,
  FileUploadTitle,
  type FileUploadFiles,
  Tabs,
  TabsContent,
  TabsList,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  Tooltip,
  toast,
  type BadgeVariant,
  type SelectItem,
} from "nsh-ui";
import { Button, Input, Select, Switch, TabsTrigger, Textarea } from "../components/ui";
import {
  ApiError,
  analyzePortfolioPosition,
  commitCsvImport,
  commitPortfolioImport,
  createPortfolioAccount,
  createPortfolioTrade,
  deletePortfolioAccount,
  deletePortfolioTrade,
  errorMessage,
  fetchCsvBrokers,
  fetchPortfolioAccounts,
  fetchPortfolioImportFormats,
  fetchPortfolioRisk,
  fetchPortfolioSnapshot,
  fetchPortfolioTrades,
  isServiceUnavailable,
  parseCsvImport,
  parsePortfolioImport,
  refreshPortfolioFx,
  updatePortfolioAccount,
  type AccountSnapshot,
  type CsvCommitResult,
  type CsvParseResult,
  type FxRefreshResult,
  type PortfolioAccount,
  type PortfolioImportFormat,
  type PortfolioPosition,
  type PortfolioTrade,
  type PositionAnalysisResult,
  type RiskReport,
} from "../api";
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
import { fmtDateTime, fmtMoney, fmtPrice, fmtQty, fmtSigned, pnlTone } from "../format";

const PAGE_SIZE = 20;

const COST_METHOD_ITEMS: SelectItem[] = [
  { value: "fifo", title: "FIFO 先进先出" },
  { value: "avg", title: "加权平均" },
];
const SIDE_ITEMS: SelectItem[] = [
  { value: "buy", title: "买入" },
  { value: "sell", title: "卖出" },
];
const MARKET_ITEMS: SelectItem[] = [
  { value: "cn", title: "A 股" },
  { value: "hk", title: "港股" },
  { value: "us", title: "美股" },
];
const SIDE_LABEL: Record<string, string> = { buy: "买入", sell: "卖出" };
const MARKET_LABEL: Record<string, string> = { cn: "A 股", hk: "港股", us: "美股" };

function fmtQuantity(value: number): string {
  return fmtQty(value);
}

function costMethodLabel(value: string | null | undefined): string {
  if (!value) return "—";
  if (value === "fifo") return "FIFO 先进先出";
  if (value === "avg") return "加权平均";
  return value;
}

/** Encode original file bytes, including binary XLSX, without text conversion. */
function bytesToBase64(bytes: Uint8Array): string {
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary);
}

const IMPORT_FORMAT_LABEL: Record<string, string> = {
  csv: "CSV",
  flex: "Flex",
  xlsx: "XLSX",
  text: "文本",
};

function importFormatLabel(format: string): string {
  return IMPORT_FORMAT_LABEL[format] ?? format.toUpperCase();
}

const IMPORT_MAX_BYTES = 1_048_576;
const IMPORT_EXTENSIONS: Record<string, string[]> = {
  csv: ["csv"], flex: ["xml", "csv"], xlsx: ["xlsx"], text: ["txt", "tsv", "csv"],
};
const IMPORT_MIMES: Record<string, string[]> = {
  csv: ["text/csv", "application/csv", "text/plain", "application/vnd.ms-excel"],
  flex: ["text/xml", "application/xml", "text/csv", "application/csv", "text/plain", "application/vnd.ms-excel"],
  xlsx: ["application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", "application/zip", "application/x-zip-compressed"],
  text: ["text/plain", "text/csv", "text/tab-separated-values", "application/csv", "application/vnd.ms-excel"],
};
type ImportPreviewInput = { format: string; broker?: string; content_base64: string; revision: number };

function todayText(): string {
  const now = new Date();
  const month = String(now.getMonth() + 1).padStart(2, "0");
  const day = String(now.getDate()).padStart(2, "0");
  return `${now.getFullYear()}-${month}-${day}`;
}

function accountLabel(accounts: PortfolioAccount[], id: number): string {
  return accounts.find((item) => item.id === id)?.name ?? `账户 #${id}`;
}

// ---------------------------------------------------------------------------
// Account dialog
// ---------------------------------------------------------------------------

function AccountDialog(props: { open: boolean; onClose: () => void; onCreated: () => void }) {
  const name = signal("");
  const broker = signal("");
  const market = signal("cn");
  const currency = signal("CNY");
  const error = signal("");
  const busy = signal(false);

  const submit = async () => {
    if (busy()) return;
    if (!name().trim()) {
      error.set("请输入账户名称");
      return;
    }
    error.set("");
    busy.set(true);
    try {
      await createPortfolioAccount({
        name: name().trim(),
        broker: broker().trim() || undefined,
        market: market(),
        base_currency: currency().trim() || undefined,
      });
      toast("账户已创建", { kind: "success" });
      name.set("");
      broker.set("");
      props.onClose();
      props.onCreated();
    } catch (err) {
      error.set(errorMessage(err));
    } finally {
      busy.set(false);
    }
  };

  return (
    <Dialog open={props.open} onOpenChange={({ open }) => { if (!open) props.onClose(); }}>
      <DialogContent class="sm:max-w-[480px]">
        <DialogHeader>
          <DialogTitle>新建组合账户</DialogTitle>
          <DialogDescription>账户是交易、现金与公司行动的归属单位，持仓按账户计算。</DialogDescription>
        </DialogHeader>
        <View class="gap-3 py-2">
          <Field>
            <FieldLabel><Text>账户名称</Text></FieldLabel>
            <Input
              value={name()}
              onChange={({ value }) => name.set(value)}
              placeholder="例如 华泰主账户"
              accessibilityLabel="账户名称"
            />
          </Field>
          <Field>
            <FieldLabel><Text>券商</Text></FieldLabel>
            <Input
              value={broker()}
              onChange={({ value }) => broker.set(value)}
              placeholder="可选，例如 huatai"
              accessibilityLabel="券商"
            />
          </Field>
          <View class="flex-row flex-wrap gap-3">
            <Field class="min-w-[140px] flex-1">
              <FieldLabel><Text>市场</Text></FieldLabel>
              <Select
                items={MARKET_ITEMS}
                value={market()}
                onChange={({ value }) => { if (value) market.set(value); }}
                accessibilityLabel="账户市场"
              />
            </Field>
            <Field class="min-w-[140px] flex-1">
              <FieldLabel><Text>本位币</Text></FieldLabel>
              <Input
                value={currency()}
                onChange={({ value }) => currency.set(value)}
                placeholder="CNY"
                accessibilityLabel="本位币"
              />
            </Field>
          </View>
          <If when={error()}>
            <FieldError>{error()}</FieldError>
          </If>
        </View>
        <DialogFooter>
          <Button variant="outline" onPress={props.onClose} accessibilityLabel="取消新建账户">
            <Text class="text-sm text-current">取消</Text>
          </Button>
          <Button onPress={submit} loading={busy()} accessibilityLabel="确认创建账户">
            <Text class="text-sm text-current">创建账户</Text>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function AccountEditDialog(props: {
  account: PortfolioAccount;
  onClose: () => void;
  onSaved: () => void;
}) {
  const account = props.account;
  const name = signal(account.name ?? "");
  const broker = signal(account.broker ?? "");
  const market = signal(account.market ?? "cn");
  const currency = signal(account.base_currency ?? "CNY");
  const active = signal(account.is_active !== false);
  const error = signal("");
  const busy = signal(false);

  const submit = async () => {
    if (busy()) return;
    if (!name().trim()) {
      error.set("请输入账户名称");
      return;
    }
    error.set("");
    busy.set(true);
    try {
      await updatePortfolioAccount(account.id, {
        name: name().trim(),
        broker: broker().trim() || undefined,
        market: market(),
        base_currency: currency().trim() || undefined,
        is_active: active(),
      });
      toast("账户已更新", { kind: "success" });
      props.onClose();
      props.onSaved();
    } catch (err) {
      error.set(errorMessage(err));
    } finally {
      busy.set(false);
    }
  };

  return (
    <Dialog open={true} onOpenChange={({ open }) => { if (!open) props.onClose(); }}>
      <DialogContent class="sm:max-w-[480px]">
        <DialogHeader>
          <DialogTitle>编辑组合账户</DialogTitle>
          <DialogDescription>修改账户 {account.name} 的基础信息与启用状态。</DialogDescription>
        </DialogHeader>
        <View class="gap-3 py-2">
          <Field>
            <FieldLabel><Text>账户名称</Text></FieldLabel>
            <Input
              value={name()}
              onChange={({ value }) => name.set(value)}
              placeholder="例如 华泰主账户"
              accessibilityLabel="编辑账户名称"
            />
          </Field>
          <Field>
            <FieldLabel><Text>券商</Text></FieldLabel>
            <Input
              value={broker()}
              onChange={({ value }) => broker.set(value)}
              placeholder="可选，例如 huatai"
              accessibilityLabel="编辑账户券商"
            />
          </Field>
          <View class="flex-row flex-wrap gap-3">
            <Field class="min-w-[140px] flex-1">
              <FieldLabel><Text>市场</Text></FieldLabel>
              <Select
                items={MARKET_ITEMS}
                value={market()}
                onChange={({ value }) => { if (value) market.set(value); }}
                accessibilityLabel="编辑账户市场"
              />
            </Field>
            <Field class="min-w-[140px] flex-1">
              <FieldLabel><Text>本位币</Text></FieldLabel>
              <Input
                value={currency()}
                onChange={({ value }) => currency.set(value)}
                placeholder="CNY"
                accessibilityLabel="编辑账户本位币"
              />
            </Field>
          </View>
          <Switch
            checked={active()}
            onChange={({ checked }) => active.set(checked)}
            accessibilityLabel="编辑账户启用状态"
          >
            <Text class="text-sm text-foreground">启用账户</Text>
          </Switch>
          <If when={error()}>
            <FieldError>{error()}</FieldError>
          </If>
        </View>
        <DialogFooter>
          <Button variant="outline" onPress={props.onClose} accessibilityLabel="取消编辑账户">
            <Text class="text-sm text-current">取消</Text>
          </Button>
          <Button onPress={submit} loading={busy()} accessibilityLabel="保存账户修改">
            <Text class="text-sm text-current">保存修改</Text>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

// ---------------------------------------------------------------------------
// Trade dialog
// ---------------------------------------------------------------------------

function TradeDialog(props: {
  open: boolean;
  accounts: PortfolioAccount[];
  defaultAccountId: number | null;
  onClose: () => void;
  onCreated: () => void;
}) {
  const accountId = signal<number | null>(props.defaultAccountId);
  const symbol = signal("");
  const side = signal("buy");
  const tradeDate = signal(todayText());
  const quantity = signal<number | null>(null);
  const price = signal<number | null>(null);
  const fee = signal<number | null>(null);
  const tax = signal<number | null>(null);
  const error = signal("");
  const busy = signal(false);

  const accountItems = (): SelectItem[] =>
    props.accounts.map((item) => ({ value: String(item.id), title: item.name }));

  const submit = async () => {
    if (busy()) return;
    if (accountId() === null) {
      error.set("请选择账户");
      return;
    }
    if (!symbol().trim()) {
      error.set("请输入股票代码");
      return;
    }
    if (!tradeDate().trim()) {
      error.set("请输入交易日期（YYYY-MM-DD）");
      return;
    }
    if (quantity() === null || quantity()! <= 0) {
      error.set("数量必须大于 0");
      return;
    }
    if (price() === null || price()! <= 0) {
      error.set("价格必须大于 0");
      return;
    }
    error.set("");
    busy.set(true);
    try {
      await createPortfolioTrade({
        account_id: accountId()!,
        symbol: symbol().trim().toUpperCase(),
        trade_date: tradeDate().trim(),
        side: side(),
        quantity: quantity()!,
        price: price()!,
        fee: fee() ?? 0,
        tax: tax() ?? 0,
      });
      toast("交易已录入", { kind: "success" });
      symbol.set("");
      quantity.set(null);
      price.set(null);
      fee.set(null);
      tax.set(null);
      props.onClose();
      props.onCreated();
    } catch (err) {
      error.set(errorMessage(err));
    } finally {
      busy.set(false);
    }
  };

  return (
    <Dialog open={props.open} onOpenChange={({ open }) => { if (!open) props.onClose(); }}>
      <DialogContent class="sm:max-w-[520px]">
        <DialogHeader>
          <DialogTitle>录入交易</DialogTitle>
          <DialogDescription>买入/卖出会进入 FIFO 或加权平均成本重放。</DialogDescription>
        </DialogHeader>
        <View class="gap-3 py-2">
          <View class="flex-row flex-wrap gap-3">
            <Field class="min-w-[160px] flex-1">
              <FieldLabel><Text>账户</Text></FieldLabel>
              <Select
                items={accountItems()}
                value={accountId() === null ? null : String(accountId())}
                onChange={({ value }) => accountId.set(value ? Number(value) : null)}
                accessibilityLabel="交易账户"
                placeholder="选择账户"
              />
            </Field>
            <Field class="min-w-[150px] flex-1">
              <FieldLabel><Text>方向</Text></FieldLabel>
              <Select
                items={SIDE_ITEMS}
                value={side()}
                onChange={({ value }) => { if (value) side.set(value); }}
                accessibilityLabel="交易方向"
              />
            </Field>
          </View>
          <View class="flex-row flex-wrap gap-3">
            <Field class="min-w-[160px] flex-1">
              <FieldLabel><Text>股票代码</Text></FieldLabel>
              <Input
                value={symbol()}
                onChange={({ value }) => symbol.set(value)}
                placeholder="例如 600519"
                accessibilityLabel="交易股票代码"
              />
            </Field>
            <Field class="min-w-[160px] flex-1">
              <FieldLabel><Text>交易日期</Text></FieldLabel>
              <Input
                value={tradeDate()}
                onChange={({ value }) => tradeDate.set(value)}
                placeholder="YYYY-MM-DD"
                accessibilityLabel="交易日期"
              />
            </Field>
          </View>
          <View class="flex-row flex-wrap gap-3">
            <Field class="min-w-[130px] flex-1">
              <FieldLabel><Text>数量</Text></FieldLabel>
              <Input
                value={quantity() === null ? "" : String(quantity())}
                onChange={({ value }) => quantity.set(value.trim() === "" ? null : Number(value))}
                placeholder="股数"
                accessibilityLabel="交易数量"
              />
            </Field>
            <Field class="min-w-[130px] flex-1">
              <FieldLabel><Text>成交价</Text></FieldLabel>
              <Input
                value={price() === null ? "" : String(price())}
                onChange={({ value }) => price.set(value.trim() === "" ? null : Number(value))}
                placeholder="每股价格"
                accessibilityLabel="成交价格"
              />
            </Field>
            <Field class="min-w-[110px] flex-1">
              <FieldLabel><Text>费用</Text></FieldLabel>
              <Input
                value={fee() === null ? "" : String(fee())}
                onChange={({ value }) => fee.set(value.trim() === "" ? null : Number(value))}
                placeholder="0"
                accessibilityLabel="交易费用"
              />
            </Field>
          </View>
          <If when={error()}>
            <FieldError>{error()}</FieldError>
          </If>
        </View>
        <DialogFooter>
          <Button variant="outline" onPress={props.onClose} accessibilityLabel="取消录入交易">
            <Text class="text-sm text-current">取消</Text>
          </Button>
          <Button onPress={submit} loading={busy()} accessibilityLabel="提交交易">
            <Text class="text-sm text-current">保存交易</Text>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

// ---------------------------------------------------------------------------
// Positions tab
// ---------------------------------------------------------------------------

function RiskCounts(props: { report: RiskReport }) {
  const report = () => props.report;
  const section = (key: "concentration" | "drawdown" | "stop_loss") => {
    const value = report()[key];
    return value && typeof value === "object" ? (value as Record<string, unknown>) : {};
  };
  const items = (key: "concentration" | "stop_loss"): Record<string, unknown>[] => {
    const list = section(key).items;
    return Array.isArray(list) ? (list as Record<string, unknown>[]) : [];
  };
  const triggered = (key: "concentration" | "drawdown" | "stop_loss"): boolean =>
    section(key).triggered === true;
  const stopBreached = () => triggered("stop_loss") || items("stop_loss").some((item) => item.status === "breach");
  const stopNear = () => items("stop_loss").some((item) => item.status === "near");
  const stopTone = (): BadgeVariant => stopBreached() ? "destructive" : stopNear() ? "warning" : "success";
  const stopLabel = () => stopBreached() ? "已触发" : stopNear() ? "接近阈值" : "正常";
  const drawdownValue = () => {
    const raw = section("drawdown").max_drawdown_pct;
    return typeof raw === "number" ? raw : null;
  };
  const tone = (key: "concentration" | "drawdown" | "stop_loss"): BadgeVariant =>
    triggered(key) ? "destructive" : "success";
  return (
    <View class="gap-3">
      <View class="flex-row flex-wrap gap-3">
        <StatTile
          label="集中度"
          value={`${items("concentration").length} 项超限`}
          hint={`阈值 ${section("concentration").alert_pct ?? "—"}%`}
          icon={ShieldAlert}
          tone={triggered("concentration") ? "destructive" : "success"}
        />
        <StatTile
          label="回撤"
          value={drawdownValue() === null ? "—" : `${drawdownValue()!.toFixed(2)}%`}
          hint={`阈值 ${section("drawdown").alert_pct ?? "—"}%`}
          icon={ShieldAlert}
          tone={triggered("drawdown") ? "destructive" : "success"}
        />
        <StatTile
          label="止损"
          value={`${items("stop_loss").length} 项${stopLabel()}`}
          hint={`阈值 ${section("stop_loss").alert_pct ?? "—"}%`}
          icon={ShieldAlert}
          tone={stopTone()}
        />
      </View>
      <View class="flex-row flex-wrap items-center gap-2">
        <Badge variant={tone("concentration")} presentation="dot">
          集中度 {triggered("concentration") ? "已触发" : "正常"}
        </Badge>
        <Badge variant={tone("drawdown")} presentation="dot">
          回撤 {triggered("drawdown") ? "已触发" : "正常"}
        </Badge>
        <Badge variant={stopTone()} presentation="dot">
          {`止损 ${stopLabel()}`}
        </Badge>
        <Text class="text-xs text-muted-foreground">成本法 {costMethodLabel(report().cost_method)} · 截至 {fmtDateTime(report().as_of)}</Text>
      </View>
      <If when={items("concentration").length > 0 || items("stop_loss").length > 0}>
        <View class="gap-2 rounded-(--radius-md) border border-border bg-card p-3">
          <Each of={items("concentration")} key={(item) => `c-${item.symbol as string}`}>
            {(item) => (
              <View class="flex-row flex-wrap items-center justify-between gap-2">
                <Text class="text-sm text-foreground">集中度高：{String(item().symbol)}</Text>
                <Text class="font-mono text-sm tabular-nums text-destructive">
                  {Number(item().pct ?? 0).toFixed(2)}%
                </Text>
              </View>
            )}
          </Each>
          <Each of={items("stop_loss")} key={(item) => `s-${item.symbol as string}`}>
            {(item) => (
              <View class="flex-row flex-wrap items-center justify-between gap-2">
                <Text class="text-sm text-foreground">
                  止损{item().status === "breach" ? "跌破" : "接近"}：{String(item().symbol)}
                </Text>
                <Text class={`font-mono text-sm tabular-nums ${item().status === "breach" ? "text-destructive" : "text-warning"}`}>
                  回撤 {Number(item().drawdown_pct ?? 0).toFixed(2)}%
                </Text>
              </View>
            )}
          </Each>
        </View>
      </If>
    </View>
  );
}

function PositionRow(props: {
  position: PortfolioPosition;
  onAnalyze: (symbol: string) => void;
  analyzing: boolean;
  loading: boolean;
}) {
  const position = () => props.position;
  const pricePending = () => !position().price_available && props.loading;
  return (
    <TableRow>
      <TableCell class="w-[128px] flex-none px-3">
        <View class="gap-0">
          <Text class="truncate text-sm font-medium text-foreground">{position().symbol}</Text>
          <Text class="truncate text-xs text-muted-foreground">{MARKET_LABEL[position().market] ?? position().market} · {position().currency}</Text>
        </View>
      </TableCell>
      <TableCell class="w-[88px] flex-none items-end px-2 text-right">
        <Text class="font-mono text-sm tabular-nums text-foreground">{fmtQuantity(position().quantity)}</Text>
      </TableCell>
      <TableCell class="w-[92px] flex-none items-end px-2 text-right">
        <Text class="font-mono text-sm tabular-nums text-foreground">{fmtPrice(position().avg_cost)}</Text>
      </TableCell>
      <TableCell class="w-[92px] flex-none items-end px-2 text-right">
        <Text class="font-mono text-sm tabular-nums text-foreground">
          {position().price_available ? fmtPrice(position().last_price) : pricePending() ? "…" : "—"}
        </Text>
      </TableCell>
      <TableCell class="w-[104px] flex-none items-end px-2 text-right">
        <Text class="font-mono text-sm tabular-nums text-foreground">
          {position().price_available ? fmtMoney(position().market_value_base) : "—"}
        </Text>
      </TableCell>
      <TableCell class="w-[112px] flex-none items-end px-2 text-right">
        <SignedNumber
          value={position().price_available ? position().unrealized_pnl_base : null}
          size="sm"
        />
      </TableCell>
      <TableCell class="w-[104px] flex-none items-end px-2 text-right">
        <SignedNumber value={position().price_available ? position().unrealized_pnl_pct : null} percent={true} size="sm" />
      </TableCell>
      <TableCell class="w-[76px] flex-none items-start px-2">
        <Badge variant={position().price_available ? (position().price_stale ? "warning" : "success") : "secondary"}>
          {position().price_available
            ? (position().price_stale ? "估值过期" : "已估值")
            : pricePending() ? "加载中" : "无价格"}
        </Badge>
      </TableCell>
      <TableCell class="w-[76px] flex-none items-start px-2">
        <Button
          variant="ghost"
          size="xs"
          loading={props.analyzing}
          onPress={() => props.onAnalyze(position().symbol)}
          accessibilityLabel={`分析持仓 ${position().symbol}`}
        >
          <Text class="text-xs text-current">分析</Text>
        </Button>
      </TableCell>
    </TableRow>
  );
}

function PositionsTab(props: {
  snapshot: PortfolioSnapshotLike;
  risk: RiskReport | null;
  accounts: PortfolioAccount[];
  analyzingSymbol: string;
  loading: boolean;
  onAnalyze: (symbol: string) => void;
  onEditAccount: (account: PortfolioAccount) => void;
  onDeleteAccount: (account: PortfolioAccount) => void;
}) {
  const snapshot = () => props.snapshot;
  const positions = (): PortfolioPosition[] =>
    snapshot().accounts.flatMap((account) => account.positions);
  const currency = () => snapshot().currency || "CNY";
  const missingPriceCount = () => positions().filter((position) => !position.price_available).length;
  // Overview metrics aggregate the same live position rows shown in the
  // detail table (and the per-account cards) so the numbers always agree.
  const hasAccounts = () => snapshot().accounts.length > 0;
  const totalCash = () =>
    hasAccounts()
      ? snapshot().accounts.reduce((sum, account) => sum + account.total_cash, 0)
      : snapshot().total_cash;
  const totalMarketValue = () =>
    hasAccounts()
      ? positions().reduce((sum, position) => sum + (position.price_available ? position.market_value_base : 0), 0)
      : snapshot().total_market_value;
  const totalEquity = () =>
    hasAccounts() ? totalCash() + totalMarketValue() : snapshot().total_equity;
  const unrealizedPnl = () =>
    hasAccounts()
      ? positions().reduce((sum, position) => sum + (position.price_available ? position.unrealized_pnl_base : 0), 0)
      : snapshot().unrealized_pnl;
  const realizedPnl = () =>
    hasAccounts()
      ? snapshot().accounts.reduce((sum, account) => sum + account.realized_pnl, 0)
      : snapshot().realized_pnl;
  return (
    <View class="gap-4">
      <View class="flex-row flex-wrap gap-3">
        <View class="min-w-[150px] flex-1 gap-1.5 rounded-(--radius-md) border border-border bg-card px-3 py-3">
          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-xs text-muted-foreground">总权益</Text>
            <Text accessibilityLabel="总权益币种" class="text-xs text-muted-foreground">{currency()}</Text>
          </View>
          <Text accessibilityLabel="总权益金额" class="font-mono text-xl font-semibold tabular-nums text-foreground">
            {missingPriceCount() > 0 ? "—" : fmtMoney(totalEquity())}
          </Text>
          <Text class="text-xs text-muted-foreground">
            {missingPriceCount() > 0
              ? (props.loading ? "估值加载中，请稍候" : `${missingPriceCount()} 只持仓缺价，总权益暂不完整`)
              : `现金 ${fmtMoney(totalCash())}`}
          </Text>
        </View>
        <StatTile
          label="总市值"
          value={fmtMoney(totalMarketValue())}
          hint={missingPriceCount() > 0 ? `${missingPriceCount()} 只持仓缺价，市值仅含已估值持仓` : `${snapshot().account_count} 个账户`}
          icon={Briefcase}
        />
        <StatTile
          label="浮动盈亏"
          value={fmtSigned(unrealizedPnl())}
          hint={`已实现 ${fmtSigned(realizedPnl())}`}
          icon={Briefcase}
          tone={pnlTone(unrealizedPnl())}
        />
        <StatTile
          label="成本法"
          value={costMethodLabel(snapshot().cost_method)}
          hint={`账户快照 · 截至 ${fmtDateTime(snapshot().as_of)}`}
          icon={RefreshCw}
        />
      </View>

      <If when={snapshot().limitations.length > 0 || snapshot().fx_stale}>
        <View class="flex-row items-start gap-2 rounded-(--radius-md) bg-warning-soft px-3 py-2">
          <Icon icon={CircleAlert} size={14} class="shrink-0 text-warning" />
          <Text class="min-w-0 flex-1 text-xs text-warning">
            {snapshot().limitations.length > 0 ? snapshot().limitations.join("；") : "汇率数据可能过期"}
          </Text>
        </View>
      </If>

      <If when={props.risk}>
        <SectionHeading title="风险报告" meta={`成本法 ${costMethodLabel(props.risk?.cost_method)}`} />
        <RiskCounts report={props.risk!} />
      </If>

      <SectionHeading title="持仓明细" meta={`${positions().length} 个持仓`} />
      <If when={positions().length === 0}>
        <EmptyState
          icon={Briefcase}
          title="当前没有持仓"
          description="录入一笔买入交易后，这里会按 FIFO 或加权平均计算持仓与浮动盈亏。"
        />
      </If>
      <If when={positions().length > 0}>
        <View class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
          <Scroll horizontal class="w-full" accessibilityLabel="持仓横向滚动">
          <Table class="min-w-[872px]" size="sm" accessibilityLabel="持仓明细">
            <TableHeader>
              <TableRow>
                <TableHead class="w-[128px] flex-none px-3">股票</TableHead>
                <TableHead class="w-[88px] flex-none items-end px-2 text-right">数量</TableHead>
                <TableHead class="w-[92px] flex-none items-end px-2 text-right">成本</TableHead>
                <TableHead class="w-[92px] flex-none items-end px-2 text-right">现价</TableHead>
                <TableHead class="w-[104px] flex-none items-end px-2 text-right">市值</TableHead>
                <TableHead class="w-[112px] flex-none items-end px-2 text-right">浮盈</TableHead>
                <TableHead class="w-[104px] flex-none items-end px-2 text-right">浮盈%</TableHead>
                <TableHead class="w-[76px] flex-none items-start px-2">估值</TableHead>
                <TableHead class="w-[76px] flex-none items-start px-2">操作</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              <Each of={positions()} key={(item) => `${item.market}-${item.symbol}-${item.currency}`}>
                {(item) => (
                  <PositionRow
                    position={item()}
                    analyzing={props.analyzingSymbol === item().symbol}
                    onAnalyze={props.onAnalyze}
                    loading={props.loading}
                  />
                )}
              </Each>
            </TableBody>
          </Table>
          </Scroll>
        </View>
      </If>

      <SectionHeading title="账户汇总" meta={`${snapshot().accounts.length} 个账户`} />
      <View class="flex-row flex-wrap gap-3">
        <Each of={snapshot().accounts} key={(account) => account.account_id}>
          {(account) => (
            <View class="min-w-[260px] flex-1 gap-2 rounded-(--radius-md) border border-border bg-card p-3">
              <View class="flex-row items-center justify-between gap-2">
                <View class="min-w-0 flex-1">
                  <Text class="truncate text-sm font-semibold text-foreground" tooltip={<Tooltip>{account().account_name}</Tooltip>}>{account().account_name}</Text>
                </View>
                <View class="shrink-0 flex-row items-center gap-1">
                  <Badge variant="secondary">{account().base_currency}</Badge>
                  <Button
                    variant="ghost"
                    size="xs"
                    onPress={() => {
                      const found = props.accounts.find((item) => item.id === account().account_id);
                      if (found) props.onEditAccount(found);
                    }}
                    accessibilityLabel={`编辑账户 ${account().account_name}`}
                  >
                    <Text class="text-xs text-current">编辑</Text>
                  </Button>
                  <Button
                    variant="ghost"
                    size="xs"
                    onPress={() => {
                      const found = props.accounts.find((item) => item.id === account().account_id);
                      if (found) props.onDeleteAccount(found);
                    }}
                    accessibilityLabel={`删除账户 ${account().account_name}`}
                  >
                    <Text class="text-xs text-destructive">删除</Text>
                  </Button>
                </View>
              </View>
              <View class="flex-row flex-wrap gap-3">
                <MetricCell label="总权益" value={fmtMoney(accountCash(account()) + accountMarketValue(account()))} />
                <MetricCell label="现金" value={fmtMoney(accountCash(account()))} />
                <MetricCell label="市值" value={fmtMoney(accountMarketValue(account()))} />
              </View>
              <View class="flex-row flex-wrap gap-3">
                <MetricCell label="已实现" value={fmtSigned(account().realized_pnl)} tone={pnlTone(account().realized_pnl)} />
                <MetricCell label="浮盈" value={fmtSigned(accountUnrealized(account()))} tone={pnlTone(accountUnrealized(account()))} />
                <MetricCell label="持仓数" value={String(account().positions.length)} />
              </View>
            </View>
          )}
        </Each>
      </View>
    </View>
  );
}

function accountCash(account: AccountSnapshot): number {
  return account.total_cash;
}

function accountMarketValue(account: AccountSnapshot): number {
  return account.positions.reduce(
    (sum, position) => sum + (position.price_available ? position.market_value_base : 0),
    0,
  );
}

function accountUnrealized(account: AccountSnapshot): number {
  return account.positions.reduce(
    (sum, position) => sum + (position.price_available ? position.unrealized_pnl_base : 0),
    0,
  );
}

type PortfolioSnapshotLike = {
  as_of: string;
  cost_method: string;
  currency: string;
  account_count: number;
  total_cash: number;
  total_market_value: number;
  total_equity: number;
  realized_pnl: number;
  unrealized_pnl: number;
  fee_total: number;
  tax_total: number;
  fx_stale: boolean;
  data_quality: string;
  limitations: string[];
  accounts: AccountSnapshot[];
};

// ---------------------------------------------------------------------------
// Trades tab
// ---------------------------------------------------------------------------

function TradesTab(props: {
  accounts: PortfolioAccount[];
  accountId: number | null;
  onAccount: (id: number | null) => void;
  onCreate: () => void;
  refreshTick: number;
  onChanged: () => void;
  onRefresh: () => void;
}) {
  const page = signal(1);
  const pendingDelete = signal<PortfolioTrade | null>(null);
  const deleting = signal(false);

  const trades = resource(
    () => `${props.accountId ?? "all"}|${page()}|${props.refreshTick}`,
    async (_key, { signal: abort }) =>
      fetchPortfolioTrades(
        {
          account_id: props.accountId ?? undefined,
          page: page(),
          page_size: PAGE_SIZE,
        },
        abort,
      ),
  );

  const items = (): PortfolioTrade[] => trades()?.items ?? [];
  const total = () => trades()?.total ?? 0;
  const pages = () => Math.max(1, Math.ceil(total() / PAGE_SIZE));

  const removeTrade = async () => {
    const trade = pendingDelete();
    if (!trade || deleting()) return;
    deleting.set(true);
    try {
      await deletePortfolioTrade(trade.id);
      toast("交易已删除", { kind: "success" });
      pendingDelete.set(null);
      props.onChanged();
    } catch (err) {
      toast("删除交易失败", { kind: "error", description: errorMessage(err) });
    } finally {
      deleting.set(false);
    }
  };

  return (
    <View class="gap-3">
      <View class="flex-row flex-wrap items-center justify-end gap-2 rounded-(--radius-md) border border-border bg-card p-3">
        <Button variant="outline" onPress={props.onRefresh} loading={trades.loading()} accessibilityLabel="刷新交易记录">
          <Icon icon={RefreshCw} size={16} class="text-current" />
          <Text class="text-sm text-current">刷新</Text>
        </Button>
        <Button onPress={props.onCreate} accessibilityLabel="录入交易">
          <Icon icon={Plus} size={16} class="text-current" />
          <Text class="text-sm text-current">录入交易</Text>
        </Button>
      </View>

      <If when={trades.error()}>
        <If when={isServiceUnavailable(trades.error())}>
          <DisabledAlert title="组合不可用" onRetry={() => trades.refetch()} />
        </If>
        <If when={!isServiceUnavailable(trades.error())}>
          <ErrorAlert title="无法加载交易记录" error={trades.error()} onRetry={() => trades.refetch()} />
        </If>
      </If>
      <If when={trades.loading() && !trades()}>
        <LoadingCard rows={4} label="正在加载交易记录" />
      </If>
      <If when={!trades.loading() && items().length === 0 && !trades.error()}>
        <EmptyState
          icon={Briefcase}
          title="还没有交易记录"
          description="录入买入或卖出交易，或从券商 CSV 导入。"
        />
      </If>
      <If when={items().length > 0}>
        <View class="flex-row flex-wrap items-center justify-between gap-2">
          <Text class="text-sm text-muted-foreground">共 {total()} 条交易</Text>
          <Text class="text-xs text-muted-foreground">第 {page()} / {pages()} 页</Text>
        </View>
        <View class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
          <Scroll horizontal class="w-full" accessibilityLabel="交易横向滚动">
          <Table class="min-w-[760px]" size="sm" accessibilityLabel="交易记录">
            <TableHeader>
              <TableRow>
                <TableHead class="w-[120px] flex-none px-3">日期</TableHead>
                <TableHead class="w-[112px] flex-none px-2">股票</TableHead>
                <TableHead class="w-[72px] flex-none px-2">方向</TableHead>
                <TableHead class="w-[92px] flex-none items-end px-2 text-right">数量</TableHead>
                <TableHead class="w-[92px] flex-none items-end px-2 text-right">价格</TableHead>
                <TableHead class="w-[96px] flex-none items-end px-2 text-right">费用</TableHead>
                <TableHead class="w-[120px] flex-none px-2">账户</TableHead>
                <TableHead class="w-[56px] flex-none items-end px-1" />
              </TableRow>
            </TableHeader>
            <TableBody>
              <Each of={items()} key={(trade) => trade.id}>
                {(trade) => (
                  <TableRow>
                    <TableCell class="w-[120px] flex-none px-3">
                      <Text class="truncate font-mono text-xs text-muted-foreground">{trade().trade_date}</Text>
                    </TableCell>
                    <TableCell class="w-[112px] flex-none px-2">
                      <Text class="truncate text-sm font-medium text-foreground">{trade().symbol}</Text>
                    </TableCell>
                    <TableCell class="w-[72px] flex-none px-2">
                      <Badge variant={trade().side === "buy" ? "destructive" : "success"}>
                        {SIDE_LABEL[trade().side] ?? trade().side}
                      </Badge>
                    </TableCell>
                    <TableCell class="w-[92px] flex-none items-end px-2 text-right">
                      <Text class="font-mono text-sm tabular-nums text-foreground">{fmtQuantity(trade().quantity)}</Text>
                    </TableCell>
                    <TableCell class="w-[92px] flex-none items-end px-2 text-right">
                      <Text class="font-mono text-sm tabular-nums text-foreground">{fmtPrice(trade().price)}</Text>
                    </TableCell>
                    <TableCell class="w-[96px] flex-none items-end px-2 text-right">
                      <Text class="font-mono text-xs tabular-nums text-muted-foreground">
                        {fmtPrice(trade().fee + trade().tax)}
                      </Text>
                    </TableCell>
                    <TableCell class="w-[120px] flex-none px-2">
                      <Text class="truncate text-xs text-muted-foreground">{accountLabel(props.accounts, trade().account_id)}</Text>
                    </TableCell>
                    <TableCell class="w-[56px] flex-none items-end px-1">
                      <Button
                        variant="ghost"
                        iconOnly
                        size="xs"
                        onPress={() => pendingDelete.set(trade())}
                        accessibilityLabel={`删除交易 ${trade().id}`}
                      >
                        <Icon icon={Trash2} size={14} class="text-current" />
                      </Button>
                    </TableCell>
                  </TableRow>
                )}
              </Each>
            </TableBody>
          </Table>
          </Scroll>
        </View>
      </If>
      <If when={total() > PAGE_SIZE}>
        <View class="flex-row items-center justify-center gap-2">
          <Button variant="outline" size="sm" disabled={page() <= 1} onPress={() => page.set(page() - 1)} accessibilityLabel="上一页">
            <Icon icon={ChevronLeft} size={14} class="text-current" />
            <Text class="text-sm text-current">上一页</Text>
          </Button>
          <Text class="font-mono text-xs tabular-nums text-muted-foreground">{page()} / {pages()}</Text>
          <Button variant="outline" size="sm" disabled={page() >= pages()} onPress={() => page.set(page() + 1)} accessibilityLabel="下一页">
            <Text class="text-sm text-current">下一页</Text>
            <Icon icon={ChevronRight} size={14} class="text-current" />
          </Button>
        </View>
      </If>

      <AlertDialog
        open={pendingDelete() !== null}
        onOpenChange={({ open, reason }) => {
          if (!open && reason !== "select") pendingDelete.set(null);
        }}
      >
        <AlertDialogContent size="sm">
          <AlertDialogHeader>
            <AlertDialogTitle>删除这笔交易？</AlertDialogTitle>
            <AlertDialogDescription>
              将从账户 {pendingDelete()?.account_id} 删除 {pendingDelete()?.symbol} 的
              {SIDE_LABEL[pendingDelete()?.side ?? ""] ?? pendingDelete()?.side} 记录，持仓会重新计算。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel accessibilityLabel="取消删除交易">
              <Text class="text-sm text-current">取消</Text>
            </AlertDialogCancel>
            <AlertDialogAction accessibilityLabel="确认删除交易" onPress={removeTrade} loading={deleting()}>
              <Text class="text-sm text-current">删除</Text>
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </View>
  );
}

// ---------------------------------------------------------------------------
// CSV import tab
// ---------------------------------------------------------------------------

function ImportTab(props: {
  accounts: PortfolioAccount[];
  accountId: number | null;
  onImportDone: () => void;
}) {
  const brokers = resource(async ({ signal: abort }) => fetchCsvBrokers(abort));
  const formats = resource(async ({ signal: abort }) => fetchPortfolioImportFormats(abort));
  const format = signal("csv");
  const broker = signal("");
  const accountId = signal<number | null>(props.accountId);
  const content = signal("");
  const selectedFile = signal<{ name: string; size: number; base64: string } | null>(null);
  const parsed = signal<CsvParseResult | null>(null);
  const previewInput = signal<ImportPreviewInput | null>(null);
  const committed = signal<CsvCommitResult | null>(null);
  const confirming = signal(false);
  const error = signal("");
  const busy = signal(false);
  let revision = 0;

  const supported = (name: string) => Array.isArray(IMPORT_EXTENSIONS[name]) &&
    !(formats()?.formats ?? []).some((item) => item.format === name && item.available === false);
  const formatItems = (): SelectItem[] => {
    const names = ["csv", ...(formats()?.formats ?? []).map((item) => item.format)];
    return [...new Set(names)].filter(supported).map((name) => ({ value: name, title: importFormatLabel(name) }));
  };
  const currentLabel = () => importFormatLabel(format());
  const csvMode = () => format() === "csv";
  const formatInfo = (): PortfolioImportFormat | null =>
    (formats()?.formats ?? []).find((item) => item.format === format()) ?? null;
  const brokerItems = (): SelectItem[] => {
    const csvBrokers = (brokers()?.brokers ?? []).filter((item) => ["citic", "cmb", "huatai"].includes(item.broker));
    if (csvMode()) return csvBrokers.map((item) => ({ value: item.broker, title: item.display_name || item.broker }));
    const optional = [...new Set([...(formatInfo()?.brokers ?? []), ...csvBrokers.map((item) => item.broker)])]
      .filter((name) => name && name !== "generic");
    return [{ value: "", title: "自动识别" }, ...optional.map((name) => ({ value: name, title: brokerLabels()[name] ?? name }))];
  };
  const brokerLabels = () => {
    const map: Record<string, string> = {};
    for (const item of brokers()?.brokers ?? []) map[item.broker] = item.display_name || item.broker;
    return map;
  };
  const activeAccounts = () => props.accounts.filter((item) => item.is_active !== false);
  const validAccount = () => activeAccounts().some((item) => item.id === accountId());
  const invalidate = () => {
    revision += 1;
    parsed.set(null);
    previewInput.set(null);
    committed.set(null);
    confirming.set(false);
    error.set("");
  };
  const clearInput = () => {
    invalidate();
    content.set("");
    selectedFile.set(null);
  };
  const changeFormat = (next: string) => {
    if (busy() || next === format() || !supported(next)) return;
    clearInput();
    broker.set("");
    format.set(next);
  };
  const receiveFiles = (event: FileUploadFiles) => {
    if (busy() || !supported(format())) return;
    if (!event.files.length && !event.tooLarge.length && !event.uris.length) return;
    clearInput();
    if (event.uris.length) {
      error.set("此拖入仅提供文件路径，请点击选择交易文件");
      return;
    }
    if (event.tooLarge.length) {
      error.set("文件超过 1 MiB，请缩小文件后重试");
      return;
    }
    if (event.files.length !== 1) {
      error.set("每次只能选择一个交易文件");
      return;
    }
    const file = event.files[0]!;
    if (!(file.data instanceof Uint8Array) || !Number.isFinite(file.size) || file.size !== file.data.length) {
      error.set("文件读取失败，请重新选择文件或粘贴文本");
      return;
    }
    if (file.size > IMPORT_MAX_BYTES) {
      error.set("文件超过 1 MiB，请缩小文件后重试");
      return;
    }
    const extension = file.name.split(".").pop()?.toLowerCase() ?? "";
    const mime = (file.type ?? "").split(";")[0]!.trim().toLowerCase();
    if (!IMPORT_EXTENSIONS[format()]!.includes(extension) ||
        (mime && mime !== "application/octet-stream" && !IMPORT_MIMES[format()]!.includes(mime))) {
      error.set(`文件类型不匹配，请选择 ${IMPORT_EXTENSIONS[format()]!.join(" / ")} 文件`);
      return;
    }
    if (!file.size) {
      error.set("文件为空，请选择包含交易记录的文件");
      return;
    }
    selectedFile.set({ name: file.name, size: file.size, base64: bytesToBase64(file.data) });
  };

  const doParse = async () => {
    if (busy() || !supported(format())) return;
    invalidate();
    if (csvMode() && !brokerItems().some((item) => item.value === broker())) {
      error.set("请选择券商标识");
      return;
    }
    let base64 = selectedFile()?.base64;
    if (!base64) {
      if (format() === "xlsx" || !content().trim()) {
        error.set(format() === "xlsx" ? "请选择 XLSX 文件" : `请粘贴 ${currentLabel()} 内容或选择文件`);
        return;
      }
      const bytes = new TextEncoder().encode(content());
      if (bytes.length > IMPORT_MAX_BYTES) {
        error.set("内容超过 1 MiB，请缩小内容后重试");
        return;
      }
      base64 = bytesToBase64(bytes);
    }
    const input: ImportPreviewInput = {
      format: format(), content_base64: base64,
      broker: format() === "flex" ? undefined : broker() || undefined, revision,
    };
    busy.set(true);
    try {
      const payload = { content_base64: input.content_base64, broker: input.broker };
      const response = input.format === "csv"
        ? await parseCsvImport({ ...payload, broker: input.broker! })
        : await parsePortfolioImport(input.format, payload);
      if (revision !== input.revision) return;
      parsed.set(response);
      previewInput.set(input);
      toast(`解析完成：${response.record_count} 条记录`, { kind: response.error_count > 0 ? "error" : "success" });
    } catch (err) {
      if (revision === input.revision) error.set(err instanceof ApiError ? err.message : errorMessage(err));
    } finally {
      busy.set(false);
    }
  };

  const requestCommit = () => {
    if (busy() || !parsed() || parsed()!.record_count <= 0 || !previewInput() || committed()) return;
    if (!validAccount()) {
      error.set("请选择要导入的有效账户");
      return;
    }
    error.set("");
    confirming.set(true);
  };
  const doCommit = async () => {
    const input = previewInput();
    if (busy() || !confirming() || !input || input.revision !== revision || !supported(input.format) ||
        !validAccount() || !parsed() || parsed()!.record_count <= 0 || committed()) return;
    const target = accountId()!;
    confirming.set(false);
    error.set("");
    busy.set(true);
    try {
      const payload = { broker: input.broker, content_base64: input.content_base64, account_id: target, dry_run: false };
      const response = input.format === "csv"
        ? await commitCsvImport({ ...payload, broker: input.broker! })
        : await commitPortfolioImport(input.format, payload);
      if (revision !== input.revision) return;
      committed.set(response);
      toast(response.failed_count > 0 || response.errors.length > 0 ? "导入存在失败，请查看详情" : `已导入 ${response.inserted_count} 条交易`, {
        kind: response.failed_count > 0 || response.errors.length > 0 ? "error" : "success",
      });
      props.onImportDone();
    } catch (err) {
      if (revision === input.revision) error.set(err instanceof ApiError ? err.message : errorMessage(err));
    } finally {
      busy.set(false);
    }
  };

  return (
    <View class="gap-4">
      <View class="gap-3 rounded-(--radius-md) border border-border bg-card p-3">
        <If when={brokers.error() && csvMode()}>
          <ErrorAlert title="无法加载券商列表" error={brokers.error()} onRetry={() => brokers.refetch()} />
        </If>
        <If when={formats.error()}>
          <Text class="text-xs text-muted-foreground">
            扩展导入格式暂不可用：{errorMessage(formats.error())}
          </Text>
        </If>
        <View class="flex-row flex-wrap items-end gap-2">
          <Field class="w-[180px] flex-none">
            <FieldLabel><Text>导入格式</Text></FieldLabel>
            <Select
              items={formatItems()}
              disabled={busy()}
              value={format()}
              onChange={({ value }) => { if (value) changeFormat(value); }}
              accessibilityLabel="导入格式"
              class="w-[180px]"
            />
          </Field>
          <If when={format() !== "flex"}>
            <Field class="min-w-[180px] flex-1">
              <FieldLabel><Text>券商{csvMode() ? "" : "（可选）"}</Text></FieldLabel>
              <Select
                items={brokerItems()}
                value={csvMode() ? broker() || null : broker()}
                disabled={busy()}
                onChange={({ value }) => {
                  if (busy()) return;
                  invalidate();
                  broker.set(value ?? "");
                }}
                placeholder={csvMode() ? "选择券商" : "自动识别"}
                accessibilityLabel={`${currentLabel()} 券商`}
              />
            </Field>
          </If>
          <Field class="min-w-[180px] flex-1">
            <FieldLabel><Text>导入账户</Text></FieldLabel>
            <Select
              items={activeAccounts().map((item) => ({ value: String(item.id), title: item.name }))}
              value={accountId() === null ? null : String(accountId())}
              disabled={busy()}
              onChange={({ value }) => {
                if (busy()) return;
                accountId.set(value ? Number(value) : null);
                confirming.set(false);
                committed.set(null);
                error.set("");
              }}
              placeholder="选择账户（必选）"
              accessibilityLabel={csvMode() ? "CSV 导入账户" : `${currentLabel()} 导入账户`}
            />
          </Field>
        </View>
        <If when={!csvMode() && formatInfo()?.description}>
          <Text class="text-xs text-muted-foreground">{formatInfo()?.description}</Text>
        </If>
        {/* Validate in receiveFiles: upstream accept silently discards invalid drops, leaving stale previews. */}
        <FileUpload
          accept={[]}
          multiple={false}
          maxSize={IMPORT_MAX_BYTES}
          disabled={busy() || !supported(format())}
          invalid={Boolean(error())}
          onFiles={receiveFiles}
        >
          <FileUploadDropzone size="sm" accessibilityLabel="选择交易文件">
            <FileUploadTitle>选择或拖入交易文件</FileUploadTitle>
          </FileUploadDropzone>
        </FileUpload>
        <Text class="text-xs text-muted-foreground">
          单个文件最多 1 MiB（1,048,576 字节）；支持 {IMPORT_EXTENSIONS[format()]?.join(" / ")}。图片 / OCR 暂不可用。
        </Text>
        <Text class="text-xs text-muted-foreground">
          若选择后未显示文件，原生选择器可能取消或读取失败；请重试，或在非 XLSX 格式下粘贴文本。
        </Text>
        <If when={selectedFile()}>
          <View class="flex-row flex-wrap gap-2">
            <Text class="text-xs text-foreground">{selectedFile()!.name}</Text>
            <Text class="text-xs text-muted-foreground">{selectedFile()!.size} 字节</Text>
          </View>
        </If>
        <If when={format() === "xlsx"}>
          <Text class="text-xs text-muted-foreground">XLSX 是二进制文件，请使用文件选择；不支持粘贴工作簿内容。</Text>
        </If>
        <If when={format() !== "xlsx"}>
          <Field disabled={busy()}>
            <FieldLabel><Text>{currentLabel()} 内容</Text></FieldLabel>
            <Textarea
              value={content()}
              disabled={busy()}
              onChange={({ value }) => {
                if (busy()) return;
                invalidate();
                selectedFile.set(null);
                content.set(value);
              }}
              placeholder={csvMode() ? "粘贴券商导出的 CSV 文本（含表头）" : `粘贴 ${currentLabel()} 导出内容`}
              accessibilityLabel={`${currentLabel()} 内容`}
              size="sm"
              autoCapitalize="none"
              autoCorrect={false}
              class="max-h-48"
            />
            <FieldDescription>粘贴文本会替换已选文件；文本最多 1 MiB（UTF-8 字节数）。</FieldDescription>
          </Field>
        </If>
        <Text class="text-xs text-muted-foreground">解析与提交都在内存中完成；同一笔交易重复导入不会重复入账。</Text>
        <If when={error()}>
          <FieldError>{error()}</FieldError>
        </If>
        <View class="flex-row flex-wrap items-center gap-2">
          <Button variant="outline" onPress={doParse} loading={busy()} disabled={busy() || !supported(format())} accessibilityLabel={`解析 ${currentLabel()}`}>
            <Icon icon={FileUp} size={16} class="text-current" />
            <Text class="text-sm text-current">解析 {currentLabel()}</Text>
          </Button>
          <Button onPress={requestCommit} loading={busy()} disabled={busy() || !parsed() || parsed()!.record_count <= 0 || Boolean(committed()) || !supported(format())} accessibilityLabel={`导入 ${currentLabel()} 到账户`}>
            <Text class="text-sm text-current">导入到账户</Text>
          </Button>
          <Button variant="ghost" disabled={busy()} onPress={() => { if (!busy()) clearInput(); }} accessibilityLabel="清空导入">
            <Text class="text-sm text-current">清空</Text>
          </Button>
        </View>
      </View>

      <If when={parsed()}>
        <View class="gap-2">
          <View class="flex-row flex-wrap gap-3">
            <StatTile label="记录数" value={String(parsed()!.record_count)} icon={FileUp} />
            <StatTile label="跳过" value={String(parsed()!.skipped_count)} tone="warning" icon={CircleAlert} />
            <StatTile label="错误" value={String(parsed()!.error_count)} tone="destructive" icon={CircleAlert} />
            <StatTile
              label="来源"
              value={brokerLabels()[parsed()!.broker] ?? parsed()!.broker}
              icon={Briefcase}
            />
          </View>
          <If when={parsed()!.errors.length > 0}>
            <View class="gap-1 rounded-(--radius-md) bg-destructive-soft px-3 py-2">
              <Each of={parsed()!.errors} key={(item, index) => `${index}-${item}`}>
                {(item) => <Text class="text-xs text-destructive">{item()}</Text>}
              </Each>
            </View>
          </If>
          <If when={parsed()!.error_count > parsed()!.errors.length}>
            <Text class="text-xs text-warning">仅返回 {parsed()!.errors.length} 条错误详情，共 {parsed()!.error_count} 条错误</Text>
          </If>
          <If when={parsed()!.skipped_count > 0 && format() !== "text"}>
            <Text class="text-xs text-muted-foreground">后端未提供跳过记录的逐行详情</Text>
          </If>
          <View class="overflow-hidden rounded-(--radius-md) border border-border bg-card">
            <Scroll horizontal class="w-full" accessibilityLabel="导入预览横向滚动">
            <Table class="min-w-[566px]" size="sm" accessibilityLabel={`${currentLabel()} 解析结果`}>
              <TableHeader>
                <TableRow>
                  <TableHead class="w-[110px] flex-none px-3">日期</TableHead>
                  <TableHead class="w-[110px] flex-none px-2">股票</TableHead>
                  <TableHead class="w-[70px] flex-none px-2">方向</TableHead>
                  <TableHead class="w-[90px] flex-none items-end px-2 text-right">数量</TableHead>
                  <TableHead class="w-[90px] flex-none items-end px-2 text-right">价格</TableHead>
                  <TableHead class="w-[96px] flex-none items-end px-2 text-right">费用</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                <Each of={parsed()!.records} key={(record) => record.dedup_hash}>
                  {(record) => (
                    <TableRow>
                      <TableCell class="w-[110px] flex-none px-3">
                        <Text class="font-mono text-xs text-muted-foreground">{record().trade_date}</Text>
                      </TableCell>
                      <TableCell class="w-[110px] flex-none px-2">
                        <Text class="truncate text-sm text-foreground">{record().symbol}</Text>
                      </TableCell>
                      <TableCell class="w-[70px] flex-none px-2">
                        <Badge variant={record().side === "buy" ? "destructive" : "success"}>
                          {SIDE_LABEL[record().side] ?? record().side}
                        </Badge>
                      </TableCell>
                      <TableCell class="w-[90px] flex-none items-end px-2 text-right">
                        <Text class="font-mono text-sm tabular-nums text-foreground">{fmtQuantity(record().quantity)}</Text>
                      </TableCell>
                      <TableCell class="w-[90px] flex-none items-end px-2 text-right">
                        <Text class="font-mono text-sm tabular-nums text-foreground">{fmtPrice(record().price)}</Text>
                      </TableCell>
                      <TableCell class="w-[96px] flex-none items-end px-2 text-right">
                        <Text class="font-mono text-xs tabular-nums text-muted-foreground">
                          {fmtPrice(record().fee + record().tax)}
                        </Text>
                      </TableCell>
                    </TableRow>
                  )}
                </Each>
              </TableBody>
            </Table>
            </Scroll>
          </View>
        </View>
      </If>

      <If when={committed()}>
        <View class="gap-2 rounded-(--radius-md) border border-border bg-card p-3">
          <View class="flex-row flex-wrap items-center gap-2">
            <Badge variant={committed()!.failed_count > 0 || committed()!.errors.length > 0 ? "destructive" : "success"} presentation="dot">
              {committed()!.failed_count > 0 || committed()!.errors.length > 0 ? "导入存在失败" : "导入完成"}
            </Badge>
            <Text class="text-sm text-foreground">
              新增 {committed()!.inserted_count} 条，重复 {committed()!.duplicate_count} 条，失败 {committed()!.failed_count} 条
            </Text>
          </View>
          <If when={committed()!.errors.length > 0}>
            <Text class="text-xs text-muted-foreground">错误中的 idx=N 为解析记录的从 0 开始索引，并非源文件行号；以下为后端原始详情。</Text>
            <Each of={committed()!.errors} key={(item, index) => `${index}-${item}`}>
              {(item) => <Text class="text-xs text-destructive">{item()}</Text>}
            </Each>
          </If>
          <If when={committed()!.failed_count > committed()!.errors.length}>
            <Text class="text-xs text-warning">仅返回 {committed()!.errors.length} 条失败详情，共 {committed()!.failed_count} 条失败</Text>
          </If>
        </View>
      </If>

      <AlertDialog open={confirming()} onOpenChange={({ open, reason }) => { if (!open && reason !== "select") confirming.set(false); }}>
        <AlertDialogContent size="sm">
          <AlertDialogHeader>
            <AlertDialogTitle>确认导入交易？</AlertDialogTitle>
            <AlertDialogDescription>
              将 {parsed()?.record_count ?? 0} 条解析记录导入 {accountLabel(props.accounts, accountId() ?? 0)}。
              解析跳过 {parsed()?.skipped_count ?? 0} 条、错误 {parsed()?.error_count ?? 0} 条；这些记录不会进入预览。
              确认后写入账户交易，重复记录由后端去重。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel accessibilityLabel="取消导入交易"><Text class="text-sm text-current">取消</Text></AlertDialogCancel>
            <AlertDialogAction accessibilityLabel="确认导入交易" onPress={doCommit} loading={busy()}>
              <Text class="text-sm text-current">确认导入</Text>
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      <If when={!parsed() && !error()}>
        <EmptyState
          icon={FileUp}
          title={`尚未解析 ${currentLabel()}`}
          description={
            csvMode()
              ? "选择券商并选择文件或粘贴 CSV 文本，先解析预览，再确认导入到目标账户。"
              : `选择 ${currentLabel()} 文件${format() === "xlsx" ? "" : "或粘贴文本"}，先解析预览，再确认导入到目标账户。`
          }
        />
      </If>
    </View>
  );
}

// ---------------------------------------------------------------------------
// Page
// ---------------------------------------------------------------------------

export function HoldingsPage() {
  const tab = signal("positions");
  const accountId = signal<number | null>(null);
  const costMethod = signal("fifo");
  const refreshTick = signal(0);
  const accountDialog = signal(false);
  const tradeDialog = signal(false);
  const lastUpdated = signal("");
  const fxBusy = signal(false);
  const fxResult = signal<FxRefreshResult | null>(null);
  const fxError = signal("");
  const analyzingSymbol = signal("");
  const analysisResult = signal<PositionAnalysisResult | null>(null);
  const analysisError = signal("");
  const editingAccount = signal<PortfolioAccount | null>(null);
  const deletingAccount = signal<PortfolioAccount | null>(null);
  const deletingBusy = signal(false);

  const accounts = resource(
    () => `accounts|${refreshTick()}`,
    async (_key, { signal: abort }) => fetchPortfolioAccounts(abort),
  );
  const snapshot = resource(
    () => `${accountId() ?? "all"}|${costMethod()}|${refreshTick()}`,
    async (_key, { signal: abort }) =>
      fetchPortfolioSnapshot(
        { account_id: accountId() ?? undefined, cost_method: costMethod() as "fifo" | "avg" },
        abort,
      ),
  );
  const risk = resource(
    () => `${accountId() ?? "all"}|${costMethod()}|${refreshTick()}`,
    async (_key, { signal: abort }) =>
      fetchPortfolioRisk(
        { account_id: accountId() ?? undefined, cost_method: costMethod() as "fifo" | "avg" },
        abort,
      ),
  );

  const accountList = (): PortfolioAccount[] => accounts()?.accounts ?? [];
  const refresh = () => {
    refreshTick.set(refreshTick() + 1);
    lastUpdated.set(new Date().toLocaleTimeString("zh-CN", { hour: "2-digit", minute: "2-digit" }));
  };

  const doRefreshFx = async () => {
    if (fxBusy()) return;
    fxBusy.set(true);
    fxError.set("");
    fxResult.set(null);
    try {
      const result = await refreshPortfolioFx({ account_id: accountId() ?? undefined });
      fxResult.set(result);
      toast("汇率刷新完成", {
        kind: "success",
        description: result.refresh_enabled
          ? `更新 ${result.updated_count} 对，过期 ${result.stale_count} 对`
          : result.disabled_reason || "汇率刷新未启用",
      });
      refresh();
    } catch (err) {
      const message = isServiceUnavailable(err) ? "汇率服务暂时不可用" : errorMessage(err);
      fxError.set(message);
      toast("汇率刷新失败", { kind: "error", description: message });
    } finally {
      fxBusy.set(false);
    }
  };

  const doAnalyzePosition = async (symbol: string) => {
    if (analyzingSymbol()) return;
    analyzingSymbol.set(symbol);
    analysisError.set("");
    analysisResult.set(null);
    try {
      const result = await analyzePortfolioPosition(symbol, { account_id: accountId() ?? undefined });
      analysisResult.set(result);
      toast("持仓分析已提交", { kind: "success", description: result.task_id });
    } catch (err) {
      const message = isServiceUnavailable(err) ? "分析服务暂时不可用" : errorMessage(err);
      analysisError.set(message);
      toast("持仓分析提交失败", { kind: "error", description: message });
    } finally {
      analyzingSymbol.set("");
    }
  };

  const doDeleteAccount = async () => {
    const target = deletingAccount();
    if (!target || deletingBusy()) return;
    deletingBusy.set(true);
    try {
      await deletePortfolioAccount(target.id);
      toast("账户已删除", { kind: "success", description: target.name });
      if (accountId() === target.id) accountId.set(null);
      deletingAccount.set(null);
      refresh();
    } catch (err) {
      toast("删除账户失败", { kind: "error", description: errorMessage(err) });
    } finally {
      deletingBusy.set(false);
    }
  };

  const serviceError = () => {
    if (snapshot.error() && isServiceUnavailable(snapshot.error())) return snapshot.error();
    if (accounts.error() && isServiceUnavailable(accounts.error())) return accounts.error();
    if (risk.error() && isServiceUnavailable(risk.error())) return risk.error();
    return null;
  };

  const scrollRef = signal<ScrollRef | null>(null);
  return (
    <Scroll accessibilityLabel="持仓页面滚动" ref={scrollRef} class="flex-1 min-h-0" contentClass="gap-4 p-4 md:p-6">
      <PageHeader
        title="真实持仓"
        description="账户、交易流水、FIFO 成本、风险与券商 CSV 导入。"
        action={
          <View class="flex-row flex-wrap items-center gap-2">
            <Button variant="outline" onPress={() => accountDialog.set(true)} accessibilityLabel="新建账户">
              <Icon icon={Plus} size={16} class="text-current" />
              <Text class="text-sm text-current">新建账户</Text>
            </Button>
            <Button
              variant="outline"
              onPress={doRefreshFx}
              loading={fxBusy()}
              accessibilityLabel="刷新汇率"
            >
              <Icon icon={RefreshCw} size={16} class="text-current" />
              <Text class="text-sm text-current">刷新汇率</Text>
            </Button>
          </View>
        }
      />

      <If when={serviceError()}>
        <DisabledAlert title="组合不可用" onRetry={() => refresh()} />
      </If>
      <If when={accounts.error() && !isServiceUnavailable(accounts.error())}>
        <ErrorAlert title="无法加载账户" error={accounts.error()} onRetry={() => accounts.refetch()} />
      </If>
      <If when={fxError()}>
        <ErrorAlert title="汇率刷新失败" error={fxError()} onRetry={doRefreshFx} />
      </If>
      <If when={fxResult()}>
        <View class="flex-row flex-wrap items-center gap-2 rounded-(--radius-md) border border-border bg-card px-3 py-2">
          <Text class="text-xs text-foreground">
            汇率截至 {fxResult()!.as_of} · 币种对 {fxResult()!.pair_count} · 更新 {fxResult()!.updated_count} · 过期 {fxResult()!.stale_count} · 失败 {fxResult()!.error_count}
          </Text>
          <If when={!fxResult()!.refresh_enabled}>
            <Badge variant="warning">未启用{fxResult()!.disabled_reason ? `：${fxResult()!.disabled_reason}` : ""}</Badge>
          </If>
        </View>
      </If>
      <If when={analysisError()}>
        <ErrorAlert title="持仓分析提交失败" error={analysisError()} onRetry={() => analysisError.set("")} />
      </If>
      <If when={analysisResult()}>
        <View class="flex-row flex-wrap items-center gap-2 rounded-(--radius-md) border border-border bg-card px-3 py-2">
          <Badge variant="info">{analysisResult()!.status}</Badge>
          <Text class="text-xs text-foreground">
            持仓分析任务 {analysisResult()!.task_id} · {analysisResult()!.message || "已提交"}
          </Text>
        </View>
      </If>

      <View class="flex-row flex-wrap items-end gap-2 rounded-(--radius-md) border border-border bg-card p-3">
        <Field class="min-w-[176px] flex-1">
          <FieldLabel><Text>账户</Text></FieldLabel>
          <Select
            items={[{ value: "", title: "全部账户" }, ...accountList().map((item) => ({ value: String(item.id), title: item.name }))]}
            value={accountId() === null ? "" : String(accountId())}
            onChange={({ value }) => accountId.set(value ? Number(value) : null)}
            accessibilityLabel="持仓账户"
          />
        </Field>
        <Field class="min-w-[150px] flex-1">
          <FieldLabel><Text>成本法</Text></FieldLabel>
          <Select
            items={COST_METHOD_ITEMS}
            value={costMethod()}
            onChange={({ value }) => { if (value) costMethod.set(value); }}
            accessibilityLabel="成本法"
          />
        </Field>
        <If when={lastUpdated()}>
          <Text class="text-xs text-muted-foreground">更新于 {lastUpdated()}</Text>
        </If>
      </View>

      <Tabs value={tab()} onChange={({ value }) => { tab.set(value); scrollRef()?.scrollTo({ y: 0, animated: false }); }} class="min-h-0">
        <View class="flex-row flex-wrap items-center justify-between gap-2 border-b border-border">
          <TabsList variant="line" size="sm" accessibilityLabel="持仓视图">
            <TabsTrigger value="positions" selected={tab() === "positions"}>持仓与风险</TabsTrigger>
            <TabsTrigger value="trades" selected={tab() === "trades"}>交易流水</TabsTrigger>
            <TabsTrigger value="import" selected={tab() === "import"}>CSV 导入</TabsTrigger>
          </TabsList>
          <If when={tab() === "positions"}>
            <View class="flex-row items-center gap-2">
              <Button
                variant="outline"
                size="sm"
                onPress={() => refresh()}
                loading={snapshot.loading()}
                accessibilityLabel="刷新持仓"
              >
                <Icon icon={RefreshCw} size={14} class="text-current" />
                <Text class="text-sm text-current">刷新</Text>
              </Button>
              <Button variant="outline" size="sm" onPress={() => tradeDialog.set(true)} accessibilityLabel="快捷录入交易">
                <Icon icon={Plus} size={14} class="text-current" />
                <Text class="text-sm text-current">录入交易</Text>
              </Button>
            </View>
          </If>
        </View>

        <TabsContent value="positions" class="min-w-0 pt-3">
          <If when={snapshot.error() && !isServiceUnavailable(snapshot.error())}>
            <ErrorAlert title="无法加载持仓快照" error={snapshot.error()} onRetry={() => snapshot.refetch()} />
          </If>
          <If when={risk.error() && !snapshot.error() && !isServiceUnavailable(risk.error())}>
            <ErrorAlert title="无法加载风险报告" error={risk.error()} onRetry={() => risk.refetch()} />
          </If>
          <If when={snapshot.loading() && !snapshot()}>
            <LoadingCard rows={4} label="正在加载持仓" />
          </If>
          <If when={snapshot() && !snapshot.error()}>
            <PositionsTab
              snapshot={snapshot()!}
              risk={risk() ?? null}
              accounts={accountList()}
              analyzingSymbol={analyzingSymbol()}
              loading={snapshot.loading()}
              onAnalyze={doAnalyzePosition}
              onEditAccount={(account) => editingAccount.set(account)}
              onDeleteAccount={(account) => deletingAccount.set(account)}
            />
          </If>
          <If when={!snapshot() && !snapshot.loading() && !snapshot.error()}>
            <EmptyState
              icon={Briefcase}
              title="还没有持仓数据"
              description="新建账户并录入交易后，这里会展示持仓、市值与风险。"
              action={
                <Button variant="outline" size="sm" onPress={() => accountDialog.set(true)}>
                  <Icon icon={Plus} size={14} class="text-current" />
                  <Text class="text-sm text-current">新建账户</Text>
                </Button>
              }
            />
          </If>
        </TabsContent>

        <TabsContent value="trades" class="min-w-0 pt-3">
          <TradesTab
            accounts={accountList()}
            accountId={accountId()}
            onAccount={accountId.set}
            onCreate={() => tradeDialog.set(true)}
            refreshTick={refreshTick()}
            onChanged={refresh}
            onRefresh={refresh}
          />
        </TabsContent>

        <TabsContent value="import" class="min-w-0 pt-3">
          <ImportTab accounts={accountList()} accountId={accountId()} onImportDone={refresh} />
        </TabsContent>
      </Tabs>

      <AccountDialog
        open={accountDialog()}
        onClose={() => accountDialog.set(false)}
        onCreated={refresh}
      />
      <TradeDialog
        open={tradeDialog()}
        accounts={accountList()}
        defaultAccountId={accountId()}
        onClose={() => tradeDialog.set(false)}
        onCreated={refresh}
      />
      <If when={editingAccount()}>
        <AccountEditDialog
          account={editingAccount()!}
          onClose={() => editingAccount.set(null)}
          onSaved={refresh}
        />
      </If>
      <AlertDialog
        open={deletingAccount() !== null}
        onOpenChange={({ open, reason }) => {
          if (!open && reason !== "select") deletingAccount.set(null);
        }}
      >
        <AlertDialogContent size="sm">
          <AlertDialogHeader>
            <AlertDialogTitle>删除账户 {deletingAccount()?.name ?? ""}？</AlertDialogTitle>
            <AlertDialogDescription>
              账户会被停用（软删除），其历史交易与持仓记录仍保留在后端。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel accessibilityLabel="取消删除账户">取消</AlertDialogCancel>
            <AlertDialogAction accessibilityLabel="确认删除账户" onPress={doDeleteAccount} loading={deletingBusy()}>
              <Text class="text-sm text-current">确认删除</Text>
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </Scroll>
  );
}
