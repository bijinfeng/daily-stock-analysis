import { addressWrites, deliverAddress } from "./LegacyRoutesBootstrap";
import "./App";
import { host, Storage, UrlScheme } from "nsh";
import { route, routeUrl, unknownRoute, navigate, setMobileNavOpen, flushPendingNavigation } from "./src/router";
import { setEmbeddedServerAdapter, stopEmbeddedServer, startEmbeddedServer } from "./src/embedded-server";
import { API } from "./VisualResearchPages.support";

host.on("address", (data: { url: string; event?: string; reason?: string }) => {
  deliverAddress(data.url, data.event, data.reason);
});
host.on("recheck", () => {
  setEmbeddedServerAdapter({ start: async () => API, runningUrl: () => API, stop: () => {} });
  stopEmbeddedServer();
  void startEmbeddedServer();
});
host.on("navigate", (data: { id: Parameters<typeof navigate>[0]; mobile?: boolean; history?: "replace" | "push" }) => {
  if (data.mobile) setMobileNavOpen(true);
  navigate(data.id, { history: data.history });
});
host.on("flush", () => flushPendingNavigation());

// Test-only bridge: records the router state the real App currently shows and
// lets the test deliver address moves (browser back/forward/typed) that the
// headless runner cannot produce itself.
host.on("snapshot", (data: { id: string }) => {
  void Storage.setItem(
    `legacy.routes.${data.id}`,
    JSON.stringify({
      address: UrlScheme.url(),
      relative: routeUrl(),
      route: route(),
      unknown: unknownRoute(),
      writes: addressWrites,
    }),
  );
});
