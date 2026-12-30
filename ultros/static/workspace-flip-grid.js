// Loaded when a reader first moves through a ranking table with the keyboard.
// Column menus, dragging and widths live in workspace-headings.js.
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

/** The board scrolled the focused cell away. The next key resumes from it. */
export function parkCell(scroller, tr, column, source, signal) {
    if (document.activeElement !== scroller) return;
    const resume = event => {
        const {key, ctrlKey} = event;
        if (event.target !== scroller || event.defaultPrevented || event.altKey || event.metaKey || event.shiftKey) return;
        if (key !== 'Home' && key !== 'End' && (ctrlKey || !/^(Arrow|Page)/.test(key))) return;
        source.reveal(tr);
        // The cache may have rebuilt this row during a long scroll.
        const cell = source.near(tr, 0)?.cells[column];
        if (!cell) return;
        cell.tabIndex = -1;
        cell.focus({preventScroll:true});
        cell.dispatchEvent(new KeyboardEvent('keydown', event));
        event.preventDefault();
    };
    scroller.addEventListener('keydown', resume, {signal});
    scroller.addEventListener('blur', () => scroller.removeEventListener('keydown', resume), {signal, once:true});
}

/** `source` is the inspector's view of the rows, in the tables that have one. */
export function handle(event, table, {source, lifetime:signal}) {
    if (signal.aborted || !table.contains(event.target) || document.activeElement !== event.target) return;
    navigate(event, table, source, signal);
}
