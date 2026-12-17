// Topcoat's scheduler can update private browser state without a markup
// compiler. All panels and their adapters share this one instance.
import { Effect, signal, flushEffects } from 'topcoat-runtime/browser/src/reactivity';
export { Effect, signal, flushEffects as flush };

// Private, browser-owned inputs (stock, draft selections) use the same
// scheduler as the Rust bindings. No signal values need to cross the wire.
export function effect(update, lifetime) {
    if (lifetime?.aborted) return;
    const effect = new Effect(update);
    lifetime?.addEventListener('abort', () => effect.dispose(), {once: true});
    effect.run();
}
