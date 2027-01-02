// NSH calls this before reading #nsh-params and running the app. web.base
// configures both history-reload asset resolution and the router's mount point.
export function createHost(player) {
  // Native/headless hosts have no browser document and keep their own params.
  if (globalThis.document && player.options) {
    // Only configured bootstrap metadata establishes the mount, never the
    // requested pathname (which may be an unknown route). The module location
    // is a trusted fallback for a package served without an explicit web.base.
    const deploymentBase = new URL(player.options.baseURL ?? "./", import.meta.url).pathname;
    let served = document.getElementById("nsh-params");
    const params = served ? JSON.parse(served.textContent) : {};
    if (!served) {
      served = document.createElement("script");
      served.id = "nsh-params";
      served.type = "application/json";
      document.head.append(served);
    }
    served.textContent = JSON.stringify({ ...params, deploymentBase });
  }
  return { call(name) { throw new Error(`no host function ${name}`); } };
}
