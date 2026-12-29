// Loaded when a reader first moves through Flip Finder with the arrow keys.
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
