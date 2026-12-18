// A dialog or cloned batch row inserted after document hydration needs
// its own local signal IDs. SSR markup belongs to the document runtime.
import { Runtime } from 'topcoat-runtime/browser/src/runtime';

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

export function mount(panel, lifetime) {
    if (lifetime?.aborted) return;
    const runtime = new Runtime();
    runtime.hydrate(panel, null, null, runtime.page.contentScope);
    lifetime?.addEventListener('abort', () => runtime.page.dispose(), {once: true});
}

// A quote can arrive while an editor is active, or after its account or
// shopping target changed. Stage the native shard off-document until the
// caller can recheck those preconditions. No private signals join page state.
export async function snapshot(id, address, options = '', signal) {
    signal?.throwIfAborted();
    const fragment = document.importNode(document.getElementById(id).content, true);
    const panel = fragment.firstElementChild;
    const runtime = new Runtime();
    const lifetime = runtime.page.contentScope;
    let observer;
    try {
        return await new Promise((resolve, reject) => {
            runtime.reportError = reject;
            signal?.addEventListener('abort', () => reject(signal.reason), {signal:lifetime.abortSignal});
            runtime.hydrate(fragment, null, null, lifetime);
            observer = new MutationObserver(() => {
                const result = panel.querySelector('[data-snapshot]');
                if (!result) return;
                if (result.dataset.snapshot === 'unavailable') reject(new Error('Quote unavailable'));
                else resolve(result.dataset.snapshot === 'denied' ? null : result);
            });
            observer.observe(panel, {childList:true});
            send(panel, 'options', options);
            send(panel, 'address', address);
        });
    } finally {
        observer?.disconnect();
        // Let Topcoat finish reading the final frame before releasing a successful scope.
        if (signal?.aborted) runtime.page.dispose();
        else setTimeout(() => runtime.page.dispose(), 0);
    }
}

// Clone the entire template, including the signal declarations preceding
// its first element. A row owns its bindings, never another row's IDs.
export function instantiate(template, values = {}, lifetime) {
    const fragment = document.importNode(template.content, true);
    mount(fragment, lifetime);
    const root = fragment.firstElementChild;
    for (const [event,value] of Object.entries(values)) send(root,event,value);
    return root;
}
