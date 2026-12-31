/**
 * The page shown, kept in the address's path on the web (`/portfolio`,
 * `/backtest`), so a page can be linked and the browser's back and forward
 * move between pages. The base is wherever the site is served from (a local
 * preview, Pages, a domain of its own), found from the address at launch.
 * Native hosts have no address: the page lives in `route` alone.
 *
 * This follows the router of the official `nsh-ui` gallery: one signal holds
 * the page, the route table in `routes.ts` supplies the address segments, and
 * `UrlScheme` mirrors the signal into the address (see NSH's `UrlScheme` and
 * the gallery's `gallery/router.ts`).
 */

import { signal, UrlScheme } from "nsh";
import { ROUTE_IDS, ROUTE_SEGMENTS, type RouteId } from "./routes";

/** An address in its parts: `origin` (`https://host`) and `path`. */
function parse(url: string) {
  const m = /^([a-z][a-z0-9+.-]*:\/\/[^/?#]*)?([^?#]*)(\?[^#]*)?(#.*)?$/i.exec(url);
  return { origin: m?.[1] ?? "", path: m?.[2] || "/" };
}

let origin = "";
let base = "/";

const routeSignal = signal<RouteId>("home");
const mobileNavSignal = signal(false);
const unknownSignal = signal(false);

export const route = () => routeSignal();
export const mobileNavOpen = () => mobileNavSignal();
export const unknownRoute = () => unknownSignal();

export function setMobileNavOpen(open: boolean) {
  mobileNavSignal.set(open);
}

/** The page a path shows: its last segment when that names a page, else home. */
function idOf(path: string): RouteId {
  const last = path.split("/").filter(Boolean).pop() ?? "";
  for (const id of ROUTE_IDS) {
    const segment = ROUTE_SEGMENTS[id];
    if (segment && last === segment) return id;
  }
  return "home";
}

/** The base the site is served from: the launch path without its page segment. */
function baseOf(path: string): string {
  const segments = path.split("/").filter(Boolean);
  const last = segments[segments.length - 1] ?? "";
  if (ROUTE_IDS.some((id) => ROUTE_SEGMENTS[id] === last && last !== "")) segments.pop();
  return `/${segments.map((s) => `${s}/`).join("")}`;
}

/** The full address of page `id` (the home page is the base itself). */
function urlOf(id: RouteId): string {
  return `${origin}${base}${ROUTE_SEGMENTS[id]}`;
}

function hasKnownTail(path: string): boolean {
  const last = path.split("/").filter(Boolean).pop() ?? "";
  if (!last) return true;
  return ROUTE_IDS.some((id) => ROUTE_SEGMENTS[id] === last);
}

/** Follows an address the app did not set itself (launch, back/forward, typing). */
function follow(url: string) {
  const at = parse(url);
  origin = at.origin;
  base = baseOf(at.path);
  routeSignal.set(idOf(at.path));
  unknownSignal.set(!hasKnownTail(at.path));
}

let started = false;

/**
 * Reads the launch address once and listens to later address moves. The web
 * moves the address on back/forward and typed fragments; an `open` link (a
 * scheme the app claims, or a forward to a page of an earlier load) names a
 * page without changing the base. The `open` event is seen before the first
 * `url()` on some hosts, so it resolves the page on its own.
 */
export function initRouter() {
  if (started) return;
  started = true;
  UrlScheme.on("change", ({ url }) => follow(url));
  UrlScheme.on("open", ({ url }) => {
    const at = parse(url);
    routeSignal.set(idOf(at.path));
    unknownSignal.set(!hasKnownTail(at.path));
  });
  const url = UrlScheme.url();
  if (url) follow(url);
}

let pendingUrl: string | null = null;

/** Pushes the address of a navigation made while the mobile sheet was open,
 * after the sheet's modal layer has unwound its own history entry. */
export function flushPendingNavigation() {
  const target = pendingUrl;
  pendingUrl = null;
  if (!target) return;
  const current = UrlScheme.url();
  if (current && current !== target) {
    UrlScheme.setUrl(target, { history: "push" });
  }
}

/** Shows page `id`, as a new entry of the browser's history on the web. */
export function navigate(id: RouteId) {
  unknownSignal.set(false);
  if (id !== route()) routeSignal.set(id);
  const target = urlOf(id);
  if (mobileNavOpen()) {
    // The sheet is a modal layer that pushes a history entry of its own and
    // unwinds it with history.go(-1) when it closes; pushing the page address
    // before that would be undone. Close the sheet and push on its onClose.
    pendingUrl = target;
    mobileNavSignal.set(false);
    return;
  }
  const current = UrlScheme.url();
  // Always mirror the route into the address, even when the in-memory page
  // already changed: otherwise a reload falls back to the old path.
  if (current && current !== target) {
    UrlScheme.setUrl(target, { history: "push" });
  }
  mobileNavSignal.set(false);
}
