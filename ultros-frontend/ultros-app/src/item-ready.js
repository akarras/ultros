// First randomized landing only. The two shells run the same observer before
// hydration. A successful market read supplies the marker, never a skeleton.
(() => {
    if (!window.IntersectionObserver || !window.MutationObserver) return;
    const route = location.pathname + location.search;
    let done = false;
    function finish(result, at = performance.now()) {
        if (done) return;
        done = true;
        clearTimeout(timer);
        visible.disconnect();
        changes.disconnect();
        document.removeEventListener("visibilitychange", hidden);
        removeEventListener("pagehide", hidden);
        if (route !== location.pathname + location.search) result = "hidden";
        const ms = Math.min(60000, Math.max(0, Math.ceil(at)));
        fetch("/market-beta/item-ready", {
            method: "POST", mode: "same-origin", credentials: "same-origin",
            keepalive: true, referrerPolicy: "no-referrer",
            headers: {"Content-Type": "application/json"},
            body: JSON.stringify({result, ms})
        }).catch(() => {});
    }
    const hidden = () => finish("hidden");
    const visible = new IntersectionObserver(entries => {
        for (const entry of entries) {
            if (!entry.isIntersecting || entry.intersectionRatio < 0.5 ||
                !entry.target.isConnected || !entry.target.textContent.trim() || document.hidden) continue;
            finish(entry.target.dataset.ultrosResult, entry.time);
        }
    }, {threshold: 0.5});
    // A streamed or hydrated shell may replace a row before it paints, or
    // show only one quality on narrow screens. Observe every new candidate.
    const selector = '[data-ultros-result="price"],[data-ultros-result="empty"]';
    const changes = new MutationObserver(records => {
        for (const record of records) {
            if (record.target.matches?.(selector)) visible.observe(record.target);
            for (const node of record.addedNodes) {
                if (node.nodeType !== 1) continue;
                if (node.matches(selector)) visible.observe(node);
                for (const result of node.querySelectorAll(selector)) visible.observe(result);
            }
        }
    });
    const timer = setTimeout(() => finish("timeout"), Math.max(0, 10000 - performance.now()));
    if (document.hidden) return hidden();
    addEventListener("pagehide", hidden, {once: true});
    document.addEventListener("visibilitychange", hidden, {once: true});
    changes.observe(document, {childList:true, subtree:true});
})();
