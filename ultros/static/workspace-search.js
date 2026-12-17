// The GET form works throughout. The first real query starts one scheduler
// for this document. Typing, composition and dismissal all drive the same
// pending request, listbox and active option.
export function setup(find, {signal, effect}) {
    const box = find.form.querySelector('#tc-suggestions');
    const template = find.form.querySelector('#tc-search-hit').content.firstElementChild;
    const query = signal(null);
    const choices = signal([]);
    const index = signal(-1);
    find.setAttribute('role','combobox');
    find.setAttribute('aria-controls',box.id);
    find.setAttribute('aria-autocomplete','list');

    let timer, request;
    effect(() => {
        const edit = query();
        clearTimeout(timer);
        request?.abort();
        choices.set([]);
        index.set(-1);
        if (!edit) return;
        // Download time counts towards the debounce on the first query.
        timer = setTimeout(async () => {
            request = new AbortController();
            const {signal} = request;
            try {
                const res = await fetch('/api/v1/search?q=' + encodeURIComponent(edit.text), {signal});
                if (!res.ok) return;
                const hits = await res.json();
                if (signal.aborted || !Array.isArray(hits)) return;
                const options = [];
                for (const hit of hits.slice(0,8)) {
                    if (typeof hit?.url !== 'string') continue;
                    let url;
                    try { url = new URL(hit.url, location.origin); } catch { continue; }
                    if (url.origin !== location.origin || url.protocol !== location.protocol) continue;
                    const a = document.importNode(template,true);
                    a.href = url.href;
                    a.id = 'tc-hit-' + options.length;
                    a.firstElementChild.textContent = hit.title;
                    a.lastElementChild.textContent = hit.category || hit.result_type;
                    options.push(a);
                }
                choices.set(options);
            } catch { /* Submit normally if search is offline. */ }
        },Math.max(0,160 - (performance.now() - edit.at)));
    });
    effect(() => {
        const options = choices();
        box.replaceChildren(...options);
        box.hidden = !options.length;
        find.setAttribute('aria-expanded',String(!box.hidden));
    });
    effect(() => {
        const options = choices(), active = options[index()];
        options.forEach(a => a.setAttribute('aria-selected',String(a === active)));
        if (!active) return find.removeAttribute('aria-activedescendant');
        find.setAttribute('aria-activedescendant',active.id);
        active.scrollIntoView({block:'nearest'});
    });
    find.addEventListener('keydown', e => {
        if (e.isComposing || box.hidden) return;
        const n = choices().length;
        if (e.key === 'Enter' && index() >= 0) {
            e.preventDefault();
            choices()[index()].click();
        } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
            e.preventDefault();
            index.set(i => e.key === 'ArrowDown' ? (i + 1) % n : i <= 0 ? n - 1 : i - 1);
        }
    });
    addEventListener('pagehide', () => query.set(null));
    return query.set;
}
