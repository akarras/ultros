// Loaded on a header gesture or keyboard navigation. Reuse the server's
// column layout so links, saved views, CSV and the next request all agree.
const revision = new URL(import.meta.url).search;
const header = target => target.closest('thead th[data-width-key]');
const key = th => th.dataset.widthKey;
const jobGrid = () => document.getElementById('tc-columns')?.getAttribute('action') === '#tc-jobset-other';

export function layout(query, columns, id, action, value) {
    const params = new URLSearchParams(query);
    // The native metrics list replaces any Classic column selection or order.
    for (const name of ['cols','show-cols','hide-cols','col-order','layout','l']) params.delete(name);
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

// The server applies Classic ordering to the picker before dropping
// unavailable headings. Ignore pending checkbox edits and hidden twins.
function jobColumns() {
    const form = document.getElementById('tc-columns');
    return [...form.querySelectorAll('.tc-col-choices input[type=checkbox][name=metrics]')]
        .filter(box => box.defaultChecked).map(box => box.value);
}

// Job sets skip columns that do not apply to the current gear or world.
// Keep explicit selections beside their next surviving neighbour so they
// return when the scope changes. Moves still operate on visible columns.
function retainJobColumns(params, shown, requested) {
    const order = params.get('metrics').split(',');
    let at = order.length;
    for (const id of requested.reverse()) {
        const index = order.indexOf(id);
        if (index >= 0) at = index;
        else if (!shown.includes(id) && ['ilvl','lv','hq','vendor','world'].includes(id)) order.splice(at, 0, id);
    }
    params.set('metrics', order.join(','));
}

async function apply(table, th, action, signal, insert) {
    const heads = [...table.querySelectorAll('thead th[data-width-key]')];
    const shown = heads.map(key);
    const here = new URLSearchParams(location.search);
    const jobset = jobGrid();
    const requested = jobset ? jobColumns() : [];
    // The export link includes implicit defaults as well as edits published
    // by the board. A bare location.search would lose those defaults.
    const csv = document.querySelector('#tc-results .tc-export-all');
    const query = csv ? new URL(csv.href).searchParams : new URLSearchParams();
    if (csv) {
        if (!here.has('world')) query.delete('world');
    } else {
        // Explorer and Exchange normalize legacy layouts in the Columns form.
        // Take the applied order from the headings, ignoring draft checkboxes.
        for (const field of document.querySelectorAll('#tc-columns input[type=hidden][name]')) {
            if (field.defaultValue) query.append(field.name, field.defaultValue);
        }
        // Width edits change the hidden input's defaultValue before Apply.
        // The split URL keeps widths for hidden columns too. Prefer the
        // server's normalized Classic widths unless the editor changed them.
        const packed = here.get('col-widths');
        if (packed && packed.length <= 16384 && /^(?:[\w-]+\.\d{1,3}\.)*[\w-]+\.\d{1,3}$/.test(packed)) {
            query.set('col-widths', packed);
        } else if (document.querySelector('#tc-columns .tc-size-field')) {
            const widths = heads.filter(h => h.style.minWidth).map(h => key(h) + '.' + parseFloat(h.style.minWidth));
            // Unavailable job columns have no editor or heading. Their
            // normalized widths remain untouched in the packed form field.
            const parts = (query.get('col-widths') || '').split('.');
            for (let i = 0; i+1 < parts.length; i += 2) {
                if (requested.includes(parts[i]) && !shown.includes(parts[i])) widths.push(parts[i] + '.' + parts[i+1]);
            }
            if (widths.length) query.set('col-widths', widths.join('.'));
            else query.delete('col-widths');
        }
    }
    const params = layout(query, shown, key(th), action, action === 'fit' ? fit(table, th) : insert);
    if (!params) return;
    if (requested.length) retainJobColumns(params, shown, requested);
    const {visit} = await import('./workspace-runtime.js' + revision);
    if (signal.aborted) return;
    visit('?' + params + (csv ? '#tc-results' : jobset ? '#tc-jobset-other' : '#tc-table-page'));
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
    en:['Auto-fit column','Move left','Move right','Hide column','Insert column before…','Insert column after…','Search available columns','Sale history (selected window)','Sale history ({{days}}d)','Listings','No columns match your search.'],
    ja:['列幅を自動調整','左に移動','右に移動','列を非表示','前に列を挿入…','後に列を挿入…','追加できる列を検索','販売履歴（選択した期間）','販売履歴（{{days}}日）','出品','検索に一致する列はありません。'],
    de:['Breite automatisch anpassen','Nach links verschieben','Nach rechts verschieben','Spalte ausblenden','Spalte davor einfügen…','Spalte danach einfügen…','Verfügbare Spalten suchen','Verkaufshistorie (gewählter Zeitraum)','Verkaufshistorie ({{days}} T.)','Angebote','Keine Spalten passen zu deiner Suche.'],
    fr:['Ajuster la largeur','Déplacer à gauche','Déplacer à droite','Masquer la colonne','Insérer une colonne avant…','Insérer une colonne après…','Rechercher des colonnes','Historique des ventes (période choisie)','Historique des ventes ({{days}} j)','Annonces','Aucune colonne ne correspond à votre recherche.'],
    ko:['열 너비 자동 맞춤','왼쪽으로 이동','오른쪽으로 이동','열 숨기기','앞에 열 삽입…','뒤에 열 삽입…','추가할 열 검색','판매 이력 (선택한 기간)','판매 이력 ({{days}}일)','매물','검색과 일치하는 열이 없습니다.'],
    cn:['自动调整列宽','向左移动','向右移动','隐藏列','在前面插入列…','在后面插入列…','搜索可用列','成交历史（所选时段）','成交历史（{{days}}天）','挂单','没有符合搜索条件的列。'],
    tc:['自動調整欄寬','向左移動','向右移動','隱藏欄位','在前面插入欄位…','在後面插入欄位…','搜尋可用欄位','成交歷史（所選時段）','成交歷史（{{days}}天）','掛單','沒有符合搜尋條件的欄位。'],
};

// Flip Finder ships its menu. Other tables create one on the first gesture.
function columnMenu(table, names) {
    const menu = document.createElement('div');
    menu.id = 'tc-flip-menu';
    menu.popover = 'auto';
    menu.setAttribute('role','group');
    for (const [i,value] of ['fit','left','right','hide'].entries()) {
        menu.append(Object.assign(document.createElement('button'), {type:'button', value, textContent:names[i]}));
    }
    table.parentElement.before(menu);
    return menu;
}

// Match the picker groups in analyzer_kit/market.rs. Page-specific columns
// stay ungrouped, ahead of the shared market columns.
function pickerGroup(id, selected, history, listings) {
    const stat = /^market-(?:sale-min|sale-median|sale-avg|sales-per-day|cadence|units|sales|vwap|gil)(?:-(1|7|30|90))?$/.exec(id);
    if (stat) return stat[1] ? history.replace('{{days}}', stat[1]) : selected;
    if (/^market-(?:alive|alive-units|sellers|listing-age|oldest-listing|floor-min|floor-max|floor-30|listings-added|listings-removed|time-to-sell|days-of-stock|undercuts|undercut-pct|listing-hours|undercut-hours)$/.test(id)) return listings;
    return '';
}

function insertion(menu, th, names, commit, place) {
    const form = document.getElementById('tc-columns');
    if (!form) return;
    // A user may have an unsubmitted draft. Only the rendered headers tell
    // us which of the server's optional columns are actually hidden.
    const shown = new Set([...th.parentElement.cells].map(key));
    const choices = [...form.querySelectorAll('.tc-col-choices input[name=metrics]')]
        .filter(box => box.type !== 'hidden' && !box.disabled && !shown.has(box.value));
    if (!choices.length) return;
    const [,,,,before, after, search, selected, history, listings, empty] = names;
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

function menuAt(event, table, th, signal) {
    const names = labels[document.documentElement?.dataset.locale] || labels.en;
    const menu = document.getElementById('tc-flip-menu') || columnMenu(table, names);
    if (!menu?.showPopover) return;
    if (menu.matches(':popover-open')) menu.hidePopover();
    if (menu.lastElementChild?.className === 'tc-insert') menu.lastElementChild.remove();
    const last = [...th.parentElement.cells].filter(key).length - 1;
    menu.setAttribute('aria-label', th.dataset.rankLabel || th.textContent.replace(/[↑↓]/g,'').trim());
    for (const button of menu.children) {
        button.disabled = button.value !== 'fit' && (!th.cellIndex || last < 2 ||
            button.value === 'hide' && key(th) === 'price' && jobGrid() ||
            button.value === 'left' && th.cellIndex === 1 ||
            button.value === 'right' && th.cellIndex === last);
    }
    const commit = (action, insert) => {
        if (!action || signal.aborted) return;
        menu.hidePopover();
        return apply(table, th, action, signal, insert);
    };
    const rect = (event.target.closest('tbody td,tbody th') || th).getBoundingClientRect();
    const place = () => {
        menu.style.left = Math.max(0, Math.min(event.clientX ?? rect.left, innerWidth - menu.offsetWidth)) + 'px';
        menu.style.top = Math.max(0, Math.min(event.clientY ?? rect.bottom, innerHeight - menu.offsetHeight)) + 'px';
    };
    insertion(menu, th, names, commit, place);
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

const visible = node => node.checkVisibility
    ? node.checkVisibility({visibilityProperty:true}) : node.getClientRects().length > 0;

const controls = root => [...root.querySelectorAll('a[href],button:enabled,input:enabled,summary')].filter(visible);
function cycle(event, root) {
    if (event.key !== 'Tab' || event.defaultPrevented) return;
    // Expanding vendor details can add controls while the cell has focus.
    const items = controls(root);
    if (!items.length) return;
    event.preventDefault();
    const i = items.indexOf(event.target) + (event.shiftKey ? -1 : 1);
    items[(i + items.length) % items.length].focus();
}

// Enter/F2 enters the cell's controls. Ordinary Tab outside this mode still
// follows the page's native links and buttons.
function interact(cell, signal) {
    const first = controls(cell)[0];
    if (!first) return false;
    if (first === document.activeElement) return true;
    const life = new AbortController();
    const stop = () => life.abort();
    const options = {signal:life.signal};
    signal.addEventListener('abort', stop, options);
    cell.addEventListener('focusout', e => {
        if (!cell.contains(e.relatedTarget)) stop();
    }, options);
    cell.addEventListener('keydown', e => {
        if (e.key === 'Escape') {
            e.preventDefault();
            e.stopPropagation();
            stop();
            cell.focus();
        } else cycle(e, cell);
    }, {...options, capture:true});
    if (cell.tabIndex !== 0) cell.tabIndex = -1;
    first.focus();
    return true;
}

function moveRow(table, row, source, key) {
    const head = table.tHead, header = head.rows[0], rows = table.tBodies[0].rows;
    if (!rows.length) return header;
    // Compact cards paginate with Show more. An End key must not mount
    // thousands of cards. Dense tables can jump anywhere in the ranking.
    const cards = matchMedia('(max-width: 720px)').matches && !document.getElementById('tc-dense')?.checked;
    const board = !cards && source?.records;
    const count = board ? source.size() : rows.length;
    const origin = row === header ? rows[0] : row;
    // The board counts both the heading and the filter row in aria-rowindex.
    const index = board ? Number(origin.getAttribute('aria-rowindex')) - 2 : origin.sectionRowIndex + 1;
    let next = row === header ? 0 : index;
    if (key === 'Home') next = 0;
    else if (key === 'End') next = count;
    else {
        let step = 1;
        if (key.startsWith('Page')) {
            // The virtual board also puts a spacer for offscreen rows in
            // thead. Only the sticky heading and filter row cover the body.
            const sticky = header.offsetHeight + (head.rows[1]?.offsetHeight || 0);
            const space = Math.min(innerHeight, table.parentElement.clientHeight) - sticky;
            step = Math.max(1, Math.floor(space / origin.offsetHeight));
        }
        next += key.endsWith('Down') ? step : -step;
    }
    next = Math.max(cards ? 1 : 0, Math.min(next, count));
    if (!next) return header;
    if (!board) return rows[next - 1];
    const dest = source.near(origin, next - index);
    if (dest) source.reveal(dest);
    return dest;
}

function navigate(event, table, source, signal) {
    const {target, key} = event;
    const row = target.closest('tr');
    const cell = target.closest('td,th');
    if (!row) return;
    if (key === 'Escape') return (source ? row : table.parentElement).focus();
    if (key === 'Enter' || key === 'F2') {
        if (!interact(cell || row.cells[0], signal) && key === 'Enter' && source) row.click();
        return;
    }
    const horizontal = key === 'ArrowRight' || key === 'ArrowLeft';
    const edge = key === 'Home' || key === 'End';
    const next = horizontal || (edge && !event.ctrlKey) ? row : moveRow(table, row, source, key);
    if (!next) return;
    const inHead = next === table.tHead.rows[0];
    const step = key === 'ArrowLeft' || key === 'End' ? -1 : 1;
    let at = cell?.cellIndex ?? 0;
    if (horizontal) at += step;
    if (edge) at = key === 'Home' ? 0 : next.cells.length - 1;
    // The card's source/DC and missing prices may be display:none. Keep
    // moving in the requested direction instead of focusing a hidden cell.
    const available = c => (!inHead || c.dataset.widthKey) && visible(c);
    while (next.cells[at] && !available(next.cells[at])) at += step;
    const dest = next.cells[at] || (!horizontal && [...next.cells].reverse().find(available));
    if (!dest) return;
    const focus = inHead ? dest.querySelector('a') || dest : dest;
    if (!inHead && focus.tabIndex !== 0) focus.tabIndex = -1;
    focus.focus({preventScroll:true});
    focus.scrollIntoView({block:'nearest', inline:'nearest'});
}

export function handle(event, table, {source, lifetime:signal}, th) {
    if (signal.aborted || !table.contains(event.target)) return;
    if (event.type === 'keydown' && document.activeElement !== event.target) return;
    if (event.type.startsWith('pointer')) return touch(event, table, th, signal);
    const pending = holds.get(table);
    if (event.type === 'contextmenu' && pending && pending.th === th) return pending.show();
    pending?.cancel();
    if (event.type === 'dragstart') return startDrag(table, th, signal);
    if (th) return menuAt(event, table, th, signal);
    navigate(event, table, source, signal);
}
