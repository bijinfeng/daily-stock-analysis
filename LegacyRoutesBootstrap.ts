import { host, UrlScheme, type SetUrlOptions } from "nsh";

// Observe the actual registered NSH boundary. Headless openWithUrl drops schemes
// not claimed in nsh.json; these fixtures do not change production configuration.
const listeners: Record<string, ((event: { url: string; reason?: string }) => void)[]> = {};
const on = UrlScheme.on.bind(UrlScheme);
UrlScheme.on = ((event: "open" | "change", listener: (event: { url: string }) => void) => {
  (listeners[event] ??= []).push(listener);
  return on(event as "open", listener);
}) as typeof UrlScheme.on;
export const addressWrites: { url: string; history: string }[] = [];
const setUrl = UrlScheme.setUrl.bind(UrlScheme);
UrlScheme.setUrl = (url: string, options?: SetUrlOptions | null) => {
  addressWrites.push({ url, history: options?.history ?? "replace" });
  setUrl(url, options);
};
export function deliverAddress(url: string, event = "change", reason = "address") {
  // The host has already moved the address before notifying the app.
  setUrl(url);
  for (const listener of listeners[event] ?? []) listener({ url, reason });
}
const params = host.params as { url?: string } | null | undefined;
if (params?.url) setUrl(params.url);
