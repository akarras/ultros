// Loaded on the first column change in Item Explorer, a job's other gear or
// Currency Exchange.
// The server prints these tables, and `live_table` in topcoat/grid.rs is the shard
// Topcoat swaps the next one into. A hidden column leaves before the answer.
// The filters, the open picker and the scroll position stay where they are.
const LAYOUT = ['metrics', 'col-widths', 'cols', 'show-cols', 'hide-cols', 'col-order', 'layout', 'l'];
const WAIT = 8000;

const layoutOf = params => LAYOUT.map(name => params.getAll(name).join()).join('|');
function put(params, metrics, widths) {
    for (const name of LAYOUT) params.delete(name);
    params.set('metrics', metrics.join());
    if (widths) params.set('col-widths', widths);
    return params;
}

// Links and forms around the table still carry the columns the page opened
// with. Leave the picker's own reset and the ready-made column sets alone.
function follow(root, host, {all, el}, before, metrics, widths) {
    for (const link of all('a[href*="?"]', root)) {
        if (host.contains(link) || link.closest('#tc-columns, #tc-research .tc-links')) continue;
        const [path, rest] = link.getAttribute('href').split('?'), [search, hash] = rest.split('#');
        const params = new URLSearchParams(search);
        // A job set is a page of its own. Its columns do not follow a reader out.
        const near = path === '' || path === location.pathname || path === '/items' && !location.pathname.startsWith('/items/jobset/');
        if (!near || layoutOf(params) !== before) continue;
        link.setAttribute('href', path + '?' + put(params, metrics, widths) + (hash ? '#' + hash : ''));
    }
    for (const form of all('form[data-tc-browse]', root)) {
        if (host.contains(form) || form.id === 'tc-columns') continue;
        for (const field of all('input[type=hidden]', form)) if (LAYOUT.includes(field.name)) field.remove();
        for (const [name, value] of [['metrics', metrics.join()], ['col-widths', widths]]) {
            if (value) form.prepend(Object.assign(el('input'), {type:'hidden', name, value}));
        }
    }
}

let waiting;
/** @param {{metrics:string[], widths:string, focus?:string}} next */
export function redraw(host, {metrics, widths, focus}, {one, all, el, runtime, lifetime}) {
    waiting?.abort();
    const turn = waiting = new AbortController(), here = new URLSearchParams(location.search);
    const before = layoutOf(here), address = location.pathname + '?' + put(here, metrics, widths);
    runtime.send(host, 'shown', ',' + metrics.join() + ',');
    runtime.send(host, 'address', address);
    history.replaceState(history.state, '', address + location.hash);
    follow(host.closest('#tc-jobset') || host.closest('#tc-explorer, #tc-exchange'), host, {all, el}, before, metrics, widths);

    const parts = widths.split('.'), sizes = new Map();
    for (let i = 1; i < parts.length; i += 2) sizes.set(parts[i - 1], parts[i] + 'px');
    for (const th of all('thead th[data-width-key]', host)) th.style.minWidth = sizes.get(th.dataset.widthKey) || '';
    one('#tc-table-page', host)?.style.setProperty('--tc-item-min', sizes.get('item') || '');
    const aim = () => {
        const th = focus && one('thead th[data-width-key="' + CSS.escape(focus) + '"]', host);
        if (th) (one('a', th) || th).focus({preventScroll:true});
    };
    aim();

    host.setAttribute('aria-busy', 'true');
    const observer = new MutationObserver(check), timer = setTimeout(() => finish(false), WAIT);
    for (const signal of [turn.signal, lifetime]) signal.addEventListener('abort', () => {
        clearTimeout(timer);
        observer.disconnect();
    }, {once:true});
    observer.observe(host, {subtree:true, childList:true, attributeFilter:['data-drawn']});
    check();
    function check() {
        const table = one('[data-drawn]', host);
        if (table?.dataset.drawn === address) finish(table.childElementCount > 0);
    }
    function finish(ok) {
        if (turn.signal.aborted || lifetime.aborted) return;
        turn.abort();
        host.removeAttribute('aria-busy');
        // The address already names this view, so the server can draw it all.
        if (!ok) return runtime.visit(location.href);
        const first = one('tbody th', host);
        if (first) first.tabIndex = 0;
        if (!document.activeElement || document.activeElement === document.body) aim();
    }
}
