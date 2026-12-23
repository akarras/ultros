// This page uses the same ordered numeric ID list as the Leptos route.
// Only render the visible slice. The browser caches public name blocks by
// pack version and never uploads the history or writes a second copy of it.
const key = 'recently_viewed';
const size = 24;
const i18n = () => globalThis.__ultrosI18n;
const loc = () => {
    const fn = i18n()?.locale;
    if (fn) return fn();
    const raw = ((typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en').trim().toLowerCase().replace(/_/g, '-');
    if (raw === 'zh-hans' || raw.startsWith('zh-cn') || raw === 'zh') return 'cn';
    if (raw === 'zh-hant' || raw.startsWith('zh-tw') || raw.startsWith('zh-hk') || raw.startsWith('zh-mo')) return 'tc';
    const base = raw.split('-')[0];
    return ['en', 'ja', 'de', 'fr', 'cn', 'ko', 'tc'].includes(base) ? base : 'en';
};
const bcp = () => i18n()?.bcp47?.() || (loc() === 'cn' ? 'zh-Hans' : loc() === 'tc' ? 'zh-Hant' : loc());
const _nf = new Map();
const fmtNum = (n, opts) => {
    if (i18n()?.fmtNum) return i18n().fmtNum(n, opts);
    const tag = bcp(), k = opts ? tag + '|' + JSON.stringify(opts) : tag;
    let f = _nf.get(k);
    if (!f) { if (_nf.size > 16) _nf.clear(); _nf.set(k, f = new Intl.NumberFormat(tag, opts)); }
    return f.format(n);
};
const t = (k, fallback, vars) => (i18n()?.t && i18n().locale?.() !== 'en') ? i18n().t(k, vars, fallback) : fallback;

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
    const clearLabel = clear.textContent.trim() || t('clear_all', 'Clear history');
    const initialStatus = status.textContent;
    let displayed;
    let request;

    function reset() {
        clear.textContent = clearLabel;
        cancel.hidden = true;
    }
    function link(url, text) {
        const a = document.createElement('a');
        a.href = url;
        a.textContent = text;
        return a;
    }
    async function names(block, labels, reqSignal) {
        const lang = root.dataset.lang || loc();
        const url = '/static/item-names/' + encodeURIComponent(root.dataset.version) + '/' + encodeURIComponent(lang) + '/' + block;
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
            status.textContent = t('history_unavailable', 'Viewing history is unavailable. Check storage access for this site.');
            return;
        }
        if (!ids.length) {
            status.textContent = loc() === 'en'
                ? 'No items in your viewing history yet. Open an item page to save it here.'
                : (initialStatus || 'No items in your viewing history yet. Open an item page to save it here.');
            return;
        }
        const page = Math.min(Math.ceil(ids.length / size),
            Math.max(1, Math.trunc(Number(new URL(location.href).searchParams.get('page'))) || 1));
        const start = (page - 1) * size;
        const end = Math.min(ids.length, start + size);
        status.textContent = loc() === 'en'
            ? fmtNum(start+1) + '–' + fmtNum(end) + ' of ' + fmtNum(ids.length) + ' · Most recent first'
            : fmtNum(start+1) + '–' + fmtNum(end) + ' / ' + fmtNum(ids.length);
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
            title.textContent = t('item', 'Item') + ' ' + id;
            a.append(img, title);
            row.append(a);
            items.append(row);
            const block = Math.floor(id / width);
            if (!blocks.has(block)) blocks.set(block, []);
            blocks.get(block).push([id,title]);
        }
        for (const [block,labels] of blocks) names(block, labels, request.signal);
        if (page>1) pages.append(link('?page=' + (page - 1), loc() === 'en' ? '← Newer items' : '← ' + t('back', 'Newer items')));
        if (end<ids.length) pages.append(link('?page=' + (page + 1), loc() === 'en' ? 'Older items →' : t('next_page', 'Older items') + ' →'));
    }
    const opts = signal ? { signal } : undefined;
    clear.addEventListener('click', ()=>{
        if (cancel.hidden) {
            cancel.hidden = false;
            clear.textContent = t('confirm', 'Confirm clear');
            return;
        }
        try {
            if (localStorage.getItem(key) !== displayed) { render(); return; }
            localStorage.setItem(key,'[]');
            render();
            status.tabIndex = -1;
            status.focus();
        } catch { status.textContent = t('error', 'Unable to clear history. Check storage access for this site.'); }
    }, opts);
    cancel.addEventListener('click', ()=>{reset(); clear.focus();}, opts);
    window.addEventListener('storage', event=>{if (!event.key || event.key===key) render();}, opts);
    window.addEventListener('pageshow', e=>{if(e.persisted) render();}, opts);
    signal?.addEventListener('abort', () => request?.abort(), { once: true });
    render();
}
