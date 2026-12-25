// Runs only in MashCord's newly-created ephemeral authentication webview.
// Observe its own same-origin API Authorization header or auth response token
// after the owner logs in. Discord still performs the entire authentication/challenge/QR flow.
(() => {
  if (window !== window.top || location.origin !== "https://discord.com") return;
  const capability = "__MASHCORD_LOGIN_CAPABILITY__";
  const linuxBridge = typeof window["__mashcord_login_take_" + capability.slice(0, -1)] === "function";
  let delivered = false;
  let installId = "";
  const opened = Date.now();
  const isApi = value => {
    try {
      const url = new URL(value, location.href);
      return url.origin === "https://discord.com" && /^\/api\/v\d+\//.test(url.pathname);
    } catch { return false; }
  };
  const isAuthResponse = value => {
    try {
      const url = new URL(value, location.href);
      return url.origin === "https://discord.com" && /^\/api\/v\d+\/auth\//.test(url.pathname);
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
  const send = XMLHttpRequest.prototype.send;
  XMLHttpRequest.prototype.open = function(method, url, ...rest) {
    try {
      destinations.set(this, { api: isApi(url), auth: allowed(url), authRes: isAuthResponse(url) });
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
  XMLHttpRequest.prototype.send = function(...rest) {
    try {
      const dest = destinations.get(this);
      if (dest && dest.authRes && !delivered && typeof this.addEventListener === "function") {
        this.addEventListener("load", function() {
          try {
            if (delivered || this.status < 200 || this.status >= 300 || typeof this.responseText !== "string") return;
            const data = JSON.parse(this.responseText);
            if (data && typeof data.token === "string") deliver(data.token);
          } catch {}
        }, { once: true });
      }
    } catch {}
    return send.apply(this, rest);
  };
  const originalFetch = window.fetch;
  window.fetch = function(input, init) {
    let authRes = false;
    try {
      const target = input instanceof Request ? input.url : input;
      if (isApi(target)) {
        authRes = isAuthResponse(target);
        const auth = allowed(target);
        const headers = new Headers(init?.headers ?? (input instanceof Request ? input.headers : undefined));
        captureInstallId(headers.get("x-installation-id"));
        if (auth) deliver(headers.get("authorization"));
      }
    } catch {}
    const promise = originalFetch.apply(this, arguments);
    if (!authRes || delivered || !promise || typeof promise.then !== "function") return promise;
    return promise.then(res => {
      try {
        if (!delivered && res && res.ok && typeof res.clone === "function") {
          res.clone().json().then(data => {
            if (data && typeof data.token === "string") deliver(data.token);
          }).catch(() => {});
        }
      } catch {}
      return res;
    });
  };
})();
