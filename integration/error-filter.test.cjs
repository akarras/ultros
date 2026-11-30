// Unit tests for the Sentry `beforeSend` noise filter defined in
// ../ultros-frontend/ultros-app/src/error_filter.js.
//
// The filter source references `window` and `navigator` as free
// identifiers. We load it by wrapping the source in
// `new Function('window', 'navigator', src)` and invoking it with a fresh
// fake `window` and a `navigator` carrying the User-Agent for the case.
// That mirrors how the file runs in the browser (top-level globals) while
// letting each case pick its own UA.
//
// Run with: node integration/error-filter.test.cjs
//   (or: npm --prefix integration run test:error-filter)

const test = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");

const FILTER_PATH = path.join(
  __dirname,
  "..",
  "ultros-frontend",
  "ultros-app",
  "src",
  "error_filter.js",
);
const SRC = fs.readFileSync(FILTER_PATH, "utf8");

// Load the filter with a given UA (and optional fake document) and return
// its `shouldDrop` predicate. The font-injection fingerprint reads
// `window.document.getElementsByTagName("font")`, so cases that exercise it
// pass a fake document; omitting it mirrors a browser with no <font> nodes.
function loadFilter(userAgent, documentObj) {
  const win = {};
  if (documentObj !== undefined) win.document = documentObj;
  // eslint-disable-next-line no-new-func
  const factory = new Function("window", "navigator", SRC);
  factory(win, { userAgent: userAgent || "" });
  assert.strictEqual(
    typeof win.__ultrosShouldDropEvent,
    "function",
    "error_filter.js must define window.__ultrosShouldDropEvent",
  );
  return win.__ultrosShouldDropEvent;
}

// A minimal document stand-in whose getElementsByTagName("font") reports
// `fontCount` injected <font> nodes (any other tag reports zero).
function fakeDocument(fontCount) {
  return {
    getElementsByTagName(tag) {
      return { length: tag === "font" ? fontCount : 0 };
    },
  };
}

// A richer document stand-in exposing both the injected <font> count and the
// <html> class list, so the translation-class fingerprint (html.translated-ltr
// / html.translated-rtl) can be exercised. `htmlClass` is the space-separated
// className on <html>.
function fakeDocumentEx(opts) {
  const o = opts || {};
  const fontCount = o.fontCount || 0;
  const htmlClass = o.htmlClass || "";
  const classes = htmlClass ? htmlClass.split(/\s+/) : [];
  return {
    getElementsByTagName(tag) {
      return { length: tag === "font" ? fontCount : 0 };
    },
    documentElement: {
      className: htmlClass,
      classList: {
        contains(c) {
          return classes.indexOf(c) !== -1;
        },
      },
    },
  };
}

// A stale, version-pinned Chrome UA (e.g. 108/111/112/120) — the stuck in-app
// WebView / version-pinned crawler population behind the flood.
function staleChromeUA(major) {
  return (
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 " +
    "(KHTML, like Gecko) Chrome/" +
    major +
    ".0.0.0 Safari/537.36"
  );
}

// Real Chrome/112 WebView UA from GlitchTip issue #707's request payload.
const FROZEN_CHROME_112 =
  "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 " +
  "(KHTML, like Gecko) Chrome/112.0.0.0 Safari/537.36";
// A current, non-frozen browser. Far ahead of the clock-relative stale ceiling
// so the test never rots into the stale population.
const CURRENT_CHROME =
  "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 " +
  "(KHTML, like Gecko) Chrome/999.0.0.0 Safari/537.36";
// iOS Safari UA from GlitchTip issue #8023's request payload.
const IOS_SAFARI =
  "Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) AppleWebKit/605.1.15 " +
  "(KHTML, like Gecko) Version/26.6.1 Mobile/15E148 Safari/604.1";

const HYDRATION_LOC =
  "/usr/local/cargo/registry/src/index.crates.io-1949cf8c6b5b557f/" +
  "tachys-0.2.15/src/hydration.rs:227:9";

// Where the secondary `RefCell already borrowed` cascade panics — the
// wasm-bindgen-futures executor, NOT a tachys path. Such events are only
// recognized as the hydration flood via the tachys hydration breadcrumb.
const JS_SYS_SINGLETHREAD_LOC =
  "/usr/local/cargo/registry/src/index.crates.io-1949cf8c6b5b557f/" +
  "js-sys-0.3.99/src/futures/task/singlethread.rs:142:37";

// The console breadcrumb every shape of the flood carries: the original
// hydration panic that kicked off the cascade.
const TACHYS_PANIC_BREADCRUMB = {
  category: "console",
  message: "panicked at " + HYDRATION_LOC + ":\ninternal error: entered unreachable code",
};

function rustPanic(location, extra) {
  return Object.assign(
    {
      contexts: { rust_panic: { location } },
      exception: {
        values: [
          {
            type: "RustWasmPanic",
            value: "internal error: entered unreachable code",
          },
        ],
      },
    },
    extra,
  );
}

const cases = [
  // ── Category 3: frozen-Chrome-112 translate-overlay hydration panic ──
  // This is the #707 / #2775 / #4951 / #4905 cluster. The `browser` tag
  // is derived server-side by GlitchTip from the UA, so it is ABSENT in
  // the client-side beforeSend event — the only client-visible signal is
  // the live navigator UA. No Chinese stability breadcrumb on this event.
  {
    name: "frozen Chrome 112 tachys hydration panic (no breadcrumb, no browser tag) is dropped",
    ua: FROZEN_CHROME_112,
    event: rustPanic(HYDRATION_LOC, {
      breadcrumbs: { values: [{ category: "console", message: "app run!" }] },
    }),
    expectDrop: true,
  },
  {
    name: "frozen Chrome 112 hydration panic via Chinese stability breadcrumb is dropped",
    ua: FROZEN_CHROME_112,
    event: rustPanic(HYDRATION_LOC, {
      breadcrumbs: {
        values: [{ category: "console", message: "检测页面稳定 ok" }],
      },
    }),
    expectDrop: true,
  },
  // The Sentry SDK hands beforeSend the in-flight event, whose breadcrumbs are
  // a BARE array. An array's `.values` is Array.prototype.values (a function),
  // so a lookup that tries `.values` first never sees these breadcrumbs. Every
  // case above uses the envelope `{ values: [...] }` shape, which hid that.
  {
    name: "injector breadcrumb in the SDK's bare-array shape drops a current-Chrome hydration panic",
    ua: CURRENT_CHROME,
    event: rustPanic(HYDRATION_LOC, {
      breadcrumbs: [{ category: "console", message: "检测页面稳定 ok" }],
    }),
    expectDrop: true,
  },
  {
    name: "hydration panic on a CURRENT browser with NO injected <font> is preserved (real bugs still reach GlitchTip)",
    ua: CURRENT_CHROME,
    document: fakeDocument(0),
    event: rustPanic(HYDRATION_LOC, {
      breadcrumbs: { values: [{ category: "console", message: "app run!" }] },
    }),
    expectDrop: false,
  },
  // The modern-Chrome CN-translation population that ignores the notranslate
  // trifecta: a current browser, but the live DOM has translation-injected
  // <font> wrappers. This is the #3005/#4911/#6406 flood PR #760 still missed.
  {
    name: "tachys hydration panic on a current browser WITH injected <font> (translation overlay) is dropped",
    ua: CURRENT_CHROME,
    document: fakeDocument(7),
    event: rustPanic(HYDRATION_LOC, {
      breadcrumbs: { values: [{ category: "console", message: "app run!" }] },
    }),
    expectDrop: true,
  },
  // The secondary cascade: `RefCell already borrowed` panics in the js-sys
  // executor (not a tachys path), so it is recognized only via the tachys
  // hydration breadcrumb. With injected <font> present it is the flood.
  {
    name: "RefCell-already-borrowed cascade (js-sys location) with tachys breadcrumb + injected <font> is dropped",
    ua: CURRENT_CHROME,
    document: fakeDocument(4),
    event: {
      contexts: { rust_panic: { location: JS_SYS_SINGLETHREAD_LOC } },
      exception: {
        values: [{ type: "RustWasmPanic", value: "RefCell already borrowed" }],
      },
      breadcrumbs: {
        values: [
          { category: "console", message: "app run!" },
          TACHYS_PANIC_BREADCRUMB,
          {
            category: "console",
            message: "panicked at " + JS_SYS_SINGLETHREAD_LOC + ":\nRefCell already borrowed",
          },
        ],
      },
    },
    expectDrop: true,
  },
  // Same cascade shape on a CLEAN (untranslated) page. This is NOT an
  // independent bug: the `RefCell already borrowed` in the js-sys executor is
  // the secondary cascade of the PRIMARY hydration panic (shown here by
  // TACHYS_PANIC_BREADCRUMB), which is reported as its own event carrying the
  // actionable tachys rust_panic.location and is preserved on clean browsers
  // (see the "hydration panic on a CURRENT browser ... is preserved" case
  // above). The executor twin points only at singlethread.rs — identical for
  // every panic — so it adds nothing the retained primary doesn't already show.
  // Dropped unconditionally as a redundant twin (Category 7), as the
  // RuntimeError onerror twin was in the retired Category 6 (PR #921) before
  // production moved to panic=immediate-abort, where no hook runs and the
  // onerror trap is the only report.
  {
    name: "RefCell-already-borrowed executor cascade on a clean page is dropped (redundant twin of the retained primary)",
    ua: CURRENT_CHROME,
    document: fakeDocument(0),
    event: {
      contexts: { rust_panic: { location: JS_SYS_SINGLETHREAD_LOC } },
      exception: {
        values: [{ type: "RustWasmPanic", value: "RefCell already borrowed" }],
      },
      breadcrumbs: { values: [{ category: "console", message: "app run!" }, TACHYS_PANIC_BREADCRUMB] },
    },
    expectDrop: true,
  },
  // The unhandled wasm trap that reaches window.onerror: type RuntimeError,
  // no rust_panic context at all — recognized via the tachys breadcrumb.
  {
    name: "unhandled RuntimeError unreachable (window.onerror, no rust_panic) with tachys breadcrumb + injected <font> is dropped",
    ua: CURRENT_CHROME,
    document: fakeDocument(1),
    event: {
      exception: { values: [{ type: "RuntimeError", value: "unreachable" }] },
      breadcrumbs: { values: [TACHYS_PANIC_BREADCRUMB] },
    },
    expectDrop: true,
  },
  // A non-hydration RuntimeError with injected <font> present must NOT be
  // swept up: the font fingerprint only suppresses tachys hydration panics.
  {
    name: "a non-hydration RuntimeError is preserved even when <font> is present",
    ua: CURRENT_CHROME,
    document: fakeDocument(5),
    event: {
      exception: { values: [{ type: "RuntimeError", value: "table index is out of bounds" }] },
      breadcrumbs: { values: [{ category: "console", message: "app run!" }] },
    },
    expectDrop: false,
  },

  // ── Category 3b: the stale-Chrome / crawler flood with NO visible <font> ──
  // The dominant backlog (GlitchTip #4 ≈1059, #6456 ≈40, plus the #5918/#5919
  // BLU, #4936 MCH, #224/#5392 VPR clusters and the per-URL /item/<world>/<id>
  // #65xx flood). A clean modern browser hydrates these exact URLs fine, the
  // SSR already ships the notranslate trifecta, and the population is uniformly
  // a stale, version-pinned Chrome (108/111/112/120) on data-center IPs whose
  // pre-hydration DOM mutation leaves no <font> the filter can see. PR #764's
  // single-version `Chrome/112.` check missed 108/111/120, so they leaked.
  {
    name: "stale Chrome 111 tachys hydration panic (no font, no translate class) is dropped",
    ua: staleChromeUA(111),
    document: fakeDocumentEx({ fontCount: 0 }),
    event: rustPanic(HYDRATION_LOC, {
      breadcrumbs: { values: [{ category: "console", message: "app run!" }] },
    }),
    expectDrop: true,
  },
  {
    name: "stale Chrome 108 unhandled RuntimeError unreachable (window.onerror) via tachys breadcrumb is dropped",
    ua: staleChromeUA(108),
    document: fakeDocumentEx({ fontCount: 0 }),
    event: {
      exception: { values: [{ type: "RuntimeError", value: "unreachable" }] },
      breadcrumbs: { values: [TACHYS_PANIC_BREADCRUMB] },
    },
    expectDrop: true,
  },
  {
    name: "stale Chrome 120 RefCell cascade (js-sys loc) via tachys breadcrumb, no font, is dropped",
    ua: staleChromeUA(120),
    document: fakeDocumentEx({ fontCount: 0 }),
    event: {
      contexts: { rust_panic: { location: JS_SYS_SINGLETHREAD_LOC } },
      exception: {
        values: [{ type: "RustWasmPanic", value: "RefCell already borrowed" }],
      },
      breadcrumbs: {
        values: [
          { category: "console", message: "app run!" },
          TACHYS_PANIC_BREADCRUMB,
          {
            category: "console",
            message:
              "panicked at " + JS_SYS_SINGLETHREAD_LOC + ":\nRefCell already borrowed",
          },
        ],
      },
    },
    expectDrop: true,
  },
  // Guard: a current, self-updating browser must NOT be swept up by the stale
  // check just because it hit a clean-page hydration mismatch — those are the
  // genuine bugs the filter exists to preserve.
  {
    name: "stale check does not drop a CURRENT-Chrome clean-page hydration panic (no font, no translate class)",
    ua: CURRENT_CHROME,
    document: fakeDocumentEx({ fontCount: 0 }),
    event: rustPanic(HYDRATION_LOC, {
      breadcrumbs: { values: [{ category: "console", message: "app run!" }] },
    }),
    expectDrop: false,
  },
  // Guard: the stale-Chrome drop is gated behind hydration-panic recognition,
  // so a stale-Chrome NON-hydration error still reports.
  {
    name: "stale Chrome non-hydration RuntimeError is preserved",
    ua: staleChromeUA(108),
    document: fakeDocumentEx({ fontCount: 0 }),
    event: {
      exception: {
        values: [{ type: "RuntimeError", value: "table index is out of bounds" }],
      },
      breadcrumbs: { values: [{ category: "console", message: "app run!" }] },
    },
    expectDrop: false,
  },

  // ── Category 3c: full-page translate class on <html>, injector-agnostic ──
  // Google / Chrome built-in full-page translation adds class="translated-ltr"
  // (or "translated-rtl") to <html> regardless of Chrome version or the wrapper
  // element it uses, so it catches the current-browser translation population
  // even when no <font> is visible at beforeSend.
  {
    name: "current Chrome hydration panic with html.translated-ltr (no font) is dropped",
    ua: CURRENT_CHROME,
    document: fakeDocumentEx({ fontCount: 0, htmlClass: "notranslate translated-ltr" }),
    event: rustPanic(HYDRATION_LOC, {
      breadcrumbs: { values: [{ category: "console", message: "app run!" }] },
    }),
    expectDrop: true,
  },
  {
    name: "current Chrome hydration panic with html.translated-rtl (no font) is dropped",
    ua: CURRENT_CHROME,
    document: fakeDocumentEx({ fontCount: 0, htmlClass: "translated-rtl" }),
    event: rustPanic(HYDRATION_LOC, {
      breadcrumbs: { values: [{ category: "console", message: "app run!" }] },
    }),
    expectDrop: true,
  },
  // Guard: the SSR-emitted "notranslate" class contains the substring
  // "translate" but must NOT be mistaken for an active translation.
  {
    name: "current Chrome hydration panic with only the SSR notranslate class is preserved",
    ua: CURRENT_CHROME,
    document: fakeDocumentEx({ fontCount: 0, htmlClass: "notranslate" }),
    event: rustPanic(HYDRATION_LOC, {
      breadcrumbs: { values: [{ category: "console", message: "app run!" }] },
    }),
    expectDrop: false,
  },

  // ── Category 3d: breadcrumb-INDEPENDENT recognition of the cascade ──
  // The cascade shapes (`RefCell already borrowed` in the js-sys executor, and
  // the unhandled `RuntimeError: unreachable` at window.onerror) were only ever
  // recognized via the tachys hydration *breadcrumb*. But at real client-side
  // beforeSend that breadcrumb is NOT in the array the SDK hands the filter —
  // only the explicitly-set `contexts.rust_panic` survives. Proof from prod
  // (release e59476b): on a single stale-Chrome (<=124) page-load the root
  // `internal error` panic — recognized via its tachys rust_panic location —
  // was dropped, yet the SAME load's `RefCell already borrowed` cascade leaked
  // (GlitchTip #6661 Chrome 106, #4908 Chrome 104, with no paired internal-error
  // issue). Same load => same UA => same fingerprint, so the only difference is
  // recognition: the breadcrumb prong does not fire at beforeSend. These cases
  // model that reality (no tachys breadcrumb present) and require recognition
  // from event-level signals that ARE reliably present: the js-sys executor
  // rust_panic location, and the exact RuntimeError "unreachable" value.
  {
    name: "stale Chrome RefCell cascade (js-sys loc, NO tachys breadcrumb) is dropped",
    ua: staleChromeUA(106),
    document: fakeDocumentEx({ fontCount: 0 }),
    event: {
      contexts: { rust_panic: { location: JS_SYS_SINGLETHREAD_LOC } },
      exception: {
        values: [{ type: "RustWasmPanic", value: "RefCell already borrowed" }],
      },
      breadcrumbs: { values: [{ category: "console", message: "app run!" }] },
    },
    expectDrop: true,
  },
  // Under panic=immediate-abort every prod panic is this bare trap, so the
  // synchronous check can no longer tell the hydration panic from an app
  // panic. It passes the trap on; beforeSend symbolicates it and drops it only
  // if its top frames are tachys hydration code — see
  // integration/immediate-abort-trap-filter.test.cjs.
  {
    name: "stale Chrome onerror RuntimeError unreachable (NO tachys breadcrumb) is left to the post-symbolication check",
    ua: staleChromeUA(106),
    document: fakeDocumentEx({ fontCount: 0 }),
    event: {
      exception: { values: [{ type: "RuntimeError", value: "unreachable" }] },
      breadcrumbs: { values: [{ category: "console", message: "app run!" }] },
    },
    expectDrop: false,
  },
  {
    name: "RefCell cascade (js-sys loc) with injected <font>, NO tachys breadcrumb, is dropped",
    ua: CURRENT_CHROME,
    document: fakeDocument(3),
    event: {
      contexts: { rust_panic: { location: JS_SYS_SINGLETHREAD_LOC } },
      exception: {
        values: [{ type: "RustWasmPanic", value: "RefCell already borrowed" }],
      },
      breadcrumbs: { values: [{ category: "console", message: "app run!" }] },
    },
    expectDrop: true,
  },
  // The RefCell executor cascade on a clean, current browser (no font, no
  // translate class, no stale UA, no tachys breadcrumb) — the real #6758 shape
  // (Chrome 131, no client-side translation fingerprint at all). It is dropped
  // unconditionally as a redundant twin (Category 7): its rust_panic.location
  // is the js-sys executor, so it is provably the secondary cascade, never a
  // primary fault. The genuine hydration bug it cascades from is still reported
  // via the PRIMARY `internal error` panic at the tachys location, which is
  // preserved on a clean browser (see the cases above) — so nothing actionable
  // is lost. This was the same reasoning as the retired Category 6 RuntimeError
  // twin (PR #921); that one is preserved now (see below), because under
  // panic=immediate-abort the hook never runs and the trap is the only report.
  {
    name: "RefCell executor cascade (js-sys loc) on a current clean browser is dropped (Category 7 redundant twin)",
    ua: CURRENT_CHROME,
    document: fakeDocumentEx({ fontCount: 0 }),
    event: {
      contexts: { rust_panic: { location: JS_SYS_SINGLETHREAD_LOC } },
      exception: {
        values: [{ type: "RustWasmPanic", value: "RefCell already borrowed" }],
      },
      breadcrumbs: { values: [{ category: "console", message: "app run!" }] },
    },
    expectDrop: true,
  },
  {
    name: "onerror RuntimeError unreachable on a current clean browser with no fingerprint is preserved",
    ua: CURRENT_CHROME,
    document: fakeDocumentEx({ fontCount: 0 }),
    event: {
      exception: { values: [{ type: "RuntimeError", value: "unreachable" }] },
      breadcrumbs: { values: [{ category: "console", message: "app run!" }] },
    },
    expectDrop: false,
  },

  // ── Category 6 (retired): the onerror wasm `unreachable` trap is KEPT ──
  // Production wasm is built with `panic = "immediate-abort"`: a panic runs no
  // hook and formats no message, it executes the wasm `unreachable`
  // instruction where it stands. The browser's global onerror then captures a
  // "RuntimeError: unreachable" whose frames ARE the panic site — the only
  // report that exists, symbolicated and fingerprinted by wasm_symbolicate.js.
  // It used to be dropped as the twin of a hook-reported RustWasmPanic; that
  // twin no longer exists in production, so every shape below is preserved.
  // (The injected-translation hydration flood is still caught by the gated
  // category-3 prong above, which fingerprints the injecting population.)
  {
    name: "onerror RuntimeError unreachable WITH our pkg frames is preserved on a current clean browser (was #6827; now the panic report itself)",
    ua: CURRENT_CHROME,
    document: fakeDocumentEx({ fontCount: 0 }),
    event: {
      exception: {
        values: [
          {
            type: "RuntimeError",
            value: "unreachable",
            mechanism: {
              type: "auto.browser.global_handlers.onerror",
              handled: false,
            },
            stacktrace: {
              frames: [
                { filename: "/pkg/2b494b1/ultros.js", function: "c" },
                {
                  filename:
                    "/pkg/2b494b1/ultros.wasm:wasm-function[5501]:0x5e8bff",
                  function: "?",
                },
              ],
            },
          },
        ],
      },
      breadcrumbs: { values: [{ category: "console", message: "app run!" }] },
    },
    expectDrop: false,
  },
  {
    name: "Firefox phrasing 'unreachable executed' from our wasm frame is preserved",
    ua: CURRENT_CHROME,
    document: fakeDocumentEx({ fontCount: 0 }),
    event: {
      exception: {
        values: [
          {
            type: "RuntimeError",
            value: "unreachable executed",
            stacktrace: {
              frames: [
                {
                  filename:
                    "/pkg/2b494b1/ultros.wasm:wasm-function[5501]:0x5e8bff",
                },
              ],
            },
          },
        ],
      },
    },
    expectDrop: false,
  },
  {
    name: "RuntimeError unreachable from a THIRD-PARTY wasm module (no pkg frame) is preserved",
    ua: CURRENT_CHROME,
    document: fakeDocumentEx({ fontCount: 0 }),
    event: {
      exception: {
        values: [
          {
            type: "RuntimeError",
            value: "unreachable",
            stacktrace: {
              frames: [
                {
                  filename:
                    "https://cdn.example.com/widget.wasm:wasm-function[12]:0x100",
                },
              ],
            },
          },
        ],
      },
    },
    expectDrop: false,
  },
  {
    // GlitchTip #6848 (Mediapartners-Google crawler hitting the #6831 hydration
    // panic on /item/Zeromus/34430, release 8ccc782). Same redundant onerror
    // trap as #6827 above, but the browser named EVERY wasm frame with the
    // engine-internal `wasm://wasm/<hash>:wasm-function[N]` scheme instead of the
    // `/pkg/<hash>/ultros.wasm` source-URL form — so the pkg-frame check never
    // fired and the twin leaked. A RuntimeError "unreachable" whose stack is
    // ENTIRELY wasm-module frames is a wasm abort trap; the only wasm on an
    // Ultros page is our bundle, so it is the guaranteed duplicate of the kept
    // RustWasmPanic and safe to drop.
    name: "onerror RuntimeError unreachable with ONLY wasm://wasm module frames is preserved on a clean browser (#6848 shape; crawler fleets are caught by the category-3 UA gate)",
    ua: CURRENT_CHROME,
    document: fakeDocumentEx({ fontCount: 0 }),
    event: {
      exception: {
        values: [
          {
            type: "RuntimeError",
            value: "unreachable",
            mechanism: {
              type: "auto.browser.global_handlers.onerror",
              handled: false,
            },
            stacktrace: {
              frames: [
                {
                  filename:
                    "wasm://wasm/02e8784e:wasm-function[14091]:0x844cae",
                  function: "?",
                },
                {
                  filename: "wasm://wasm/02e8784e:wasm-function[5503]:0x5eaa4c",
                  function: "?",
                },
              ],
            },
          },
        ],
      },
      breadcrumbs: { values: [{ category: "console", message: "app run!" }] },
    },
    expectDrop: false,
  },
  {
    // Over-drop guard: the all-wasm-module rule must require EVERY frame to be a
    // wasm-module frame. A stack that reaches even one third-party JS frame is
    // not provably ours (and could be a genuine error worth seeing), so it is
    // preserved — mirroring the "any app/pkg frame preserves" spirit of the
    // pkg-frame branch and category 8.
    name: "RuntimeError unreachable with a wasm://wasm frame BUT also a third-party JS frame is preserved",
    ua: CURRENT_CHROME,
    document: fakeDocumentEx({ fontCount: 0 }),
    event: {
      exception: {
        values: [
          {
            type: "RuntimeError",
            value: "unreachable",
            stacktrace: {
              frames: [
                { filename: "wasm://wasm/deadbeef:wasm-function[3]:0x40" },
                {
                  filename: "https://cdn.example.com/widget.js",
                  function: "w",
                },
              ],
            },
          },
        ],
      },
    },
    expectDrop: false,
  },
  {
    // Value-scope guard for the wasm://wasm branch: only the `unreachable` abort
    // signature is a known RustWasmPanic twin. Another wasm trap value (e.g.
    // "memory access out of bounds") from wasm://wasm frames is a distinct fault
    // with no retained copy, so it still reports.
    name: "a non-unreachable RuntimeError from only wasm://wasm frames is preserved",
    ua: CURRENT_CHROME,
    document: fakeDocumentEx({ fontCount: 0 }),
    event: {
      exception: {
        values: [
          {
            type: "RuntimeError",
            value: "memory access out of bounds",
            stacktrace: {
              frames: [
                { filename: "wasm://wasm/02e8784e:wasm-function[42]:0x1234" },
              ],
            },
          },
        ],
      },
    },
    expectDrop: false,
  },
  {
    name: "a genuine non-unreachable RuntimeError from our bundle is preserved",
    ua: CURRENT_CHROME,
    document: fakeDocumentEx({ fontCount: 0 }),
    event: {
      exception: {
        values: [
          {
            type: "RuntimeError",
            value: "memory access out of bounds",
            stacktrace: {
              frames: [{ filename: "/pkg/2b494b1/ultros.js" }],
            },
          },
        ],
      },
    },
    expectDrop: false,
  },

  // ── Category 7: the RefCell-already-borrowed executor cascade (dedup) ──
  // A handled Rust panic whose value is "RefCell already borrowed" AND whose
  // contexts.rust_panic.location is the wasm-bindgen-futures single-threaded
  // executor (js-sys .../futures/task/singlethread.rs) is never a primary,
  // actionable fault. That executor RefCell only trips "already borrowed" when
  // run() is re-entered while a panic is unwinding through a future poll, so it
  // is ALWAYS the secondary cascade of a primary panic the hook already
  // reported with its own actionable location. Dropped UNCONDITIONALLY (no
  // injecting-population fingerprint) — the retained primary keeps the bug
  // visible. This is #6758 (23k+ events), the single largest issue, the
  // RefCell twin of the per-deploy RuntimeError flood the retired Category 6
  // (PR #921) used to dedup. Scoped tightly: keyed on the executor location, so an APP-code
  // double-borrow (which panics at an app/leptos path, NOT singlethread.rs)
  // still reports, and a RefCell event with no rust_panic context is preserved.
  {
    name: "genuine APP RefCell double-borrow (leptos location, not the executor) is preserved",
    ua: CURRENT_CHROME,
    document: fakeDocumentEx({ fontCount: 0 }),
    event: {
      contexts: {
        rust_panic: {
          location:
            "/usr/local/cargo/registry/src/index.crates.io-1949cf8c6b5b557f/" +
            "reactive_graph-0.2.5/src/signal/guards.rs:120:14",
        },
      },
      exception: {
        values: [{ type: "RustWasmPanic", value: "RefCell already borrowed" }],
      },
      breadcrumbs: { values: [{ category: "console", message: "app run!" }] },
    },
    expectDrop: false,
  },
  {
    name: "RefCell already borrowed with NO rust_panic context is preserved (cannot prove it is the executor cascade)",
    ua: CURRENT_CHROME,
    document: fakeDocumentEx({ fontCount: 0 }),
    event: {
      exception: {
        values: [{ type: "RustWasmPanic", value: "RefCell already borrowed" }],
      },
      breadcrumbs: { values: [{ category: "console", message: "app run!" }] },
    },
    expectDrop: false,
  },
  {
    name: "a DIFFERENT panic value at the js-sys executor location is preserved (only the RefCell cascade is a known twin)",
    ua: CURRENT_CHROME,
    document: fakeDocumentEx({ fontCount: 0 }),
    event: {
      contexts: { rust_panic: { location: JS_SYS_SINGLETHREAD_LOC } },
      exception: {
        values: [
          { type: "RustWasmPanic", value: "some other executor invariant" },
        ],
      },
      breadcrumbs: { values: [{ category: "console", message: "app run!" }] },
    },
    expectDrop: false,
  },

  // ── Category 1: WASM/bundle fetch aborts ──
  {
    name: 'TypeError "Failed to fetch dynamically imported module" of the pkg bundle is dropped',
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value:
              "Failed to fetch dynamically imported module: " +
              "https://ultros.app/pkg/c994ea6/ultros.js",
          },
        ],
      },
    },
    expectDrop: true,
  },
  {
    name: "dynamic import failure of the pkg bundle on the www host is dropped",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value:
              "Failed to fetch dynamically imported module: " +
              "https://www.ultros.app/pkg/c994ea6/ultros.js",
          },
        ],
      },
    },
    expectDrop: true,
  },
  {
    name: "bare Failed to fetch from a pkg-bundle stack frame is dropped",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "Failed to fetch",
            stacktrace: {
              frames: [{ filename: "/pkg/c994ea6/ultros.js" }],
            },
          },
        ],
      },
    },
    expectDrop: true,
  },
  {
    name: "WebAssembly compilation aborted is dropped",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "WebAssembly compilation aborted: aborted",
          },
        ],
      },
    },
    expectDrop: true,
  },
  {
    name: "dynamic import failure of a NON-pkg (third-party) module is preserved",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value:
              "Failed to fetch dynamically imported module: " +
              "https://cdn.example.com/widget.js",
          },
        ],
      },
    },
    expectDrop: false,
  },
  {
    name: "bare Failed to fetch from an API call (non-pkg frame) is preserved",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "Failed to fetch",
            stacktrace: {
              frames: [{ filename: "https://ultros.app/api/v1/listings" }],
            },
          },
        ],
      },
    },
    expectDrop: false,
  },
  {
    name: 'WebKit frameless unhandled "Load failed" (wasm bundle fetch) is dropped',
    ua: IOS_SAFARI,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "Load failed",
            mechanism: {
              type: "auto.browser.global_handlers.onunhandledrejection",
              handled: false,
            },
          },
        ],
      },
    },
    expectDrop: true,
  },
  {
    name: 'WebKit frameless unhandled "Importing a module script failed." is dropped',
    ua: IOS_SAFARI,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "Importing a module script failed.",
            mechanism: {
              type: "auto.browser.global_handlers.onunhandledrejection",
              handled: false,
            },
          },
        ],
      },
    },
    expectDrop: true,
  },
  {
    name: 'WebKit "Load failed" with an app stack frame is preserved',
    ua: IOS_SAFARI,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "Load failed",
            stacktrace: {
              frames: [{ filename: "https://ultros.app/api/v1/listings" }],
            },
            mechanism: {
              type: "auto.browser.global_handlers.onunhandledrejection",
              handled: false,
            },
          },
        ],
      },
    },
    expectDrop: false,
  },
  {
    name: 'a manually captured (handled) frameless "Load failed" is preserved',
    ua: IOS_SAFARI,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "Load failed",
            mechanism: { type: "generic", handled: true },
          },
        ],
      },
    },
    expectDrop: false,
  },

  // ── Category 2: injected document TypeError ──
  {
    name: "injected HTMLDocument.c document TypeError is dropped",
    ua: FROZEN_CHROME_112,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "Cannot read properties of undefined (reading 'document')",
            stacktrace: { frames: [{ function: "HTMLDocument.c" }] },
          },
        ],
      },
    },
    expectDrop: true,
  },

  // ── Category 4: empty (undefined/null) promise rejections ──
  {
    name: "Non-Error promise rejection with value undefined is dropped",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "UnhandledRejection",
            value: "Non-Error promise rejection captured with value: undefined",
          },
        ],
      },
    },
    expectDrop: true,
  },
  {
    name: "Non-Error promise rejection with value null is dropped",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "UnhandledRejection",
            value: "Non-Error promise rejection captured with value: null",
          },
        ],
      },
    },
    expectDrop: true,
  },
  // Lightpanda (headless scraping engine, AWS egress) rejects its own aborted
  // fetches with a frameless `TypeError: Abort` when it tears the page down —
  // no real browser uses that message. GlitchTip #8066, #8067, #8068.
  {
    name: "Frameless unhandled-rejection 'TypeError: Abort' (Lightpanda teardown) is dropped",
    ua: "Lightpanda/1.0",
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "Abort",
            mechanism: {
              type: "auto.browser.global_handlers.onunhandledrejection",
              handled: false,
            },
          },
        ],
      },
    },
    expectDrop: true,
  },
  // Same engine, failed (not aborted) fetch: frameless `TypeError: fetch
  // error`. Real browsers say "Failed to fetch" / "Load failed" /
  // "NetworkError when attempting to fetch resource.". GlitchTip #8163.
  {
    name: "Frameless unhandled-rejection 'TypeError: fetch error' (Lightpanda) is dropped",
    ua: "Lightpanda/1.0",
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "fetch error",
            mechanism: {
              type: "auto.browser.global_handlers.onunhandledrejection",
              handled: false,
            },
          },
        ],
      },
    },
    expectDrop: true,
  },
  // Category 12: an AbortError rejection nobody listened for. Firefox's
  // no-reason abort message, ~15 ms after a side-nav click. GlitchTip #8170,
  // #8171.
  {
    name: "Frameless unhandled-rejection AbortError (Firefox, aborted on navigation) is dropped",
    ua: "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:160.0) Gecko/20100101 Firefox/160.0",
    event: {
      exception: {
        values: [
          {
            type: "AbortError",
            value: "The operation was aborted. ",
            mechanism: { type: "auto.browser.global_handlers.onunhandledrejection", handled: false },
          },
        ],
      },
    },
    expectDrop: true,
  },
  {
    name: "Frameless unhandled-rejection AbortError (Chrome no-reason abort) is dropped",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "AbortError",
            value: "signal is aborted without reason",
            mechanism: { type: "auto.browser.global_handlers.onunhandledrejection", handled: false },
          },
        ],
      },
    },
    expectDrop: true,
  },
  // Category 13: an error raised entirely inside a browser extension's or an
  // injected script's code. GlitchTip #8172 (34 events, a Chrome extension's
  // XHR hook on /flip-finder) and #8173 (a scraper's injected `app.js`).
  {
    name: "Unhandled rejection entirely inside a chrome-extension:// script is dropped",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "Cannot read properties of undefined (reading 'M_ID')",
            mechanism: { type: "auto.browser.global_handlers.onunhandledrejection", handled: false },
            stacktrace: {
              frames: [
                {
                  filename: "chrome-extension://eppiocemhmnlbhjplcgkofciiegomcon/executors/200.js",
                  function: "XMLHttpRequest.<anonymous>",
                  lineno: 1,
                },
                {
                  filename: "chrome-extension://eppiocemhmnlbhjplcgkofciiegomcon/executors/200.js",
                  function: "h",
                  lineno: 1,
                },
              ],
            },
          },
        ],
      },
    },
    expectDrop: true,
  },
  {
    name: "Error inside a moz-extension:// script is dropped",
    ua: "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:160.0) Gecko/20100101 Firefox/160.0",
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "e is null",
            mechanism: { type: "auto.browser.global_handlers.onerror", handled: false },
            stacktrace: {
              frames: [{ filename: "moz-extension://1b2c3d4e-0000-4000-8000-000000000000/content.js", function: "run" }],
            },
          },
        ],
      },
    },
    expectDrop: true,
  },
  {
    name: "Error in an injected script with a bare relative filename (app.js) is dropped",
    ua: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/118.0.0.0 Safari/537.36",
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "window[eFuncName] is not a function",
            mechanism: { type: "auto.browser.browserapierrors.setTimeout", handled: false },
            stacktrace: {
              frames: [{ filename: "app.js", abs_path: "app.js", function: "?", lineno: 17, colno: 42 }],
            },
          },
        ],
      },
    },
    expectDrop: true,
  },
  {
    name: "Extension frame calling into the pkg bundle is preserved",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "Cannot read properties of undefined (reading 'x')",
            mechanism: { type: "auto.browser.global_handlers.onerror", handled: false },
            stacktrace: {
              frames: [
                { filename: "chrome-extension://abcdefghijklmnop/inject.js", function: "hook" },
                { filename: "https://ultros.app/pkg/8217061/ultros.js", function: "e" },
              ],
            },
          },
        ],
      },
    },
    expectDrop: false,
  },
  {
    name: "Error with only an ultros.app page frame (inline script) is preserved",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "x is not a function",
            mechanism: { type: "auto.browser.global_handlers.onerror", handled: false },
            stacktrace: {
              frames: [{ filename: "https://ultros.app/item/Zalera/8005", function: "?" }],
            },
          },
        ],
      },
    },
    expectDrop: false,
  },
  {
    name: "Only <anonymous> frames (nothing proves an extension) is preserved",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "x is not a function",
            mechanism: { type: "auto.browser.global_handlers.onerror", handled: false },
            stacktrace: {
              frames: [{ filename: "<anonymous>", abs_path: "<anonymous>", function: "?" }],
            },
          },
        ],
      },
    },
    expectDrop: false,
  },
  // Category 11: a scraper served an emptied module body. The hydration
  // bootstrap's `mod.default(...)` then finds no default export. The only
  // frame is the inline bootstrap on the page itself. GlitchTip #8166-#8169.
  {
    name: "Hydration bootstrap 'mod.default is not a function' (stubbed ultros.js) is dropped",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "mod.default is not a function",
            mechanism: {
              type: "auto.browser.global_handlers.onunhandledrejection",
              handled: false,
            },
            stacktrace: {
              frames: [
                {
                  filename:
                    "https://ultros.app/item/%E5%A4%AA%E9%98%B3%E6%B5%B7%E5%B2%B8/19524?lang=cn",
                  function: "?",
                  lineno: 1435,
                  colno: 16,
                },
              ],
            },
          },
        ],
      },
    },
    expectDrop: true,
  },
  {
    name: "'mod.default is not a function' with a pkg-bundle frame is preserved",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "mod.default is not a function",
            mechanism: {
              type: "auto.browser.global_handlers.onunhandledrejection",
              handled: false,
            },
            stacktrace: {
              frames: [
                { filename: "https://ultros.app/pkg/8217061/ultros.js", function: "e" },
              ],
            },
          },
        ],
      },
    },
    expectDrop: false,
  },
  {
    name: "Handled 'mod.default is not a function' (not the bootstrap rejection) is preserved",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "mod.default is not a function",
            mechanism: { type: "generic", handled: true },
          },
        ],
      },
    },
    expectDrop: false,
  },
  // ultros.js linking an emptied snippet module. GlitchTip #8165.
  {
    name: "Missing named export from an emptied ./snippets/ultros-* module is dropped",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "SyntaxError",
            value:
              "The requested module './snippets/ultros-app-f848e9b19e56e516/../../ultros/static/recipe-worker-client.mjs' does not provide an export named 'planRecipe'",
            mechanism: {
              type: "auto.browser.global_handlers.onunhandledrejection",
              handled: false,
            },
          },
        ],
      },
    },
    expectDrop: true,
  },
  {
    name: "Missing named export from a non-Ultros module is preserved",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "SyntaxError",
            value:
              "The requested module 'https://cdn.example.com/lib.mjs' does not provide an export named 'thing'",
            mechanism: {
              type: "auto.browser.global_handlers.onunhandledrejection",
              handled: false,
            },
          },
        ],
      },
    },
    expectDrop: false,
  },
  // A module body cut off mid-source: its import() rejects while parsing.
  // Reproduced in Chrome by importing a truncated wasm-bindgen entry module.
  // GlitchTip #8176-#8266.
  {
    name: "Frameless 'SyntaxError: Unexpected end of input' rejection (truncated module) is dropped",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "SyntaxError",
            value: "Unexpected end of input",
            mechanism: {
              type: "auto.browser.global_handlers.onunhandledrejection",
              handled: false,
            },
          },
        ],
      },
    },
    expectDrop: true,
  },
  {
    name: "'Unexpected end of input' with a stack frame is preserved",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "SyntaxError",
            value: "Unexpected end of input",
            mechanism: {
              type: "auto.browser.global_handlers.onunhandledrejection",
              handled: false,
            },
            stacktrace: {
              frames: [{ filename: "https://ultros.app/retainers/listings/1", function: "?" }],
            },
          },
        ],
      },
    },
    expectDrop: false,
  },
  {
    name: "'Unexpected end of input' reaching onerror is preserved",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "SyntaxError",
            value: "Unexpected end of input",
            mechanism: { type: "auto.browser.global_handlers.onerror", handled: false },
          },
        ],
      },
    },
    expectDrop: false,
  },
  {
    name: "Frameless 'Unexpected end of JSON input' rejection is preserved",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "SyntaxError",
            value: "Unexpected end of JSON input",
            mechanism: {
              type: "auto.browser.global_handlers.onunhandledrejection",
              handled: false,
            },
          },
        ],
      },
    },
    expectDrop: false,
  },
  {
    name: "Frameless 'TypeError: Failed to fetch' rejection from a real browser is preserved",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "Failed to fetch",
            mechanism: {
              type: "auto.browser.global_handlers.onunhandledrejection",
              handled: false,
            },
          },
        ],
      },
    },
    expectDrop: false,
  },
  {
    name: "AbortError rejection with an Ultros stack frame is preserved",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "AbortError",
            value: "signal is aborted without reason",
            mechanism: { type: "auto.browser.global_handlers.onunhandledrejection", handled: false },
            stacktrace: {
              frames: [
                {
                  filename: "https://www.ultros.app/pkg/abc1234/ultros.js",
                  function: "eF",
                },
              ],
            },
          },
        ],
      },
    },
    expectDrop: false,
  },
  {
    name: "Frameless AbortError reported via onerror (not a rejection) is preserved",
    ua: "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:160.0) Gecko/20100101 Firefox/160.0",
    event: {
      exception: {
        values: [
          {
            type: "AbortError",
            value: "The operation was aborted. ",
            mechanism: { type: "auto.browser.global_handlers.onerror", handled: false },
          },
        ],
      },
    },
    expectDrop: false,
  },
  {
    name: "Frameless unhandled-rejection DOMException of another type is preserved",
    ua: "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:160.0) Gecko/20100101 Firefox/160.0",
    event: {
      exception: {
        values: [
          {
            type: "NotAllowedError",
            value: "The request is not allowed by the user agent or the platform in the current context.",
            mechanism: { type: "auto.browser.global_handlers.onunhandledrejection", handled: false },
          },
        ],
      },
    },
    expectDrop: false,
  },
  {
    name: "'TypeError: Abort' with an Ultros stack frame is preserved",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "Abort",
            mechanism: {
              type: "auto.browser.global_handlers.onunhandledrejection",
              handled: false,
            },
            stacktrace: {
              frames: [
                {
                  filename: "https://www.ultros.app/pkg/abc1234/ultros.js",
                  function: "eF",
                },
              ],
            },
          },
        ],
      },
    },
    expectDrop: false,
  },
  {
    name: "Frameless 'TypeError: Abort' reported via onerror (not a rejection) is preserved",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "Abort",
            mechanism: { type: "auto.browser.global_handlers.onerror" },
          },
        ],
      },
    },
    expectDrop: false,
  },
  {
    name: "Non-Error promise rejection carrying a real object is preserved",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "UnhandledRejection",
            value:
              "Non-Error promise rejection captured with value: [object Object]",
          },
        ],
      },
    },
    expectDrop: false,
  },

  // ── Category 1 (cont.): streaming WASM compile failures of our bundle ──
  // A non-OK HTTP response for the .wasm (a stale chunk 404 in the seconds
  // after a deploy) surfaces as a compile TypeError; a truncated download
  // surfaces as a CompileError. Both are network / deploy-race noise, never an
  // actionable code bug. GlitchTip #6755, #6762, #6763, #6764, #6766, #6767.
  {
    name: "WASM compile TypeError 'HTTP status code is not ok' (stale chunk after deploy) is dropped",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value:
              "Failed to execute 'compile' on 'WebAssembly': HTTP status code is not ok",
          },
        ],
      },
    },
    expectDrop: true,
  },
  {
    name: "WASM CompileError 'extends past end of the module' (truncated download) is dropped",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "CompileError",
            value:
              'WebAssembly.instantiateStreaming(): section (code 10, "Code") ' +
              "extends past end of the module (length 10426626, remaining bytes " +
              "10359267) @+126488",
          },
        ],
      },
    },
    expectDrop: true,
  },
  {
    name: "WASM CompileError 'reached end while decoding' (truncated mid-header) is dropped",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "CompileError",
            value:
              "WebAssembly.instantiateStreaming(): reached end while decoding " +
              "section length @+16446385",
          },
        ],
      },
    },
    expectDrop: true,
  },
  // The glue's own non-OK status check on the .wasm fetch (edge shedding a
  // crawler burst, or a deploy restart). GlitchTip #7998, #7999.
  {
    name: "glue 'failed to fetch Wasm: 503' for our pkg bundle is dropped",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "Error",
            value:
              "failed to fetch Wasm: 503 Service Unavailable fetching " +
              "'https://ultros.app/pkg/aadb88c/ultros.wasm'",
            stacktrace: {
              frames: [
                { filename: "/pkg/aadb88c/ultros.js", function: "Module.ex" },
                { filename: "/pkg/aadb88c/ultros.js", function: "ek" },
              ],
            },
          },
        ],
      },
    },
    expectDrop: true,
  },
  // Guard: the same message for a wasm that is not our bundle still reports.
  {
    name: "'failed to fetch Wasm' for a non-Ultros wasm is preserved",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "Error",
            value:
              "failed to fetch Wasm: 404 Not Found fetching " +
              "'https://ultros.app/static/other.wasm'",
          },
        ],
      },
    },
    expectDrop: false,
  },
  // An engine predating a wasm proposal the build uses (reference types on
  // Chrome 90 / Android 5). GlitchTip #8000.
  {
    name: "WASM CompileError 'enable with --experimental-wasm-reftypes' (unsupported engine) is dropped",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "CompileError",
            value:
              "WebAssembly.instantiateStreaming(): invalid value type 'externref', " +
              "enable with --experimental-wasm-reftypes @+121",
          },
        ],
      },
    },
    expectDrop: true,
  },
  // Guard: a CompileError that is NOT a truncation (e.g. a genuinely corrupt
  // build we shipped) must still report — that is a real bug worth seeing.
  {
    name: "a non-truncation WASM CompileError is preserved",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "CompileError",
            value:
              "WebAssembly.compile(): function body must end with END opcode @+1234",
          },
        ],
      },
    },
    expectDrop: false,
  },

  // ── Category 5: stripped leptos streaming-hydration bootstrap ──
  // The SSR shell ALWAYS emits window.__RESOLVED_RESOURCES / __INCOMPLETE_CHUNKS
  // / __PENDING_RESOURCES / __SERIALIZED_ERRORS (verified in the served HTML of
  // the failing /item/<world>/<id> URLs), and they are read only by leptos's
  // generated wasm-bindgen static accessors, never by app code. So a
  // "ReferenceError: <name> is not defined" can only mean a proxy stripped or
  // truncated the streamed bootstrap before the wasm hydrated — the same
  // translation-proxy population behind the tachys flood. GlitchTip #6620,
  // #6667, #6760, #6761.
  {
    name: "ReferenceError __RESOLVED_RESOURCES not defined from the pkg accessor is dropped",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "ReferenceError",
            value: "__RESOLVED_RESOURCES is not defined",
            stacktrace: {
              frames: [
                { filename: "/pkg/a2d6028/ultros.js", function: "c" },
                {
                  filename: "/pkg/a2d6028/ultros.js",
                  function:
                    "__wbg_static_accessor___RESOLVED_RESOURCES_64c55267f5301918",
                },
              ],
            },
          },
        ],
      },
    },
    expectDrop: true,
  },
  {
    name: "ReferenceError __INCOMPLETE_CHUNKS not defined from the pkg accessor is dropped",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "ReferenceError",
            value: "__INCOMPLETE_CHUNKS is not defined",
            stacktrace: {
              frames: [
                {
                  filename: "/pkg/a2d6028/ultros.js",
                  function:
                    "__wbg_static_accessor___INCOMPLETE_CHUNKS_69295e643f835e34",
                },
              ],
            },
          },
        ],
      },
    },
    expectDrop: true,
  },
  {
    name: "ReferenceError __PENDING_RESOURCES not defined (accessor fn, no pkg filename) is dropped",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "ReferenceError",
            value: "__PENDING_RESOURCES is not defined",
            stacktrace: {
              frames: [
                { function: "__wbg_static_accessor___PENDING_RESOURCES_abc123" },
              ],
            },
          },
        ],
      },
    },
    expectDrop: true,
  },
  {
    name: "ReferenceError __SERIALIZED_ERRORS not defined with NO frames falls back to value match and is dropped",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "ReferenceError",
            value: "__SERIALIZED_ERRORS is not defined",
          },
        ],
      },
    },
    expectDrop: true,
  },
  // Guard: a same-named global thrown from a THIRD-PARTY (non-pkg) script must
  // NOT be swept up — the bundle scoping keeps it narrow.
  {
    name: "ReferenceError __RESOLVED_RESOURCES from a third-party (non-pkg) frame is preserved",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "ReferenceError",
            value: "__RESOLVED_RESOURCES is not defined",
            stacktrace: {
              frames: [
                {
                  filename: "https://cdn.example.com/widget.js",
                  function: "init",
                },
              ],
            },
          },
        ],
      },
    },
    expectDrop: false,
  },
  // Guard: an ordinary application ReferenceError from our own bundle must
  // always report — only the leptos hydration globals are matched.
  {
    name: "a genuine application ReferenceError from the pkg bundle is preserved",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "ReferenceError",
            value: "someAppHelper is not defined",
            stacktrace: {
              frames: [{ filename: "/pkg/a2d6028/ultros.js", function: "c" }],
            },
          },
        ],
      },
    },
    expectDrop: false,
  },

  // ── Category 8: third-party analytics / ads / CDN-telemetry script noise ──
  // The Cloudflare Web Analytics beacon throwing on an ancient browser that
  // lacks Array.prototype.at — GlitchTip #6836 (Chrome 90 / Android 5). All
  // frames live on static.cloudflareinsights.com (host carried in absPath; the
  // filename is path-only). Not our code, not fixable here.
  {
    name: "Cloudflare Web Analytics beacon TypeError (all frames third-party) is dropped",
    ua:
      "Mozilla/5.0 (Linux; Android 5.0; SM-G900P Build/LRX21T) " +
      "AppleWebKit/537.36 (KHTML, like Gecko) Chrome/90.0.4430.93 " +
      "Mobile Safari/537.36",
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "t.entries.at is not a function",
            mechanism: {
              type: "auto.browser.global_handlers.onerror",
              handled: false,
            },
            stacktrace: {
              frames: [
                {
                  filename: "/beacon.min.js/v4513226cdae34746b4dedf0b4dfa099e",
                  absPath:
                    "https://static.cloudflareinsights.com/beacon.min.js/v4513226cdae34746b4dedf0b4dfa099e",
                  function: "o",
                },
                {
                  filename: "/beacon.min.js/v4513226cdae34746b4dedf0b4dfa099e",
                  absPath:
                    "https://static.cloudflareinsights.com/beacon.min.js/v4513226cdae34746b4dedf0b4dfa099e",
                  function: "B",
                },
              ],
            },
          },
        ],
      },
    },
    expectDrop: true,
  },
  // A gtag / Google-Analytics onerror whose whole stack is on Google
  // analytics hosts — likewise unactionable external noise.
  {
    name: "a gtag / Google-Analytics onerror (all frames third-party) is dropped",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "Cannot read properties of null (reading 'v')",
            stacktrace: {
              frames: [
                {
                  filename: "/gtag/js",
                  absPath:
                    "https://www.googletagmanager.com/gtag/js?id=G-WYVZLM39M3",
                  function: "?",
                },
                {
                  filename: "/g/collect",
                  absPath: "https://www.google-analytics.com/g/collect",
                  function: "?",
                },
              ],
            },
          },
        ],
      },
    },
    expectDrop: true,
  },
  // Cloudflare's bot-management precursor script, injected into our HTML at
  // the edge and served on OUR origin under /cdn-cgi/. Some visitors get an
  // HTML challenge/block page instead of JS, so it throws at line 1 col 2 —
  // GlitchTip #7996 (24k events). The edge answers /cdn-cgi/ itself; never ours.
  {
    name: "Cloudflare /cdn-cgi/ challenge-platform SyntaxError on our origin is dropped",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "SyntaxError",
            value: "Unexpected token '<'",
            mechanism: {
              type: "auto.browser.global_handlers.onerror",
              handled: false,
            },
            stacktrace: {
              frames: [
                {
                  filename:
                    "https://www.ultros.app/cdn-cgi/challenge-platform/scripts/precursor/main.js",
                  function: "?",
                  lineno: 1,
                  colno: 2,
                },
              ],
            },
          },
        ],
      },
    },
    expectDrop: true,
  },
  // The same shape as GlitchTip stores it (path-only filename + absPath).
  {
    name: "a /cdn-cgi/ frame given as a bare path + absPath is dropped",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "SyntaxError",
            value: "Unexpected token '<'",
            stacktrace: {
              frames: [
                {
                  filename: "/cdn-cgi/challenge-platform/scripts/precursor/main.js",
                  absPath:
                    "https://www.ultros.app/cdn-cgi/challenge-platform/scripts/precursor/main.js",
                  function: "?",
                },
              ],
            },
          },
        ],
      },
    },
    expectDrop: true,
  },
  // SAFETY: `cdn-cgi` anywhere other than the start of the path (an item page
  // or our own bundle) is not a Cloudflare edge script and must still report.
  {
    name: "a frame whose path merely CONTAINS cdn-cgi (not at the root) is preserved",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "SyntaxError",
            value: "Unexpected token '<'",
            stacktrace: {
              frames: [
                {
                  filename: "https://www.ultros.app/item/cdn-cgi/4790",
                  function: "?",
                },
              ],
            },
          },
        ],
      },
    },
    expectDrop: false,
  },
  // SAFETY: a /cdn-cgi/ frame plus one of OUR pkg frames is preserved.
  {
    name: "a /cdn-cgi/ frame + an app/pkg frame is preserved",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "x is not a function",
            stacktrace: {
              frames: [
                {
                  filename:
                    "https://www.ultros.app/cdn-cgi/challenge-platform/scripts/precursor/main.js",
                  function: "?",
                },
                {
                  filename: "https://www.ultros.app/pkg/d09d761/ultros.js",
                  function: "J",
                },
              ],
            },
          },
        ],
      },
    },
    expectDrop: false,
  },
  // The Cloudflare beacon calling addEventListener on a page where a headless
  // crawler (UA "pc", Baidu referer, `[jshost]` console breadcrumbs) had
  // monkey-patched it with an injected `addEL_hook` — GlitchTip #7971. The two
  // innermost frames are the crawler's eval'd hook, reported as `<anonymous>`
  // (no URL: CDP / eval-injected code, never an Ultros script). Every other
  // frame is on the beacon host, so it is still external noise.
  {
    name: "a beacon error thrown inside a crawler's injected <anonymous> hook is dropped",
    ua: "pc",
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "Cannot read properties of null (reading 'tagName')",
            mechanism: {
              type: "auto.browser.global_handlers.onerror",
              handled: false,
            },
            stacktrace: {
              frames: [
                {
                  filename: "/beacon.min.js/v31edd6df95cf4e85bb4c19e7a9bdbcba1788362987495",
                  absPath:
                    "https://static.cloudflareinsights.com/beacon.min.js/v31edd6df95cf4e85bb4c19e7a9bdbcba1788362987495",
                  function: "?",
                },
                {
                  filename: "/beacon.min.js/v31edd6df95cf4e85bb4c19e7a9bdbcba1788362987495",
                  absPath:
                    "https://static.cloudflareinsights.com/beacon.min.js/v31edd6df95cf4e85bb4c19e7a9bdbcba1788362987495",
                  function: "F",
                },
                {
                  filename: "<anonymous>",
                  absPath: "<anonymous>",
                  function: "top.addEventListener",
                },
                {
                  filename: "<anonymous>",
                  absPath: "<anonymous>",
                  function: "addEL_hook",
                },
              ],
            },
          },
        ],
      },
    },
    expectDrop: true,
  },
  // Baidu's render crawler (UA "android", Baidu referer) eval-injects hooks
  // around addEventListener / history / onerror and logs each hooked call as a
  // `[jshost]\t<api>\t...` console line. Its addEventListener hook throws, so
  // leptos_hotkeys' `add_event_listener_with_callback(..).expect(..)` panics
  // and traps (GlitchTip #8159). The stuck borrow it leaves then traps a second
  // time in `RefCell::borrow_mut` (#8160). Neither reproduces in a real browser.
  {
    name: "a bare wasm trap on a page instrumented by the [jshost] crawler is dropped",
    ua: "android",
    event: {
      exception: {
        values: [
          {
            type: "RuntimeError",
            value: "unreachable",
            mechanism: { type: "auto.browser.global_handlers.onerror", handled: false },
            stacktrace: {
              frames: [
                { filename: "/pkg/0a7e6a5/ultros.js", function: "c" },
                { filename: "/pkg/0a7e6a5/ultros.wasm:wasm-function[49805]:0xcf499b", function: "?" },
                { filename: "/pkg/0a7e6a5/ultros.wasm:wasm-function[5640]:0x523187", function: "?" },
              ],
            },
          },
        ],
      },
      breadcrumbs: [
        { category: "console", message: "[jshost]\twindow.onpopstate\tKCk9Pnt9\t\tRXJyb3I6IEdFVEpTVVJM" },
        { category: "console", message: "onerror,Uncaught TypeError: Cannot read properties of null (reading 'tagName')::::675" },
        { category: "console", message: "app run!" },
      ],
    },
    expectDrop: true,
  },
  {
    name: "a symbolicated app panic on a [jshost]-instrumented page is dropped (envelope shape)",
    ua: "android",
    event: {
      exception: {
        values: [
          {
            type: "RuntimeError",
            value: "unreachable in <core::cell::RefCell<_>>::borrow_mut",
            stacktrace: {
              frames: [
                { filename: "/pkg/0a7e6a5/ultros.wasm:wasm-function[48191]:0xcd6db7", function: "?" },
              ],
            },
          },
        ],
      },
      breadcrumbs: {
        values: [{ category: "console", message: "[jshost]\treplacestate\tL2l0ZW0=\t\t" }],
      },
    },
    expectDrop: true,
  },
  // SAFETY: the tag must be the crawler logger's exact line prefix. An app
  // log that merely mentions "[jshost]" (or a real user's trap with ordinary
  // breadcrumbs) still reports.
  {
    name: "a bare wasm trap whose breadcrumbs only mention [jshost] mid-line is kept",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "RuntimeError",
            value: "unreachable",
            mechanism: { type: "auto.browser.global_handlers.onerror", handled: false },
            stacktrace: {
              frames: [
                { filename: "/pkg/0a7e6a5/ultros.wasm:wasm-function[5640]:0x523187", function: "?" },
              ],
            },
          },
        ],
      },
      breadcrumbs: [
        { category: "console", message: "app run!" },
        { category: "console", message: "searching for [jshost]\tfoo" },
      ],
    },
    expectDrop: false,
  },
  // SAFETY: `<anonymous>` frames alone prove nothing about origin — at least
  // one frame must be on a known third-party host.
  {
    name: "an error whose frames are ALL <anonymous> is preserved (no third-party proof)",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "Cannot read properties of null (reading 'tagName')",
            stacktrace: {
              frames: [
                { filename: "<anonymous>", absPath: "<anonymous>", function: "a" },
                { filename: "<anonymous>", absPath: "<anonymous>", function: "b" },
              ],
            },
          },
        ],
      },
    },
    expectDrop: false,
  },
  // SAFETY: an <anonymous> hook plus a beacon frame plus one of OUR frames is
  // still a mixed stack and must report.
  {
    name: "beacon + <anonymous> + an app/pkg frame is preserved",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "x is not a function",
            stacktrace: {
              frames: [
                {
                  filename: "/pkg/97f9168/ultros.js",
                  absPath: "https://ultros.app/pkg/97f9168/ultros.js",
                  function: "c",
                },
                {
                  filename: "/beacon.min.js/v451",
                  absPath:
                    "https://static.cloudflareinsights.com/beacon.min.js/v451",
                  function: "o",
                },
                { filename: "<anonymous>", absPath: "<anonymous>", function: "addEL_hook" },
              ],
            },
          },
        ],
      },
    },
    expectDrop: false,
  },
  // SAFETY: a mixed stack that reaches even one of our own frames is a real
  // Ultros bug (a third-party callback into our code, or vice-versa) and MUST
  // report — the all-frames-third-party gate preserves it.
  {
    name: "a mixed stack with even one app/pkg frame is preserved (real Ultros bug never swept up)",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "x is not a function",
            stacktrace: {
              frames: [
                {
                  filename: "/pkg/97f9168/ultros.js",
                  absPath: "https://ultros.app/pkg/97f9168/ultros.js",
                  function: "c",
                },
                {
                  filename: "/beacon.min.js/v451",
                  absPath:
                    "https://static.cloudflareinsights.com/beacon.min.js/v451",
                  function: "o",
                },
              ],
            },
          },
        ],
      },
    },
    expectDrop: false,
  },
  // SAFETY: our own origin (ultros.app) is deliberately NOT on the third-party
  // host list, so an inline page-script error still reports.
  {
    name: "an error from an inline ultros.app page script is preserved (our origin is not third-party)",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [
          {
            type: "TypeError",
            value: "boom",
            stacktrace: {
              frames: [
                {
                  filename: "/item/Excalibur/2465",
                  absPath: "https://ultros.app/item/Excalibur/2465",
                  function: "onclick",
                },
              ],
            },
          },
        ],
      },
    },
    expectDrop: false,
  },
  // SAFETY: a frameless error carries no proof of origin — never assume
  // third-party, always preserve.
  {
    name: "a third-party-looking TypeError with NO stack frames is preserved",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [{ type: "TypeError", value: "t.entries.at is not a function" }],
      },
    },
    expectDrop: false,
  },

  // ── Genuine application errors must always survive ──
  {
    name: "a genuine application Error is preserved",
    ua: CURRENT_CHROME,
    event: {
      exception: {
        values: [{ type: "Error", value: "list rename failed: 500" }],
      },
    },
    expectDrop: false,
  },
  {
    name: "an empty event never throws and is preserved",
    ua: CURRENT_CHROME,
    event: {},
    expectDrop: false,
  },
];

for (const c of cases) {
  test(c.name, () => {
    const shouldDrop = loadFilter(c.ua, c.document);
    const dropped = shouldDrop(c.event) === true;
    assert.strictEqual(
      dropped,
      c.expectDrop,
      c.expectDrop
        ? "expected this event to be dropped as noise"
        : "expected this event to be PRESERVED (filter is over-suppressing)",
    );
  });
}

// ── contexts.dom_injection annotation (diagnostic instrumentation) ──
// __ultrosAnnotateEvent attaches a DOM-injection snapshot to hydration-class
// panics (and nothing else), so the #6831 residual flood — modern-Chrome
// injection that evades every existing fingerprint — becomes diagnosable on the
// events that still reach GlitchTip. It must never change the drop decision.

// Load the filter and return the whole fake `window`, so tests can reach
// window.__ultrosAnnotateEvent alongside window.__ultrosShouldDropEvent.
function loadWindow(userAgent, documentObj) {
  const win = {};
  if (documentObj !== undefined) win.document = documentObj;
  // eslint-disable-next-line no-new-func
  const factory = new Function("window", "navigator", SRC);
  factory(win, { userAgent: userAgent || "" });
  return win;
}

// A document stand-in exposing the surfaces domInjectionSnapshot reads: the
// injected <font> count, <html>/<body> classes, and <body>'s direct children.
function snapshotDocument(opts) {
  const o = opts || {};
  const childTags = o.bodyChildTags || [];
  return {
    getElementsByTagName(tag) {
      return { length: tag === "font" ? o.fontCount || 0 : 0 };
    },
    documentElement: { className: o.htmlClass || "" },
    body: {
      className: o.bodyClass || "",
      children: childTags.map((t) => ({ tagName: t })),
    },
  };
}

// ── Google rendering crawlers count as an injecting population (#8064) ──

test("a tachys hydration panic from Mediapartners-Google on a current Chrome is dropped", () => {
  const shouldDrop = loadFilter(
    "Mozilla/5.0 (Linux; Android 4.0.4; Galaxy Nexus Build/IMM76B) AppleWebKit/537.36 " +
      "(KHTML, like Gecko; Mediapartners-Google) Chrome/999.0.0.0 Mobile Safari/537.36",
  );
  assert.strictEqual(shouldDrop(rustPanic(HYDRATION_LOC, {})), true);
});

test("a non-hydration panic from Mediapartners-Google is kept", () => {
  const shouldDrop = loadFilter(
    "Mozilla/5.0 (KHTML, like Gecko; Mediapartners-Google) Chrome/999.0.0.0 Mobile Safari/537.36",
  );
  const APP_LOC =
    "/usr/local/cargo/registry/src/index.crates.io-1949cf8c6b5b557f/" +
    "leptos-0.8.20/src/foo.rs:10:1";
  assert.strictEqual(shouldDrop(rustPanic(APP_LOC, {})), false);
});

test("annotate attaches contexts.dom_injection to a hydration-class panic", () => {
  const win = loadWindow(
    CURRENT_CHROME,
    snapshotDocument({
      fontCount: 3,
      htmlClass: "notranslate",
      bodyClass: "notranslate injected-overlay",
      bodyChildTags: ["DIV", "X-INJECT", "SCRIPT"],
    }),
  );
  assert.strictEqual(typeof win.__ultrosAnnotateEvent, "function");
  const event = rustPanic(HYDRATION_LOC, {
    breadcrumbs: { values: [{ category: "console", message: "app run!" }] },
  });
  win.__ultrosAnnotateEvent(event);
  const snap = event.contexts.dom_injection;
  assert.ok(snap, "expected contexts.dom_injection to be attached");
  assert.strictEqual(snap.fontCount, 3);
  assert.strictEqual(snap.htmlClass, "notranslate");
  assert.strictEqual(snap.bodyClass, "notranslate injected-overlay");
  assert.deepStrictEqual(snap.bodyChildTags, ["div", "x-inject", "script"]);
  assert.strictEqual(snap.bodyChildCount, 3);
});

test("annotate leaves non-hydration events untouched", () => {
  const win = loadWindow(CURRENT_CHROME, snapshotDocument({ fontCount: 9 }));
  // An ordinary application panic — not a tachys hydration path.
  const APP_LOC =
    "/usr/local/cargo/registry/src/index.crates.io-1949cf8c6b5b557f/" +
    "leptos-0.8.20/src/foo.rs:10:1";
  const event = rustPanic(APP_LOC, {});
  win.__ultrosAnnotateEvent(event);
  assert.strictEqual(
    event.contexts.dom_injection,
    undefined,
    "non-hydration panics must not be annotated",
  );
});

test("annotate never changes the drop decision and never throws (no document)", () => {
  const win = loadWindow(CURRENT_CHROME); // no document
  const event = rustPanic(HYDRATION_LOC, {
    breadcrumbs: { values: [{ category: "console", message: "app run!" }] },
  });
  // Preserved before annotation (current browser, no injector fingerprint)...
  assert.strictEqual(win.__ultrosShouldDropEvent(event), false);
  // ...annotation runs without a document and does not throw...
  assert.doesNotThrow(() => win.__ultrosAnnotateEvent(event));
  assert.ok(event.contexts.dom_injection, "snapshot still attached (empty-ish)");
  // ...and the drop decision is unchanged.
  assert.strictEqual(win.__ultrosShouldDropEvent(event), false);
});

test("annotate is idempotent — an existing dom_injection is not overwritten", () => {
  const win = loadWindow(CURRENT_CHROME, snapshotDocument({ fontCount: 2 }));
  const event = rustPanic(HYDRATION_LOC, {
    contexts: {
      rust_panic: { location: HYDRATION_LOC },
      dom_injection: { sentinel: true },
    },
    breadcrumbs: { values: [{ category: "console", message: "app run!" }] },
  });
  win.__ultrosAnnotateEvent(event);
  assert.deepStrictEqual(event.contexts.dom_injection, { sentinel: true });
});
