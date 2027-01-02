/**
 * The app's route table: every page's id, address segment, title and the
 * sidebar's groups. Pages are addressed by the last segment of the path
 * (`/portfolio`, `/backtest`); the home page is the base itself. Keeping the
 * table here lets the router, the shell and the tests share one source.
 */

export type RouteId =
  | "home"
  | "agent"
  | "screener"
  | "holdings"
  | "signals"
  | "backtest"
  | "alerts"
  | "data"
  | "usage"
  | "settings"
  | "login"
  | "gallery";

/** The path segment that names each page; `home` is the base itself. */
export const ROUTE_SEGMENTS: Record<RouteId, string> = {
  home: "",
  agent: "agent",
  screener: "screener",
  holdings: "portfolio",
  signals: "signals",
  backtest: "backtest",
  alerts: "alerts",
  data: "data",
  usage: "usage",
  settings: "settings",
  login: "login",
  // Internal design-system QA page: kept routable for development, off the navigation.
  gallery: "gallery",
};

export const ROUTE_IDS = Object.keys(ROUTE_SEGMENTS) as RouteId[];

/** Historical public links remain addresses for the same pages. */
export const LEGACY_ROUTE_SEGMENTS: Record<string, RouteId> = {
  chat: "agent",
  screening: "screener",
  "decision-signals": "signals",
};

export function routeIdForSegment(segment: string): RouteId | null {
  return ROUTE_IDS.find((id) => ROUTE_SEGMENTS[id] === segment)
    ?? (Object.prototype.hasOwnProperty.call(LEGACY_ROUTE_SEGMENTS, segment)
      ? LEGACY_ROUTE_SEGMENTS[segment]! : null);
}

export const ROUTE_TITLES: Record<RouteId, string> = {
  home: "今日概览",
  agent: "策略问股",
  screener: "智能选股",
  holdings: "真实持仓",
  signals: "决策信号",
  backtest: "历史回测",
  alerts: "提醒",
  data: "数据中心",
  usage: "Token 用量",
  settings: "系统设置",
  login: "登录",
  gallery: "组件画廊",
};

export type NavIcon =
  | "dashboard"
  | "bot"
  | "list-filter"
  | "briefcase"
  | "activity"
  | "history"
  | "bell"
  | "database"
  | "gauge"
  | "settings"
  | "sparkles";

export type NavLabelKey =
  | "nav.home"
  | "nav.agent"
  | "nav.screener"
  | "nav.holdings"
  | "nav.signals"
  | "nav.backtest"
  | "nav.alerts"
  | "nav.data"
  | "nav.usage"
  | "nav.settings"
  | "nav.gallery";

export interface NavItem {
  id: RouteId;
  labelKey: NavLabelKey;
  descriptionKey:
    | "nav.home.desc"
    | "nav.agent.desc"
    | "nav.screener.desc"
    | "nav.holdings.desc"
    | "nav.signals.desc"
    | "nav.backtest.desc"
    | "nav.alerts.desc"
    | "nav.data.desc"
    | "nav.usage.desc"
    | "nav.settings.desc"
    | "nav.gallery.desc";
  icon: NavIcon;
}

export interface NavSection {
  id: "research" | "portfolio" | "system";
  titleKey: "nav.section.research" | "nav.section.portfolio" | "nav.section.system";
  items: NavItem[];
}

export const NAV_SECTIONS: NavSection[] = [
  {
    id: "research",
    titleKey: "nav.section.research",
    items: [
      { id: "home", labelKey: "nav.home", descriptionKey: "nav.home.desc", icon: "dashboard" },
      { id: "agent", labelKey: "nav.agent", descriptionKey: "nav.agent.desc", icon: "sparkles" },
      { id: "screener", labelKey: "nav.screener", descriptionKey: "nav.screener.desc", icon: "list-filter" },
    ],
  },
  {
    id: "portfolio",
    titleKey: "nav.section.portfolio",
    items: [
      { id: "holdings", labelKey: "nav.holdings", descriptionKey: "nav.holdings.desc", icon: "briefcase" },
      { id: "signals", labelKey: "nav.signals", descriptionKey: "nav.signals.desc", icon: "activity" },
      { id: "backtest", labelKey: "nav.backtest", descriptionKey: "nav.backtest.desc", icon: "history" },
      { id: "alerts", labelKey: "nav.alerts", descriptionKey: "nav.alerts.desc", icon: "bell" },
    ],
  },
  {
    id: "system",
    titleKey: "nav.section.system",
    items: [
      { id: "data", labelKey: "nav.data", descriptionKey: "nav.data.desc", icon: "database" },
      { id: "usage", labelKey: "nav.usage", descriptionKey: "nav.usage.desc", icon: "gauge" },
      { id: "settings", labelKey: "nav.settings", descriptionKey: "nav.settings.desc", icon: "settings" },
    ],
  },
];
