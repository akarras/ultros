// This page uses the same ordered numeric ID list as the Leptos route.
// Only render the visible slice. Names use public blocks. Sales use an
// unordered set of visible IDs, leaving the ordered record on this device.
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
    if (!root || root.dataset.ready || signal?.aborted) return;
    root.dataset.ready = 'true';
    const status = root.querySelector('#tc-history-status');
    const items = root.querySelector('ol');
    const pages = root.querySelector('nav');
    const clear = root.querySelector('#tc-history-clear');
    const cancel = root.querySelector('#tc-history-cancel');
    const width = Number(root.dataset.block);
    const world = root.dataset.world;
    const lang = root.dataset.lang || loc();
    const language = new URL(location.href).searchParams.has('lang') ? '?lang=' + encodeURIComponent(lang) : '';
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
        const url = '/static/item-names/' + encodeURIComponent(root.dataset.version) + '/' + encodeURIComponent(lang) + '/' + block;
        try {
            const response = await fetch(url, {credentials:'omit', referrerPolicy:'no-referrer', signal: reqSignal});
            if (!response.ok) return;
            const data = await response.json();
            if (reqSignal.aborted) return;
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
            status.textContent = lang === 'en'
                ? 'No items in your viewing history yet. Open an item page to save it here.'
                : (initialStatus || 'No items in your viewing history yet. Open an item page to save it here.');
            return;
        }
        const page = Math.min(Math.ceil(ids.length / size),
            Math.max(1, Math.trunc(Number(new URL(location.href).searchParams.get('page'))) || 1));
        const start = (page - 1) * size;
        const end = Math.min(ids.length, start + size);
        status.textContent = lang === 'en'
            ? fmtNum(start+1) + '–' + fmtNum(end) + ' of ' + fmtNum(ids.length) + ' · Most recent first'
            : fmtNum(start+1) + '–' + fmtNum(end) + ' / ' + fmtNum(ids.length);
        clear.hidden = false;
        const blocks = new Map();
        const cards = [];
        items.start = start+1;
        for (const id of ids.slice(start,end)) {
            const row = document.createElement('li');
            const href = world ? '/item/' + encodeURIComponent(world) + '/' + id : '/item/' + id;
            const a = link(href + language, '');
            a.dataset.topcoatLink = 'intent';
            const img = document.createElement('img');
            img.alt = '';
            img.loading = 'lazy';
            img.src = '/static/itemicon/' + id + '?size=Small';
            img.width = img.height = 32;
            const title = document.createElement('span');
            title.textContent = root.dataset.itemLabel + ' ' + id;
            a.append(img, title);
            row.append(a);
            items.append(row);
            cards.push({id, row, label:title});
            const block = Math.floor(id / width);
            if (!blocks.has(block)) blocks.set(block, []);
            blocks.get(block).push([id,title]);
        }
        for (const [block,labels] of blocks) names(block, labels, request.signal);
        if (world) {
            const current = request.signal;
            import('./workspace-recents.js' + new URL(import.meta.url).search)
                .then(({recentPrices}) => recentPrices(root, cards, current))
                .catch(() => {}); // Keep history usable offline.
        }
        const paging = language ? language + '&page=' : '?page=';
        if (page>1) pages.append(link(paging + (page - 1), lang === 'en' ? '← Newer items' : '← ' + root.dataset.newer));
        if (end<ids.length) pages.append(link(paging + (page + 1), lang === 'en' ? 'Older items →' : root.dataset.older + ' →'));
    }
    const opts = signal ? { signal } : undefined;
    clear.addEventListener('click', ()=>{
        if (cancel.hidden) {
            cancel.hidden = false;
            clear.textContent = lang === 'en' ? 'Confirm clear' : root.dataset.confirmClear;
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
    signal?.addEventListener('abort', () => {
        request?.abort();
        // Topcoat can reuse the same section on a new page or language.
        delete root.dataset.ready;
    }, { once: true });
    render();
}
