// Loaded on a header gesture or keyboard navigation. Reuse the server's
// column layout so links, saved views, CSV and the next request all agree.
// A live board applies it in place. Until then the server draws the result.
const revision = new URL(import.meta.url).search;
const header = target => target.closest('thead th[data-width-key]');
const key = th => th.dataset.widthKey;

export function layout(query, columns, id, action, width) {
    const params = new URLSearchParams(query);
    const order = columns.filter(k => k !== 'item');
    const i = order.indexOf(id);
    if (action === 'fit') {
        // Widths alone are a Classic URL. Keep the native column selection explicit.
        params.set('metrics', order.join(','));
        const parts = (params.get('col-widths') || '').split('.');
        const widths = new Map();
        for (let j = 1; j < parts.length; j += 2) widths.set(parts[j-1], parts[j]);
        widths.set(id, Math.max(60, Math.min(800, Math.ceil(width))));
        params.set('col-widths', [...widths].flat().join('.'));
    } else {
        if (i < 0 || order.length < 2) return;
        const at = action === 'left' ? i-1 : action === 'right' ? i+1 : order.indexOf(action);
        if (action !== 'hide' && (at < 0 || at >= order.length || at === i)) return;
        order.splice(i,1);
        if (action !== 'hide') order.splice(at,0,id);
        params.set('metrics', order.join(','));
    }
    return params;
}

function fit(table, th) {
    const context = document.createElement('canvas').getContext('2d');
    const size = (node, label = node.textContent) => {
        const style = getComputedStyle(node);
        context.font = style.font;
        return context.measureText(label.trim()).width + parseFloat(style.paddingLeft) + parseFloat(style.paddingRight);
    };
    const cells = [...table.tBodies[0].rows].map(row => row.cells[th.cellIndex]);
    const sizer = table.querySelector('.tc-sizer')?.cells[th.cellIndex];
    if (sizer) cells.push(sizer);
    let width = size(th) + 24;
    for (const cell of cells) {
        const name = cell.querySelector('.tc-list-choice a span');
        width = Math.max(width, name ? size(cell, name.firstChild.textContent) + 80 : size(cell) + 12);
    }
    return width;
}

async function apply(table, th, action, signal) {
    const heads = [...table.querySelectorAll('thead th[data-width-key]')];
    // The export link includes implicit defaults as well as edits published
    // by the board. A bare location.search would lose those defaults.
    const query = new URL(document.querySelector('#tc-results .tc-export-all').href).searchParams;
    if (!new URLSearchParams(location.search).has('world')) query.delete('world');
    const before = heads.map(key), id = key(th);
    const params = layout(query, before, id, action, action === 'fit' && fit(table, th));
    if (!params) return;
    const href = '?' + params + '#tc-results', metrics = params.get('metrics').split(',');
    // A hidden heading hands the focus to the one that takes its place.
    const focus = action === 'hide' ? metrics[before.indexOf(id) - 1] ?? metrics.at(-1) : id;
    if (!table.dispatchEvent(new CustomEvent('ultros:layout', {
        bubbles:true, cancelable:true, detail:{metrics, widths:params.get('col-widths') || '', href, focus},
    }))) return;
    const {visit} = await import('./workspace-runtime.js' + revision);
    if (!signal.aborted) visit(href);
}

const drag = new WeakMap();
function startDrag(table, th, lifetime) {
    if (!th.cellIndex) return;
    drag.get(table)?.abort();
    const controller = new AbortController(), {signal} = controller;
    drag.set(table, controller);
    const end = () => controller.abort();
    lifetime.addEventListener('abort', end, {signal});
    let over;
    const reset = () => over?.classList.remove('tc-drop');
    signal.addEventListener('abort', reset, {once:true});
    table.addEventListener('dragend', end, {signal});
    table.addEventListener('dragover', event => {
        reset();
        over = header(event.target);
        if (!over?.cellIndex || over === th) return;
        event.preventDefault();
        event.dataTransfer.dropEffect = 'move';
        over.classList.add('tc-drop');
    }, {signal});
    table.addEventListener('drop', event => {
        event.preventDefault();
        const target = header(event.target);
        end();
        if (target?.cellIndex) apply(table, th, key(target), lifetime);
    }, {signal});
}

function menuAt(event, table, th, signal) {
    const menu = document.getElementById('tc-flip-menu');
    if (!menu?.showPopover) return;
    if (menu.matches(':popover-open')) menu.hidePopover();
    const last = th.parentElement.cells.length - 2;
    menu.setAttribute('aria-label', th.dataset.rankLabel);
    for (const button of menu.children) {
        button.disabled = button.value !== 'fit' && (!th.cellIndex || last < 2 ||
            button.value === 'left' && th.cellIndex === 1 ||
            button.value === 'right' && th.cellIndex === last);
    }
    menu.onclick = e => {
        const action = e.target.closest('button')?.value;
        if (!action || signal.aborted) return;
        menu.hidePopover();
        apply(table, th, action, signal);
    };
    menu.showPopover();
    const rect = th.getBoundingClientRect();
    menu.style.left = Math.max(0, Math.min(event.clientX || rect.left, innerWidth - menu.offsetWidth)) + 'px';
    menu.style.top = Math.max(0, Math.min(event.clientY || rect.bottom, innerHeight - menu.offsetHeight)) + 'px';
    menu.querySelector('button').focus({preventScroll:true});
}

function navigate(event, source) {
    const {target, key} = event;
    const row = target.closest('tr');
    const cell = target.closest('td,th');
    if (!row || target.matches('input') || event.altKey || event.ctrlKey || event.metaKey) return;
    let at = cell?.cellIndex ?? 0, next = row;
    if (key === 'ArrowRight') at++;
    else if (key === 'ArrowLeft') at--;
    else if (key === 'Escape') { row.focus(); return; }
    else if (key === 'Enter') { (cell.querySelector('a,button') || row).click(); return; }
    else {
        next = source.near(row, key === 'ArrowDown' ? 1 : -1);
        if (!next) return;
        source.reveal(next);
    }
    if (at < 0 || at >= next.cells.length || !next.cells[at]) return;
    const dest = next.cells[at];
    const focus = dest.closest('thead') ? dest.querySelector('a') || dest : dest;
    if (focus === dest && !dest.closest('thead')) focus.tabIndex = -1;
    focus.focus({preventScroll:true});
    focus.scrollIntoView({block:'nearest', inline:'nearest'});
}

const active = new WeakSet();
export function handle(event, table, {source, lifetime:signal}) {
    if (signal.aborted || !table.contains(event.target)) return;
    const th = header(event.target);
    if (event.type === 'dragstart') return startDrag(table, th, signal);
    if (event.type === 'contextmenu' || ['ContextMenu','F10'].includes(event.key)) {
        if (th) menuAt(event, table, th, signal);
        return;
    }
    if (!active.has(signal)) {
        active.add(signal);
        table.addEventListener('keydown', e => {
            if (e.target.matches('tbody td,tbody th') && ['ArrowDown','ArrowUp','Escape','Enter'].includes(e.key)) {
                e.preventDefault();
                navigate(e, source);
            }
        }, {signal});
    }
    navigate(event, source);
}
