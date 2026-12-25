// Runs only in MashCord's newly-created ephemeral authentication webview.
// Observe its own same-origin API Authorization header after the owner logs in.
// Discord still performs the entire authentication/challenge/QR flow.
(() => {
  if (window !== window.top || location.origin !== "https://discord.com") return;
  const capability = "__MASHCORD_LOGIN_CAPABILITY__";
  const linuxBridge = typeof window["__mashcord_login_take_" + capability.slice(0, -1)] === "function";
  let delivered = false;
  let installId = "";
  const opened = Date.now();
  const isGatewayUrl = value => {
    try {
      return new URL(value, location.href).hostname === "gateway.discord.gg";
    } catch { return false; }
  };
  const OriginalWebSocket = window.WebSocket;
  if (typeof OriginalWebSocket === "function") {
    const inertSocket = url => ({
      CONNECTING: 0,
      OPEN: 1,
      CLOSING: 2,
      CLOSED: 3,
      readyState: 0,
      bufferedAmount: 0,
      extensions: "",
      protocol: "",
      binaryType: "blob",
      url: String(url),
      send() {},
      close() {},
      addEventListener() {},
      removeEventListener() {},
      dispatchEvent() { return false; },
    });
    function WrappedWebSocket(url, protocols) {
      if (isGatewayUrl(url)) return inertSocket(url);
      return arguments.length > 1
        ? new OriginalWebSocket(url, protocols)
        : new OriginalWebSocket(url);
    }
    WrappedWebSocket.prototype = OriginalWebSocket.prototype;
    for (const name of ["CONNECTING", "OPEN", "CLOSING", "CLOSED"]) {
      WrappedWebSocket[name] = OriginalWebSocket[name];
    }
    try {
      window.WebSocket = WrappedWebSocket;
    } catch {}
  }
  const isApi = value => {
    try {
      const url = new URL(value, location.href);
      return url.origin === "https://discord.com" && /^\/api\/v\d+\//.test(url.pathname);
    } catch { return false; }
  };
  const allowed = value => {
    try {
      const url = new URL(value, location.href);
      return url.origin === "https://discord.com"
        && /^\/api\/v\d+\//.test(url.pathname)
        && !/^\/api\/v\d+\/auth\/(login|mfa|register|verify|fingerprint|location-metadata|forgot|reset)\b/.test(url.pathname);
    } catch { return false; }
  };
  const captureInstallId = value => {
    if (linuxBridge || delivered || Date.now() - opened > 600000 || typeof value !== "string" || value === installId || !/^[\x21-\x7e]{1,256}$/.test(value)) return;
    installId = value;
    try {
      window.ipc.postMessage(capability + "i:" + installId);
    } catch {}
  };
  const deliver = value => {
    if (delivered || Date.now() - opened > 600000 || typeof value !== "string" || value.length < 16 || value.length > 2048 || /\s/.test(value)) return;
    delivered = true;
    try {
      window.ipc.postMessage(capability + (linuxBridge ? "" : "t:") + value);
    } catch {}
  };
  const destinations = new WeakMap();
  const open = XMLHttpRequest.prototype.open;
  const setHeader = XMLHttpRequest.prototype.setRequestHeader;
  XMLHttpRequest.prototype.open = function(method, url, ...rest) {
    try {
      destinations.set(this, { api: isApi(url), auth: allowed(url) });
    } catch {}
    return open.call(this, method, url, ...rest);
  };
  XMLHttpRequest.prototype.setRequestHeader = function(name, value) {
    try {
      const dest = destinations.get(this);
      if (dest) {
        const lower = String(name).toLowerCase();
        if (dest.api && lower === "x-installation-id") captureInstallId(value);
        else if (dest.auth && lower === "authorization") deliver(value);
      }
    } catch {}
    return setHeader.call(this, name, value);
  };
  const originalFetch = window.fetch;
  window.fetch = function(input, init) {
    try {
      const target = input instanceof Request ? input.url : input;
      if (isApi(target)) {
        const auth = allowed(target);
        const headers = new Headers(init?.headers ?? (input instanceof Request ? input.headers : undefined));
        captureInstallId(headers.get("x-installation-id"));
        if (auth) deliver(headers.get("authorization"));
      }
    } catch {}
    return originalFetch.apply(this, arguments);
  };
})();
