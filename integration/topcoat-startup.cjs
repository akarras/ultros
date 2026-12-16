'use strict';

// Production inlines GlitchTip's stack-frame decoder and error filters. They
// mention .wasm in comments and regexes even on pages that never load WASM.
// Check bootstrap markers and resource URLs here. Puppeteer separately checks
// actual requests, including URLs assembled dynamically by the browser.
module.exports = function hasClassicStartup(html) {
    if (/__ULTROS_BOOTSTRAP__|\bid=["'](?:boot-progress|game-data-preload)["']/.test(html)) return true;
    const loads = /(?:<(?:link|script)\b[^>]*?\s(?:href|src)\s*=\s*["']?|\b(?:fetch|import|new\s+URL)\s*\(\s*["'`])([^\s"'`<>?#]+)/gi;
    for (const [, path] of html.matchAll(loads)) {
        if (/(?:\.(?:wasm|rkyv)|(?:^|\/)ultros\.js)(?:\.(?:gz|br|zst))?$/i.test(path)) return true;
    }
    return false;
};
