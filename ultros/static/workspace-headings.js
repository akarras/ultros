// Loaded on the first gesture on a heading. Every ranking table shares the
// menu, dragging and automatic width. A live table takes the new layout in
// place. Otherwise its address opens as a page, so links, saved views, CSV and
// the picker always agree.
const revision = new URL(import.meta.url).search;
const header = target => target.closest('thead th[data-width-key]');
const key = th => th.dataset.widthKey;
const picker = () => document.getElementById('tc-columns');
const jobGrid = () => picker()?.getAttribute('action') === '#tc-jobset-other';
/** The columns on show. A hidden one can outlast the change by one answer. */
const headings = row => [...row.cells].filter(th => key(th) && !th.hidden);
// Older addresses name columns in other ways. One list replaces them all.
const OLD = ['cols', 'show-cols', 'hide-cols', 'col-order', 'layout', 'l'];
const WIDTHS = /^(?:[\w-]+\.\d{1,3}\.)*[\w-]+\.\d{1,3}$/;

export function layout(query, columns, id, action, value) {
    const params = new URLSearchParams(query);
    for (const name of OLD) params.delete(name);
    const order = columns.filter(k => k !== 'item');
    const i = order.indexOf(id);
    if (action === 'before' || action === 'after') {
        if (!columns.includes(id) || !value || value.includes(',') || columns.includes(value)) return;
        if (id === 'item' && action === 'before') return;
        order.splice(i + Number(action === 'after'), 0, value);
    } else if (action === 'drop') {
        if (i < 0) return;
        order.splice(i, 1);
        const target = order.indexOf(value.target);
        const at = target + Number(value.after);
        if (target < 0 || at === i) return;
        order.splice(at, 0, id);
    } else if (action === 'fit') {
        const parts = (params.get('col-widths') || '').split('.');
        const widths = new Map();
        for (let j = 1; j < parts.length; j += 2) widths.set(parts[j-1], parts[j]);
        widths.set(id, Math.max(60, Math.min(800, Math.ceil(value))));
        params.set('col-widths', [...widths].flat().join('.'));
    } else {
        if (i < 0 || order.length < 2) return;
        const at = action === 'left' ? i-1 : action === 'right' ? i+1 : order.indexOf(action);
        if (action !== 'hide' && (at < 0 || at >= order.length || at === i)) return;
        order.splice(i,1);
        if (action !== 'hide') order.splice(at,0,id);
    }
    // Widths alone are a Classic URL. Keep the native column selection explicit.
    params.set('metrics', order.join(','));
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
        width = Math.max(width, name ? size(cell, name.firstChild?.textContent || '') + 80 : size(cell) + 12);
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
        const box = line.querySelector('[name=metrics]');
        box.checked = box.defaultChecked = i < chosen.length;
    });
    packed.value = widths;
    packed.disabled = !widths;
    form.dispatchEvent(new Event('ultros:columns'));
}

// Job sets skip columns that do not apply to the current gear or world.
// Keep explicit selections beside their next surviving neighbour so they
// return when the scope changes. Moves still operate on visible columns.
function retainJobColumns(params, shown) {
    const requested = [...picker().querySelectorAll('.tc-col-choices input[type=checkbox][name=metrics]')]
        .filter(box => box.checked).map(box => box.value);
    const order = params.get('metrics').split(',');
    let at = order.length;
    for (const id of requested.reverse()) {
        const index = order.indexOf(id);
        if (index >= 0) at = index;
        else if (!shown.includes(id) && ['ilvl','lv','hq','vendor','world'].includes(id)) order.splice(at, 0, id);
    }
    params.set('metrics', order.join(','));
}

async function apply(table, th, action, signal, value) {
    const shown = headings(table.tHead.rows[0]).map(key), here = new URLSearchParams(location.search);
    // An analyzer's export link includes implicit defaults as well as edits
    // published by the board. A bare location.search would lose those.
    const link = table.closest('#tc-results')?.querySelector('.tc-export-all'), form = picker();
    const query = link ? new URL(link.href).searchParams : new URLSearchParams(here);
    if (link && !here.has('world')) query.delete('world');
    if (!link && !WIDTHS.test(here.get('col-widths'))) {
        // Older addresses pack the widths differently. The picker has them
        // the way the server read them.
        const packed = form?.elements.namedItem('col-widths');
        if (packed?.value && !packed.disabled) query.set('col-widths', packed.value);
        else query.delete('col-widths');
    }
    const id = key(th), params = layout(query, shown, id, action, action === 'fit' ? fit(table, th) : value);
    if (!params) return;
    const jobset = jobGrid();
    if (jobset) retainJobColumns(params, shown);
    const href = '?' + params + (link ? '#tc-results' : jobset ? '#tc-jobset-other' : '#tc-table-page');
    const metrics = params.get('metrics').split(','), widths = params.get('col-widths') || '';
    // A hidden heading hands the focus to the one that takes its place.
    const rest = shown.filter(k => k !== id);
    const focus = action === 'hide' ? rest[shown.indexOf(id)] ?? rest.at(-1) : action === 'before' || action === 'after' ? value : id;
    if (!table.dispatchEvent(new CustomEvent('ultros:layout', {
        bubbles:true, cancelable:true, detail:{metrics, widths, href, focus},
    }))) return tick(form, metrics, widths);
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
        if (!target?.cellIndex || target === th) return;
        const {left, width} = target.getBoundingClientRect();
        apply(table, th, 'drop', lifetime, {target:key(target), after:event.clientX > left + width / 2});
    }, {signal});
}

// Match Classic's 500 ms hold and 10 px tolerance on each axis. Keep normal
// scrolling and taps native. A browser can also send contextmenu mid-hold.
const holds = new WeakMap();
function touch(event, table, th, signal) {
    const pending = holds.get(table);
    const {type, pointerId, clientX, clientY} = event;
    if (type !== 'pointerdown') {
        if (!pending || pointerId !== pending.pointerId) return;
        if (type === 'pointermove') {
            if (Math.abs(clientX - pending.clientX) <= 10 && Math.abs(clientY - pending.clientY) <= 10) return;
        }
        if (pending.shown) pending.release();
        else pending.cancel();
        return;
    }
    pending?.cancel();
    if (event.button !== 0 || event.target.closest('button,.tc-size-grip')) return;
    let timer;
    const cancel = () => {
        clearTimeout(timer);
        holds.delete(table);
        signal.removeEventListener('abort', cancel);
        table.removeEventListener('click', suppressSort, {capture:true});
    };
    function suppressSort(e) {
        if (!e.detail || header(e.target) !== th) return;
        e.preventDefault();
        e.stopImmediatePropagation();
        cancel();
    }
    const press = {
        th, pointerId, clientX, clientY, cancel,
        release() {
            clearTimeout(timer);
            timer = setTimeout(cancel, 600);
        },
        show() {
            if (press.shown || signal.aborted || !table.contains(th)) return;
            clearTimeout(timer);
            press.shown = true;
            table.addEventListener('click', suppressSort, {capture:true});
            menuAt(event, table, th, signal);
        },
    };
    holds.set(table, press);
    signal.addEventListener('abort', cancel, {once:true});
    // Count time spent loading this module towards the gesture.
    timer = setTimeout(press.show, Math.max(0, 500 - (performance.now() - event.timeStamp)));
}

const labels = {
    en:['Insert column before…','Insert column after…','Search available columns','Sale history (selected window)','Sale history ({{days}}d)','Listings','No columns match your search.'],
    ja:['前に列を挿入…','後に列を挿入…','追加できる列を検索','販売履歴（選択した期間）','販売履歴（{{days}}日）','出品','検索に一致する列はありません。'],
    de:['Spalte davor einfügen…','Spalte danach einfügen…','Verfügbare Spalten suchen','Verkaufshistorie (gewählter Zeitraum)','Verkaufshistorie ({{days}} T.)','Angebote','Keine Spalten passen zu deiner Suche.'],
    fr:['Insérer une colonne avant…','Insérer une colonne après…','Rechercher des colonnes','Historique des ventes (période choisie)','Historique des ventes ({{days}} j)','Annonces','Aucune colonne ne correspond à votre recherche.'],
    ko:['앞에 열 삽입…','뒤에 열 삽입…','추가할 열 검색','판매 이력 (선택한 기간)','판매 이력 ({{days}}일)','매물','검색과 일치하는 열이 없습니다.'],
    cn:['在前面插入列…','在后面插入列…','搜索可用列','成交历史（所选时段）','成交历史（{{days}}天）','挂单','没有符合搜索条件的列。'],
    tc:['在前面插入欄位…','在後面插入欄位…','搜尋可用欄位','成交歷史（所選時段）','成交歷史（{{days}}天）','掛單','沒有符合搜尋條件的欄位。'],
};

// Match the picker groups in analyzer_kit/market.rs. Page-specific columns
// stay ungrouped, ahead of the shared market columns.
function pickerGroup(id, selected, history, listings) {
    const stat = /^market-(?:sale-min|sale-median|sale-avg|sales-per-day|cadence|units|sales|vwap|gil)(?:-(1|7|30|90))?$/.exec(id);
    if (stat) return stat[1] ? history.replace('{{days}}', stat[1]) : selected;
    if (/^market-(?:alive|alive-units|sellers|listing-age|oldest-listing|floor-min|floor-max|floor-30|listings-added|listings-removed|time-to-sell|days-of-stock|undercuts|undercut-pct|listing-hours|undercut-hours)$/.test(id)) return listings;
    return '';
}

function insertion(menu, th, commit, place) {
    const form = picker();
    if (!form) return;
    // A draft may not be on the table yet. Only its headings tell which
    // columns are hidden.
    const shown = new Set(headings(th.parentElement).map(key));
    const choices = [...form.querySelectorAll('.tc-col-choices input[name=metrics]')]
        .filter(box => box.type !== 'hidden' && !box.disabled && !shown.has(box.value));
    if (!choices.length) return;
    const [before, after, search, selected, history, listings, empty] = labels[document.documentElement?.dataset.locale] || labels.en;
    const wrapper = document.createElement('div');
    wrapper.className = 'tc-insert';
    wrapper.onclick = e => e.stopPropagation();
    const panel = document.createElement('div');
    panel.id = 'tc-insert-picker';
    panel.hidden = true;
    const input = Object.assign(document.createElement('input'), {type:'search', placeholder:search});
    input.setAttribute('aria-label', search);
    const options = document.createElement('div');
    options.className = 'tc-insert-options';
    panel.append(input, options);
    let side;
    const render = () => {
        const query = input.value.toLowerCase();
        const groups = new Map([['', []]]);
        for (const box of choices) {
            const label = box.closest('label').textContent.trim();
            if (!label.toLowerCase().includes(query)) continue;
            const group = pickerGroup(box.value, selected, history, listings);
            if (!groups.has(group)) groups.set(group, []);
            groups.get(group).push(Object.assign(document.createElement('button'), {
                type:'button', textContent:label, value:box.value, onclick:() => commit(side, box.value),
            }));
        }
        options.replaceChildren();
        for (const [label, buttons] of groups) {
            if (label) {
                const heading = document.createElement('span');
                heading.textContent = label;
                heading.setAttribute('data-column-picker-group','');
                options.append(heading);
            }
            options.append(...buttons);
        }
        if (!options.children.length) {
            const status = document.createElement('span');
            status.setAttribute('role', 'status');
            status.textContent = empty;
            options.append(status);
        }
        options.scrollTop = 0;
        place();
    };
    input.oninput = render;
    const toggles = ['before','after'].map((value, index) => {
        const button = Object.assign(document.createElement('button'), {
            type:'button', value, textContent:index ? after : before, disabled:!index && !th.cellIndex,
        });
        button.setAttribute('aria-controls', panel.id);
        button.setAttribute('aria-expanded', 'false');
        button.onclick = event => {
            side = side === value ? null : value;
            for (const toggle of toggles) toggle.setAttribute('aria-expanded', String(side === toggle.value));
            panel.hidden = !side;
            if (!side) return place();
            render();
            if (!event.detail) input.focus();
        };
        return button;
    });
    wrapper.append(...toggles, panel);
    menu.append(wrapper);
}

// Tab would leave the menu open behind it.
function cycle(event, menu) {
    if (event.key !== 'Tab') return;
    event.preventDefault();
    const items = [...menu.querySelectorAll('button:enabled,input')].filter(node => !node.closest('[hidden]'));
    const i = items.indexOf(event.target) + (event.shiftKey ? -1 : 1);
    items[(i + items.length) % items.length].focus();
}

function menuAt(event, table, th, signal) {
    const menu = document.getElementById('tc-column-menu');
    if (!menu?.showPopover) return;
    if (menu.matches(':popover-open')) menu.hidePopover();
    menu.querySelector('.tc-insert')?.remove();
    const heads = headings(th.parentElement), at = heads.indexOf(th), last = heads.length - 1;
    menu.setAttribute('aria-label', th.dataset.rankLabel);
    for (const button of menu.children) {
        button.disabled = button.value !== 'fit' && (!at || last < 2 ||
            button.value === 'hide' && key(th) === 'price' && jobGrid() ||
            button.value === 'left' && at === 1 ||
            button.value === 'right' && at === last);
    }
    const commit = (action, value) => {
        if (!action || signal.aborted) return;
        menu.hidePopover();
        return apply(table, th, action, signal, value);
    };
    const rect = (event.target.closest('tbody td,tbody th') || th).getBoundingClientRect();
    const place = () => {
        menu.style.left = Math.max(0, Math.min(event.clientX ?? rect.left, innerWidth - menu.offsetWidth)) + 'px';
        menu.style.top = Math.max(0, Math.min(event.clientY ?? rect.bottom, innerHeight - menu.offsetHeight)) + 'px';
    };
    insertion(menu, th, commit, place);
    menu.onclick = e => commit(e.target.closest('button')?.value);
    menu.onkeydown = e => {
        // Escape in a search input can otherwise just clear its text.
        if (e.key === 'Escape' && !e.isComposing && !e.defaultPrevented) {
            e.preventDefault();
            menu.hidePopover();
        } else cycle(e, menu);
    };
    menu.showPopover();
    if (event.type === 'keydown') {
        const opener = event.target;
        // When the popover closes, leave focus alone if the user
        // has since moved on or the virtual board has recycled the row.
        menu.addEventListener('beforetoggle', () => {
            if (opener.isConnected && menu.contains(document.activeElement)) opener.focus({preventScroll:true});
        }, {once:true, signal});
    }
    place();
    menu.querySelector('button').focus({preventScroll:true});
}

/** `th` heads the column of the event's target, which may be a cell below it. */
export function handle(event, table, {lifetime:signal}, th) {
    if (signal.aborted || !table.contains(event.target)) return;
    if (event.type === 'keydown' && document.activeElement !== event.target) return;
    if (event.type.startsWith('pointer')) return touch(event, table, th, signal);
    const pending = holds.get(table);
    if (event.type === 'contextmenu' && pending && pending.th === th) return pending.show();
    pending?.cancel();
    if (event.type === 'dragstart') return startDrag(table, th, signal);
    return menuAt(event, table, th, signal);
}
