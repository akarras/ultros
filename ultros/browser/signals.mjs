// Panel entry point for the pinned Topcoat runtime. No document router,
// server reruns, WebSocket or global listener. Each server-rendered form
// owns its signal IDs even when another fragment uses the same component.
import { hydrate } from 'topcoat-runtime/browser/src/dom/hydrate';
import { Context } from 'topcoat-runtime/browser/src/expression/context';
import { Effect } from 'topcoat-runtime/browser/src/reactivity';
import { Scope } from 'topcoat-runtime/browser/src/scope';
import { SignalRegistry } from 'topcoat-runtime/browser/src/signal-registry';

// Only hydrate inert, same-origin server templates. Keep API results, player
// names and other dynamic data outside the compiler's input.
export async function template(response, id) {
    if (!response.ok || response.redirected || new URL(response.url).origin !== location.origin ||
        !response.headers.get('Content-Type')?.startsWith('text/html')) throw new Error('Control unavailable');
    const doc = new DOMParser().parseFromString(await response.text(), 'text/html');
    const node = doc.querySelector('template')?.content.firstElementChild;
    if (node?.localName !== 'dialog' || node.id !== id) throw new Error('Invalid control');
    return node;
}

// DOM events are the boundary for async results and browser-only values.
// Topcoat reads InputEvent.data without exposing generated signal IDs.
export function send(target, name, value) {
    target.dispatchEvent(new InputEvent(name, {data:String(value)}));
}

// Focus and native validation sometimes need the new DOM in the same task.
export { signal, flushEffects as flush } from 'topcoat-runtime/browser/src/reactivity';

// Private, browser-owned inputs (stock, draft selections) use the same
// scheduler as the Rust bindings. No signal values need to cross the wire.
export function effect(update, lifetime) {
    if (lifetime?.aborted) return;
    const effect = new Effect(update);
    lifetime?.addEventListener('abort', () => effect.dispose(), {once: true});
    effect.run();
}

export function mount(panel, lifetime) {
    if (lifetime?.aborted) return;
    const registry = new SignalRegistry();
    const scope = new Scope(null, {registry, context: new Context(registry)}, null);
    try {
        hydrate(panel, null, null, scope);
        if (scope.contentRequiresConnection() || scope.collectDependencies().size) {
            throw new Error('A local control cannot request a Topcoat server render');
        }
    } catch (error) {
        scope.dispose();
        throw error;
    }
    lifetime?.addEventListener('abort', () => scope.dispose(), {once: true});
}
