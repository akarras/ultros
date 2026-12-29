// Loaded on the first gesture on a heading. Every ranking table shares the
// menu, dragging and automatic width. A live table takes the new layout in
// place. Otherwise its address opens as a page, so links, saved views, CSV and
// the picker always agree.
const revision = new URL(import.meta.url).search;
const header = target => target.closest('thead th[data-width-key]');
const key = th => th.dataset.widthKey;
// Older addresses name columns in other ways. One list replaces them all.
const OLD = ['cols', 'show-cols', 'hide-cols', 'col-order', 'layout', 'l'];

export function layout(query, columns, id, action, width) {
    const params = new URLSearchParams(query);
    for (const name of OLD) params.delete(name);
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

// The picker lists what the table shows, so it follows a change made here.
function tick(form, keys, widths) {
    const list = form?.querySelector('.tc-col-choices');
    if (!list) return;
    const lines = new Map([...list.children].map(line => [line.querySelector('[name=metrics]').value, line]));
    const chosen = keys.filter(key => lines.has(key)), packed = form.elements.namedItem('col-widths');
    [...new Set([...chosen, ...lines.keys()])].forEach((key, i) => {
        const line = lines.get(key);
        if (list.children[i] !== line) list.insertBefore(line, list.children[i]);
        line.querySelector('[name=metrics]').checked = i < chosen.length;
    });
    packed.value = widths;
    packed.disabled = !widths;
    form.dispatchEvent(new Event('ultros:columns'));
}

async function apply(table, th, action, signal) {
    const heads = [...table.querySelectorAll('thead th[data-width-key]:not([hidden])')];
    // An analyzer's export link includes implicit defaults as well as edits
    // published by the board. A bare location.search would lose those.
    const link = table.closest('#tc-results')?.querySelector('.tc-export-all');
    const query = link ? new URL(link.href).searchParams : new URLSearchParams(location.search);
    if (!new URLSearchParams(location.search).has('world')) query.delete('world');
    const before = heads.map(key), id = key(th);
    const params = layout(query, before, id, action, action === 'fit' && fit(table, th));
    if (!params) return;
    const href = '?' + params + (link ? '#tc-results' : '#tc-table-page'), metrics = params.get('metrics').split(',');
    const widths = params.get('col-widths') || '';
    // A hidden heading hands the focus to the one that takes its place.
    const focus = action === 'hide' ? metrics[before.indexOf(id) - 1] ?? metrics.at(-1) : id;
    if (!table.dispatchEvent(new CustomEvent('ultros:layout', {
        bubbles:true, cancelable:true, detail:{metrics, widths, href, focus},
    }))) return tick(document.getElementById('tc-columns'), metrics, widths);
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
    const menu = document.getElementById('tc-column-menu');
    if (!menu?.showPopover) return;
    if (menu.matches(':popover-open')) menu.hidePopover();
    const last = th.parentElement.querySelectorAll('[data-width-key]').length - 1;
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

export function gesture(event, table, lifetime) {
    const th = header(event.target);
    if (!th || lifetime.aborted) return;
    if (event.type === 'dragstart') startDrag(table, th, lifetime);
    else menuAt(event, table, th, lifetime);
}
