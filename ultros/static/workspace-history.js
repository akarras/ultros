// This page uses the same ordered numeric ID list as the Leptos route.
// Only render the visible slice. The browser caches public name blocks by
// pack version and never uploads the history or writes a second copy of it.
const key = 'recently_viewed';
const size = 24;

export function enableHistory(signal) {
    const root = document.querySelector('#tc-history');
    if (!root || root.dataset.ready) return;
    root.dataset.ready = 'true';
    const status = root.querySelector('#tc-history-status');
    const items = root.querySelector('ol');
    const pages = root.querySelector('nav');
    const clear = root.querySelector('#tc-history-clear');
    const cancel = root.querySelector('#tc-history-cancel');
    const width = Number(root.dataset.block);
    let displayed;
    let request;

    function reset() {
        clear.textContent = 'Clear history';
        cancel.hidden = true;
    }
    function link(url, text) {
        const a = document.createElement('a');
        a.href = url;
        a.textContent = text;
        return a;
    }
    async function names(block, labels, reqSignal) {
        const url = '/static/item-names/' + encodeURIComponent(root.dataset.version) + '/en/' + block;
        try {
            const response = await fetch(url, {credentials:'omit', referrerPolicy:'no-referrer', signal: reqSignal});
            if (!response.ok) return;
            const data = await response.json();
            for (const [id,label] of labels) {
                const name = data[id % width];
                if (typeof name === 'string' && name) label.textContent = name;
            }
        } catch { /* Keep the numbered item links if a label is unavailable. */ }
    }
    function render() {
        request?.abort();
        request = new AbortController();
        items.replaceChildren();
        pages.replaceChildren();
        clear.hidden = true;
        reset();
        let ids;
        try {
            displayed = localStorage.getItem(key);
            const stored = JSON.parse(displayed ?? '[]');
            if (!Array.isArray(stored)) throw new Error();
            ids = stored.filter(id=>Number.isInteger(id) && id>0 && id<=2147483647).slice(0,1000);
        } catch {
            status.textContent = 'Viewing history is unavailable. Check storage access for this site.';
            return;
        }
        if (!ids.length) {
            status.textContent = 'No items in your viewing history yet. Open an item page to save it here.';
            return;
        }
        const page = Math.min(Math.ceil(ids.length / size),
            Math.max(1, Math.trunc(Number(new URL(location.href).searchParams.get('page'))) || 1));
        const start = (page - 1) * size;
        const end = Math.min(ids.length, start + size);
        status.textContent = (start+1) + '–' + end + ' of ' + ids.length + ' · Most recent first';
        clear.hidden = false;
        const blocks = new Map();
        items.start = start+1;
        for (const id of ids.slice(start,end)) {
            const row = document.createElement('li');
            const a = link('/item/' + id, '');
            a.dataset.topcoatLink = 'intent';
            const img = document.createElement('img');
            img.alt = '';
            img.loading = 'lazy';
            img.src = '/static/itemicon/' + id + '?size=Small';
            img.width = img.height = 32;
            const title = document.createElement('span');
            title.textContent = 'Item ' + id;
            a.append(img, title);
            row.append(a);
            items.append(row);
            const block = Math.floor(id / width);
            if (!blocks.has(block)) blocks.set(block, []);
            blocks.get(block).push([id,title]);
        }
        for (const [block,labels] of blocks) names(block, labels, request.signal);
        if (page>1) pages.append(link('?page=' + (page - 1), '← Newer items'));
        if (end<ids.length) pages.append(link('?page=' + (page + 1), 'Older items →'));
    }
    const opts = signal ? { signal } : undefined;
    clear.addEventListener('click', ()=>{
        if (cancel.hidden) {
            cancel.hidden = false;
            clear.textContent = 'Confirm clear';
            return;
        }
        try {
            if (localStorage.getItem(key) !== displayed) { render(); return; }
            localStorage.setItem(key,'[]');
            render();
            status.tabIndex = -1;
            status.focus();
        } catch { status.textContent = 'Unable to clear history. Check storage access for this site.'; }
    }, opts);
    cancel.addEventListener('click', ()=>{reset(); clear.focus();}, opts);
    window.addEventListener('storage', event=>{if (!event.key || event.key===key) render();}, opts);
    window.addEventListener('pageshow', e=>{if(e.persisted) render();}, opts);
    signal?.addEventListener('abort', () => request?.abort(), { once: true });
    render();
}
