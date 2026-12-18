// Use the same Runtime and entry sequence as Topcoat's browser/src/index.ts.
// The page scope also owns our DOM listeners, observers and subscriptions.
import { Runtime } from 'topcoat-runtime/browser/src/runtime';
export { invalidatePrefetches } from 'topcoat-runtime/browser/src/render/prefetch';
export { signal, effect, flush } from './state.mjs';
export { mount, send, template, snapshot, instantiate } from './signals.mjs';

export function start(enhance) {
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
    browse(runtime.navigation);
    function ready(replaced = false) {
        const signal = runtime.page.contentScope.abortSignal;
        // Topcoat releases the old scope just before morphing and hydrating
        // the next document. Its replacement is live at the next microtask.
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
        enhance(signal);
    }
    ready();
}

// Only forms whose server-rendered actions are Browse routes opt in. Run
// after validation and local submit handlers, including the chart date check.
function browse(navigation) {
    document.addEventListener('submit', event => {
        const {target:form, submitter} = event;
        // Named fields shadow DOM properties, including form.method on
        // the leve analyzer. Check the actual attributes instead.
        if (event.defaultPrevented || !(form instanceof HTMLFormElement) ||
            !form.matches('[data-tc-browse][method=get i]:not([target])') ||
            submitter?.matches('[formmethod],[formtarget],[type=image]')) return;
        const url = new URL(submitter?.hasAttribute('formaction') ? submitter.formAction : form.action);
        if (url.origin !== location.origin || !['http:', 'https:'].includes(url.protocol)) return;
        // As with a native GET, replace (do not merge) the old query. Keep
        // the submit button, repeated names in DOM order and action fragment.
        const data = new FormData(form, submitter);
        url.search = new URLSearchParams(data);
        if (url.searchParams.get('full') === '1') return;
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
    window.addEventListener('popstate', progress);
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
