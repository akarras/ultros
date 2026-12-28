// Use the same Runtime and entry sequence as Topcoat's browser/src/index.ts.
// The page scope also owns our DOM listeners, observers and subscriptions.
import { Runtime } from 'topcoat-runtime/browser/src/runtime';
import { PageRequest } from 'topcoat-runtime/browser/src/render/prefetch';
export { invalidatePrefetches } from 'topcoat-runtime/browser/src/render/prefetch';
export { signal, effect, flush } from './state.mjs';
import { mount as hydrate } from './signals.mjs';
export { send, template, snapshot, instantiate } from './signals.mjs';

export function start(enhance, assets) {
    const runtime = new Runtime();
    try {
        runtime.start(document);
    } catch (error) {
        // A strict CSP can disable Topcoat expressions. Leave the original
        // links and native forms available, without half-mounted controls.
        runtime.page.dispose();
        if (error.cause instanceof EvalError) return;
        throw error;
    }
    runtime.page.listenForDevRefresh();
    let mounted;
    const visits = open(runtime, assets, ready);
    browse(runtime.navigation, visits.kind);
    function ready(replaced = false) {
        const signal = runtime.page.contentScope.abortSignal;
        if (mounted === signal || signal.aborted) return;
        mounted = signal;
        const prefetch = visits.shown();
        owned = new WeakSet(document.querySelectorAll(OWNED));
        // Content-only and dev refreshes can also replace the page scope
        // without going through replaceDocument. Mount once either way.
        signal.addEventListener('abort', () => queueMicrotask(() => ready(true)), {once:true});
        // Topcoat reuses DOM nodes and signals. Restore the new server
        // defaults before enhancing controls, including on Back/Forward.
        // Leave any edits made during the initial page load alone.
        if (replaced) {
            for (const form of document.querySelectorAll('form[data-tc-browse]')) {
                if (form.popover && form.matches(':popover-open')) form.hidePopover();
                form.reset();
            }
        }
        enhance(signal, prefetch);
    }
    ready();
}

// Controls that a private page binds after replacing its own content. The
// document runtime has already bound the ones it was served with, and a second
// set of listeners would run every action twice.
const OWNED = '#tc-shopping,#tc-sync';
let owned = new WeakSet();
export function mount(panel, lifetime) {
    const control = panel.querySelector(OWNED);
    if (!control || !owned.has(control)) hydrate(panel, lifetime);
}

// Follow a script's own save, or load this page again after one that affects
// all of it, such as the home world. Falls back to an ordinary page load.
let go;
export function visit(href = location.href) {
    const url = new URL(href, location.href);
    if (go?.(url)) return;
    if (url.pathname + url.search !== location.pathname + location.search) return location.assign(url);
    history.replaceState(history.state, '', url);
    location.reload();
}

// Topcoat morphs one page into the next and keeps the signals both declare.
// That is right for a filter or a market change. A private page instead starts
// and ends clean: its forms, counts and listeners belong to one list or account.
const EMPTY = JSON.stringify({signals:{}});
function open(runtime, assets, ready) {
    const {navigation, page} = runtime;
    const {prefetches} = navigation;
    const routes = Object.entries(document.getElementById('tc-runtime')?.dataset ?? {}).flatMap(([kind, paths]) =>
        ['browse', 'private'].includes(kind) ? paths.split(' ').map(path => [kind, new RegExp('^' +
            path.split('/').map(part => part[0] === '{' ? '[^/]+' : part.replace(/[^\w-]/g, '\\$&')).join('/') + '/?$')]) : []);
    const kind = url => {
        if (url.origin !== location.origin || url.searchParams.get('full') === '1') return;
        return routes.find(([, pattern]) => pattern.test(url.pathname))?.[0];
    };
    let current, clean = false;
    const body = () => current === 'private' ? EMPTY : page.signalBody();

    // Both read the page's signals before their first await.
    for (const name of ['navigate', 'prefetch']) {
        const run = navigation[name].bind(navigation);
        navigation[name] = (...args) => {
            if (current !== 'private' && !clean) return run(...args);
            page.signalBody = () => EMPTY;
            try { return run(...args); } finally { delete page.signalBody; }
        };
    }
    const morphDocument = page.replaceDocument.bind(page);
    // On a page load the browser opens the sections around a fragment's target.
    const replaceDocument = (next, render) => {
        assets?.carry(next);
        morphDocument(next, render);
        // Apply the controls before Topcoat forces layout to restore scroll
        // and focus. The first frame then uses the final page dimensions.
        ready(true);
        const target = location.hash && document.getElementById(location.hash.slice(1));
        for (let box = target && target.closest('details'); box; box = box.parentElement.closest('details')) box.open = true;
    };
    const replace = page.replace.bind(page);
    page.replaceDocument = (next, render) => {
        // The address already names the next page.
        const fresh = clean || current === 'private' || kind(new URL(location.href)) === 'private';
        clean = false;
        if (!fresh) return replaceDocument(next, render);
        page.replace = (insert, token) => {
            delete page.replace;
            replace((scope, signals) => {
                for (const id of signals) runtime.registry.delete(id);
                signals.clear();
                document.getElementById('tc-page')?.replaceChildren();
                insert(scope, signals);
            }, token);
        };
        try { replaceDocument(next, render); } finally { delete page.replace; }
    };

    // Most links are plain anchors, so a route that starts to open in place
    // needs no change where it is linked from. Listen on the window: a script
    // that handles a link itself has cancelled the event by then.
    const plain = event => event.button === 0 && !event.defaultPrevented &&
        !event.metaKey && !event.ctrlKey && !event.shiftKey && !event.altKey;
    const anchor = event => event.target.closest?.('a[href]:not([download],[rel~=external])');
    window.addEventListener('click', event => {
        const link = plain(event) && anchor(event);
        if (!link || link.hasAttribute('data-topcoat-link')) return;
        const url = navigation.destination(link);
        if (!url || !kind(url)) return;
        event.preventDefault();
        navigation.navigate(url, url.href === location.href ? 'replace' : 'push');
        document.dispatchEvent(new Event('ultros:visit'));
    });

    // Pages that never load on hover can start when the button goes down,
    // about a tenth of a second before the click that opens them.
    let pressed;
    const release = () => { pressed?.request.abort(); pressed = null; };
    window.addEventListener('pointerdown', event => {
        release();
        const link = event.pointerType === 'mouse' && plain(event) && anchor(event);
        // A press can beat the hover delay. Let Topcoat reuse either read.
        if (current === 'browse' && link?.dataset?.topcoatLink === 'intent') {
            warm(link);
            return;
        }
        // "never" waits for the click: a live table sorts by its own headings.
        // The rest act here too, and their address is only a fallback.
        const url = link && !link.matches('[data-topcoat-link],.tc-world,.tc-add-link,.tc-list-pick,#tc-plan-share,#tc-plan-refresh') &&
            navigation.destination(link);
        if (!url || !kind(url)) return;
        const target = url.href.split('#')[0];
        if (target === location.href.split('#')[0]) return;
        const signals = body();
        pressed = {target, signals, request:new PageRequest(target, signals)};
        assets?.route(url);
    });
    for (const type of ['dragstart', 'pointercancel', 'pagehide']) window.addEventListener(type, release);
    // The click follows pointerup. Drop the request if it opened nothing.
    window.addEventListener('pointerup', () => { const held = pressed; if (held) setTimeout(() => { if (pressed === held) release(); }, 100); });

    // A page's own stylesheets must be ready when it is shown.
    const styled = request => {
        const frames = request.frames.bind(request);
        request.frames = async function* () {
            for await (const frame of frames()) {
                if (frame.t === 'snapshot') await assets?.ready(frame.html);
                yield frame;
            }
        };
        return request;
    };
    // Another tab can switch renderer, world or language between a preload
    // and a click. Keep the runtime's URL, signal and freshness checks too.
    let cookies;
    function checkCookies() {
        // Populating the stylesheet cache doesn't change page content.
        const value = document.cookie.split(/;\s*/).filter(pair => !pair.startsWith('TC_CSS=')).join(';');
        if (cookies !== value) prefetches.clear();
        cookies = value;
    }
    document.addEventListener('visibilitychange', () => { if (document.hidden) prefetches.clear(); });
    const prefetch = prefetches.prefetch.bind(prefetches);
    prefetches.prefetch = (target, signals) => {
        // A quick click can come before the hover delay ends.
        if (navigation.uncommitted?.url === target) return true;
        checkCookies();
        const previous = prefetches.entries.get(target);
        const started = prefetch(target, signals);
        const request = prefetches.entries.get(target);
        if (request && request !== previous) {
            assets?.route(new URL(target));
            request.done.then(() => {
                if (prefetches.entries.get(target) !== request || !request.usable) return;
                if (request.buffer[0]?.t === 'snapshot') assets?.ready(request.buffer[0].html);
            });
        }
        return started;
    };
    const take = prefetches.take.bind(prefetches);
    prefetches.take = (target, signals) => {
        const held = pressed;
        pressed = null;
        if (held?.target === target && held.signals === signals && !held.request.failed) return styled(held.request);
        held?.request.abort();
        if (prefetches.entries.size) checkCookies();
        const cached = take(target, signals);
        if (cached) return styled(cached);
        const request = new PageRequest(target, signals);
        assets?.route(new URL(target));
        return styled(request);
    };

    // Idle work uses the same bounded, invalidatable cache as hover. Stop
    // if a visit started, a request was refused, or a save cleared the cache.
    async function warm(link) {
        if (navigation.uncommitted || link.dataset.topcoatLink !== 'intent' || link.relList.contains('external')) return false;
        const url = navigation.destination(link);
        if (!url || kind(url) !== 'browse' || !navigation.prefetch(link)) return false;
        const target = url.href.split('#')[0];
        const request = prefetches.entries.get(target);
        if (!request) return false;
        await request.done;
        return prefetches.entries.get(target) === request && request.usable;
    }
    go = url => {
        if (!kind(url)) return false;
        const here = url.pathname + url.search === location.pathname + location.search;
        // If the server asks for a full load, a fragment would only scroll.
        if (here) url.hash = '';
        clean = true;
        release();
        prefetches.clear();
        if (here) navigation.navigate(url, 'traverse', {x:scrollX, y:scrollY});
        else navigation.navigate(url, 'push');
        document.dispatchEvent(new Event('ultros:visit'));
        return true;
    };
    return {kind, shown() {
        current = kind(new URL(location.href));
        if (current === 'browse') return warm;
    }};
}

// Forms whose server-rendered actions are Browse routes opt in, as does any
// GET form on a page that is replaced whole. Run after validation and local
// submit handlers, including the chart date check.
function browse(navigation, kind) {
    window.addEventListener('submit', event => {
        const {target:form, submitter} = event;
        // Named fields shadow DOM properties, including form.method on
        // the leve analyzer. Check the actual attributes instead.
        if (event.defaultPrevented || !(form instanceof HTMLFormElement) ||
            !form.matches('[method=get i]:not([target])') ||
            submitter?.matches('[formmethod],[formtarget],[type=image]')) return;
        const url = new URL(submitter?.hasAttribute('formaction') ? submitter.formAction : form.action);
        if (url.origin !== location.origin || !['http:', 'https:'].includes(url.protocol)) return;
        // As with a native GET, replace (do not merge) the old query. Keep
        // the submit button, repeated names in DOM order and action fragment.
        const data = new FormData(form, submitter);
        url.search = new URLSearchParams(data);
        if (url.searchParams.get('full') === '1') return;
        if (!form.matches('[data-tc-browse]') &&
            !(kind(url) && kind(new URL(location.href)) === 'private')) return;
        event.preventDefault();
        navigation.navigate(url, url.href === location.href ? 'replace' : 'push');
        progress();
    });

    // Topcoat starts link and history requests synchronously. A hover
    // preload alone never sets pending. Superseded requests finish too.
    let active;
    function progress() {
        const pending = navigation.pending;
        if (!pending || pending === active) return;
        active = pending;
        const main = document.getElementById('main-content');
        const timer = setTimeout(() => {
            if (active === pending) main?.setAttribute('aria-busy', 'true');
        }, 150);
        pending.then(() => {
            clearTimeout(timer);
            if (active === pending) main?.removeAttribute('aria-busy');
        });
    }
    document.addEventListener('click', progress);
    document.addEventListener('ultros:visit', progress);
    window.addEventListener('popstate', progress);
    recover(navigation, progress);
}

// Topcoat hands a page it could not fetch to the browser, whose offline page
// replaces everything on screen. When the site cannot be reached at all, keep
// this page and let it offer a retry. If the site does answer, the browser
// loads the page as before, which also follows redirects fetch may not.
function recover(navigation, progress) {
    const {prefetches} = navigation;
    const navigate = navigation.navigate.bind(navigation);
    const take = prefetches.take.bind(prefetches);
    const announce = retry => document.dispatchEvent(new CustomEvent('ultros:unreachable', {detail:retry}));
    let latest = 0;
    const clear = () => { announce(); return ++latest; };
    navigation.navigate = (url, mode, scroll) => {
        const visit = clear();
        const lost = () => {
            navigation.generation += 1; // Topcoat checks this before its own page load.
            navigation.uncommitted = null;
            fetch(import.meta.url, {method:'HEAD', cache:'no-store', signal:AbortSignal.timeout(5000)}).then(() => {
                if (visit === latest) location[mode === 'push' ? 'assign' : 'replace'](url.href);
            }, () => {
                if (visit === latest) announce(() => {
                    navigation.navigate(url, mode, scroll);
                    progress();
                });
            });
        };
        prefetches.take = (target, body) => {
            const request = take(target, body);
            const fail = request.fail.bind(request);
            request.fail = error => {
                if (error instanceof TypeError && navigation.uncommitted === request) lost();
                fail(error);
            };
            return request;
        };
        return navigate(url, mode, scroll);
    };
    // Going back to the page on screen needs no request, so nothing is lost.
    window.addEventListener('popstate', () => { if (!navigation.uncommitted) clear(); });
}

// The socket subscription belongs to the browser. Use the same procedure
// transport and surrogate types as a compiled Topcoat event handler.
import { Procedure } from 'topcoat-runtime/browser/src/surrogate/procedure';
import { dehydrate } from 'topcoat-runtime/browser/src/expression/dehydrate';
import { Context } from 'topcoat-runtime/browser/src/expression/context';
import { SignalRegistry } from 'topcoat-runtime/browser/src/signal-registry';
export async function notificationCount(viewer) {
    const badge = new Procedure(new Context(new SignalRegistry()), '/market-beta/notification-count');
    const [count, active] = await badge.call(viewer);
    return [dehydrate(count), dehydrate(active)];
}

export async function transferAlert(viewer, rule) {
    const transfer = new Procedure(new Context(new SignalRegistry()), '/market-beta/alerts/transfer');
    return Number(dehydrate(await transfer.call(viewer, JSON.stringify(rule))));
}
