// Use the same Runtime and entry sequence as Topcoat's browser/src/index.ts.
// The page scope also owns our DOM listeners, observers and subscriptions.
import { Runtime } from 'topcoat-runtime/browser/src/runtime';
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
    function ready() {
        const signal = runtime.page.contentScope.abortSignal;
        // Topcoat releases the old scope just before morphing and hydrating
        // the next document. Its replacement is live at the next microtask.
        signal.addEventListener('abort', () => queueMicrotask(ready), {once:true});
        enhance(signal);
    }
    ready();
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
