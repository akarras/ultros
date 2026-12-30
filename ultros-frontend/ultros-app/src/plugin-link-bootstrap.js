// Runs before application startup, with third-party scripts disabled by the
// plugin document. The URL credential never reaches an HTTP URL or storage API.
(() => {
  const key = "ultros.plugin.linkUntil";
  let active;
  let capturedUntil = 0;
  let replacing = false;
  const failed = "Could not prepare the connection link. Open it again, or use the short code from your game.";
  const limited = "Too many link attempts. Wait a few minutes, then try again.";
  const expired = "This connection link is invalid or has expired. Start a new connection in game, or use its short code.";
  // Only a successful capture in this tab can continue across sign-in. The
  // marker is just an expiry, never a code, credential or account identifier.
  window.__ULTROS_TAKE_PLUGIN_LINK__ = () => {
    if (replacing) return false;
    let until = capturedUntil;
    capturedUntil = 0;
    try {
      until ||= Number(sessionStorage.getItem(key));
      sessionStorage.removeItem(key);
    } catch { /* same document only */ }
    return Date.now() < until;
  };
  function capture() {
    if (location.pathname !== "/plugin/verify" || !location.hash.startsWith("#pair=")) return false;
    const fragment = location.hash.slice(6);
    history.replaceState(history.state, "", location.pathname + location.search);
    active?.abort();
    capturedUntil = 0;
    try { sessionStorage.removeItem(key); } catch { /* manual entry after sign-in */ }
    const token = /^[A-Za-z0-9_-]{43}$/.test(fragment) ? fragment : "";
    const controller = new AbortController();
    active = controller;
    const timeout = setTimeout(() => controller.abort(), 15000);
    window.__ULTROS_PLUGIN_LINK_CAPTURE__ = fetch("/api/v1/plugin/browser/link", {
      method: "POST",
      credentials: "same-origin",
      redirect: "error",
      cache: "no-store",
      headers: { "Content-Type": "application/x-www-form-urlencoded" },
      body: "token=" + encodeURIComponent(token),
      signal: controller.signal,
    }).then(response => {
      if (controller.signal.aborted) return failed;
      if (response.status === 429) return limited;
      if (response.status === 400) return expired;
      if (response.status !== 204) return failed;
      capturedUntil = Date.now() + 300000;
      try { sessionStorage.setItem(key, String(capturedUntil)); } catch { /* same document only */ }
      return null;
    })
      .catch(() => failed)
      .finally(() => clearTimeout(timeout));
    return true;
  }
  window.__ULTROS_CAPTURE_PLUGIN_LINK__ = capture;
  if (!capture() && location.pathname === "/plugin/verify" && history.state?.pluginLinkFailure) {
    const failure = history.state.pluginLinkFailure;
    window.__ULTROS_PLUGIN_LINK_CAPTURE__ = Promise.resolve(failure === 429 ? limited : failure === 400 ? expired : failed);
  }
  addEventListener("hashchange", () => {
    if (!capture()) return;
    // Retire the old review immediately, including while the new POST is in flight.
    replacing = true;
    document.documentElement.inert = true;
    const pending = window.__ULTROS_PLUGIN_LINK_CAPTURE__;
    pending.then(error => {
      if (pending !== window.__ULTROS_PLUGIN_LINK_CAPTURE__) return;
      // Carry only a public failure category through reload. Both renderers
      // await the same capture promise before considering a pending cookie.
      const failure = error === limited ? 429 : error === expired ? 400 : error ? -1 : 0;
      history.replaceState({...history.state, pluginLinkFailure: failure}, "");
      location.reload();
    });
  });
})();
