// Loaded when a reader first changes a column on a live board. The ranking is
// already in the page, so hiding, showing, moving and sizing need no request.
// Only a column the ranking came without does. workspace-board.js owns the
// rows and the view, and hands over what it takes to rearrange them.
const revision = new URL(import.meta.url).search;

// The address holds both. Widths pair keys and pixels: cost.90.profit.120
export function readWidths(packed) {
    const parts = (packed || '').split('.'), widths = new Map();
    for (let i = 1; i < parts.length; i += 2) widths.set(parts[i - 1], parts[i]);
    return widths;
}
/** The amount beside a phone row's name. Mirrors `headline` in topcoat/analysis.rs. */
export function headline(cols, charts) {
    const keys = cols.map(col => col.key);
    return ['profit_per_day', 'profit', 'value', 'efficiency', 'pct_change'].find(key => keys.includes(key))
        ?? keys.findLast(key => key !== 'trend' && !charts.has(key));
}
/** The "Market data" link keeps the reader's own columns and adds or drops the rest. */
export function marketColumns(keys, linked) {
    const market = key => key.startsWith('market-');
    return [...keys.filter(key => !market(key)), ...linked.filter(market)];
}

// Put `cells` between the first and last cell of a line. Cells that already
// follow each other stay where they are, and so does the focus inside them.
function place(line, cells) {
    const keep = new Set(cells);
    for (const cell of [...line.cells].slice(1, -1)) if (!keep.has(cell)) cell.remove();
    let next = line.cells[1];
    for (const cell of cells) {
        if (cell === next) next = next.nextElementSibling;
        else line.insertBefore(cell, next);
    }
}

const frames = new WeakMap();
/** Headings and filter boxes outlive being hidden, with whatever was typed in them. */
function frameOf(grid) {
    let frame = frames.get(grid);
    if (!frame) {
        frame = {heads:new Map(grid.heads), boxes:new Map(), blank:new Set(), stubs:new Map()};
        [...grid.heads.keys()].forEach((key, i) => frame.boxes.set(key, grid.narrow.cells[i]));
        frames.set(grid, frame);
        if (!grid.one('.tc-trace', grid.table.tBodies[0])) {
            // The page opened without this chart. Match its server markup.
            const box = grid.el('div');
            box.innerHTML = '<svg class="tc-trace" viewBox="0 0 96 24" role="img"><desc></desc><path fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round" stroke-linecap="round"/></svg>';
            grid.chart = box.firstChild;
        }
    }
    return frame;
}

function heading({el, charts, results}, col) {
    const th = el('th'), plain = col.key === 'trend' || charts.has(col.key);
    th.setAttribute('role', 'columnheader');
    th.dataset.widthKey = col.key;
    th.dataset.rankLabel = col.label;
    th.append(plain ? el('span', col.label) : el('a', col.label, 'tc-rank'));
    // The header menu and dragging are Flip Finder's. See workspace-tables.js.
    if (results.dataset.tool === 'flip-finder') {
        th.draggable = true;
        if (plain) th.tabIndex = 0;
    }
    return th;
}

/** Stands in for a column that is still on its way. Flip Finder's charts are
 *  empty in every ranking and load for the rows in view. */
function stub({one, results, charts}, key) {
    const box = one('#tc-columns [name=metrics][value="' + CSS.escape(key) + '"]', results);
    const pending = !charts.has(key) || results.dataset.tool !== 'flip-finder';
    return {key, label:box?.closest('label').textContent || key, unit:'none', pending, text:{d:[pending ? '…' : '']}, class:{d:[pending ? 'tc-dim' : '']}};
}

function show(grid, keys, next = {}) {
    const {table, rows, numbers, pattern, heads, narrow, sizer, el} = grid;
    const frame = frameOf(grid), before = grid.cols, held = (next.pack || grid.pack).byKey;
    const cols = keys.map(key => {
        if (!held.has(key) && !frame.stubs.has(key)) frame.stubs.set(key, stub(grid, key));
        return held.get(key) || frame.stubs.get(key);
    });
    // Rows elsewhere in the ranking are rebuilt when they scroll into view.
    // The inspector still holds the selected and the pinned one.
    for (const [index, tr] of rows) if (!tr.isConnected && !tr.matches('.tc-selected,.tc-pinned')) rows.delete(index);
    const lines = [pattern, ...rows.values()].map(tr => ({tr, cells:new Map(before.map((col, i) => [col.key, tr.cells[i + 1]]))}));
    const old = new Map(before.map(col => [col.key, col]));

    heads.forEach((_, key) => { if (key !== 'item') heads.delete(key); });
    for (const col of cols) {
        if (!frame.heads.has(col.key)) frame.heads.set(col.key, heading(grid, col));
        heads.set(col.key, frame.heads.get(col.key));
    }
    grid.use({...next, cols});
    place(table.tHead.rows[0], cols.map(col => heads.get(col.key)));
    place(narrow, cols.map(col => {
        // A box made before its column arrived cannot filter anything.
        if (!frame.boxes.has(col.key) || frame.blank.has(col.key) && !col.pending) {
            frame.boxes.set(col.key, grid.box(col.key));
            if (col.pending) frame.blank.add(col.key); else frame.blank.delete(col.key);
        }
        return frame.boxes.get(col.key);
    }));
    place(sizer, cols.map(grid.size));
    for (const {tr, cells} of lines) {
        const index = numbers.get(tr);
        place(tr, cols.map(col => {
            let td = cells.get(col.key);
            if (!td) {
                td = el('td');
                td.setAttribute('role', 'cell');
                td.dataset.field = col.key;
                td.dataset.column = col.label;
            } else if (next.pack || old.get(col.key) === col) return td;
            if (index !== undefined && !next.pack) grid.write(td, col, index);
            return td;
        }));
    }
    // Phones show every column a reader chose, as the server does.
    table.dataset.own = 'true';
    table.dataset.headline = headline(cols, grid.charts) || '';
    if (cols.some(col => col.pending)) table.setAttribute('aria-busy', 'true');
    else table.removeAttribute('aria-busy');
}

// Prices can move between two requests, so a newer ranking replaces the old
// one whole. The rows on screen and the reader's selection follow their trade.
function replace(grid, pack) {
    const {rows, numbers, at, build} = grid;
    const name = (source, row) => [source.item[row], at(source.quality, row), at(source.meta, row), at(source.action, row)].join('|');
    const wanted = new Map();
    for (const [index, tr] of rows) if (tr.isConnected || tr.matches('.tc-selected,.tc-pinned')) wanted.set(name(grid.pack, index), tr);
    const found = new Map();
    for (let row = 0; row < pack.item.length && wanted.size; row++) {
        const id = name(pack, row), tr = wanted.get(id);
        if (tr) { found.set(row, tr); wanted.delete(id); }
    }
    show(grid, grid.cols.map(col => col.key), {pack});
    // This trade is gone, though the inspector may still describe it.
    for (const tr of wanted.values()) {
        numbers.delete(tr);
        for (const td of tr.cells) if (td.textContent === '…') td.textContent = '—';
    }
    rows.clear();
    for (const [row, tr] of found) {
        rows.set(row, tr);
        numbers.set(tr, row);
        build(row, tr);
    }
}

// The server still had this ranking, so only the missing columns came back.
function merge(grid, part) {
    const {pack, rows, build} = grid, cols = [...pack.cols, ...part.cols];
    const moved = JSON.stringify(part.warning) !== JSON.stringify(pack.warning);
    const byKey = new Map([['item', pack.byKey.get('item')], ...cols.map(col => [col.key, col])]);
    // Leave the first pack as it is. Back and forward may open it again.
    grid.use({pack:{...pack, cols, byKey, warning:part.warning, trace:part.trace ?? pack.trace}});
    show(grid, grid.cols.map(col => col.key));
    // A score adds its own cautions beside the names.
    if (moved) for (const [row, tr] of rows) build(row, tr);
}

async function supply(grid) {
    const frame = frameOf(grid), {lifetime} = grid;
    if (frame.loading) return;
    frame.loading = true;
    try {
        for (;;) {
            const missing = grid.cols.filter(col => col.pending).map(col => col.key);
            if (!missing.length) return;
            // Ask for what is here as well, so bringing a hidden column back
            // stays free.
            const url = new URL(grid.url);
            url.searchParams.set('metrics', [...grid.pack.cols.map(col => col.key), ...missing].join(','));
            url.searchParams.set('snapshot', grid.pack.snapshot);
            url.searchParams.set('only', missing.join(','));
            const pack = await grid.load(url.href);
            if (lifetime.aborted) return;
            const whole = Boolean(pack.item), usable = whole ? pack.item.length : pack.snapshot === grid.pack.snapshot;
            if (!usable || missing.some(key => !pack.byKey.has(key))) throw Error('Incomplete ranking');
            if (whole) replace(grid, pack); else merge(grid, pack);
            settle(grid);
        }
    } catch {
        if (!lifetime.aborted) await reopen(grid);
    } finally { frame.loading = false; }
}
/** The address already names this view, so the server can take over. */
async function reopen(grid) {
    const {visit} = await import('./workspace-runtime.js' + revision);
    if (!grid.lifetime.aborted) visit('?' + grid.address() + '#tc-results');
}

function settle(grid) {
    grid.update(false);
    grid.layout();
    grid.source.redraw?.();
    history(grid);
    const link = grid.one('.tc-market-fields', grid.results);
    if (link) {
        const [query, hash] = link.getAttribute('href').slice(1).split('#'), params = new URLSearchParams(query);
        const keys = marketColumns(grid.cols.map(col => col.key), (params.get('metrics') || '').split(','));
        if (keys.length) params.set('metrics', keys.join(',')); else params.delete('metrics');
        link.setAttribute('href', '?' + params + (hash ? '#' + hash : ''));
    }
}

// The picker lists what the table shows. Its own changes already agree.
function tick({one, all, cols, results}, widths) {
    const form = one('#tc-columns', results), list = form && one('.tc-col-choices', form);
    if (!list) return;
    const keys = cols.map(col => col.key), packed = form.elements.namedItem('col-widths');
    const same = all('input:checked', list).map(box => box.value).join() === keys.join();
    if (same && packed.value === widths) return;
    if (!same) {
        const lines = new Map([...list.children].map(line => [one('[name=metrics]', line).value, line]));
        const chosen = keys.filter(key => lines.has(key));
        const order = [...new Set([...chosen, ...lines.keys()])];
        order.forEach((key, i) => {
            const line = lines.get(key), box = one('[name=metrics]', line);
            if (list.children[i] !== line) list.insertBefore(line, list.children[i]);
            box.checked = i < chosen.length;
        });
    }
    packed.value = widths;
    packed.disabled = !widths;
    form.dispatchEvent(new Event('ultros:columns'));
}

/** @param {{metrics:string[], widths:string, focus?:string}} next */
export async function arrange(grid, next) {
    const {results, scroller, lifetime, cols, charts, heads, one} = grid;
    if (lifetime.aborted) return;
    const had = cols.map(col => col.key), moved = next.metrics.join() !== had.join();
    if (moved) show(grid, next.metrics, {widths:next.widths});
    else grid.use({widths:next.widths});
    const widths = readWidths(next.widths);
    for (const [key, th] of heads) th.style.minWidth = widths.has(key) ? widths.get(key) + 'px' : '';
    if (widths.has('item')) scroller.style.setProperty('--tc-item-min', widths.get('item') + 'px');
    else scroller.style.removeProperty('--tc-item-min');
    tick(grid, next.widths);
    settle(grid);
    const target = heads.get(next.focus);
    if (target) (one('a', target) || target).focus({preventScroll:true});
    // Other tools draw these charts on the server, one page at a time.
    if (results.dataset.tool !== 'flip-finder' && next.metrics.some(key => charts.has(key) && !had.includes(key))) await reopen(grid);
    else await supply(grid);
}

/** Charts load for the rows in view, whichever of them are on screen. */
export function history(grid) {
    const {charts, table, lifetime} = grid;
    const frame = frameOf(grid);
    if (!frame.history && !grid.cols.some(col => charts.has(col.key) && !col.pending)) return;
    const query = () => {
        const params = new URLSearchParams(grid.url.search);
        params.set('metrics', grid.cols.map(col => col.key).join(','));
        return params;
    };
    frame.history ??= import('./workspace-flip-rows.js' + revision).then(m => m.historyRows(table, query, lifetime));
    frame.history.then(refresh => refresh?.()).catch(() => { frame.history = undefined; });
}
