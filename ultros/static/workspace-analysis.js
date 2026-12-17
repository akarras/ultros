// The downloaded file is exactly the visible page, including the inspector
// notes. This keeps the export consistent with the snapshot a player saw.
export function csvCell(input) {
    let value = (input ?? '').trim();
    if (value === '—') return '';
    // Normalize grouped numbers and the typographic minus. Preserve percent
    // signs so spreadsheet readers import a rate, not an integer.
    if (/^[+−-]?(?:\d{1,3}(?:,\d{3})+|\d+)(?:\.\d+)?%?$/.test(value)) {
        return value.replaceAll(',','').replace('−','-').replace(/^\+/,'');
    }
    if (/^[=+\-@]/.test(value)) value = "'" + value;
    return '"' + value.replaceAll('"','""') + '"';
}

export function pageCsv(table) {
    const headers = [...table.tHead.rows[0].cells].slice(1,-1).map(c=>c.textContent);
    const records = [['Item', 'Context', ...headers, 'Details', 'Market URL']];
    for (const row of table.tBodies[0].rows) {
        const anchor = row.cells[0].querySelector('a');
        records.push([
            anchor.querySelector('span').firstChild.textContent,
            anchor.querySelector('small')?.textContent,
            ...[...row.cells].slice(1,-1).map(cell=>
                cell.querySelector('a[aria-label]')?.getAttribute('aria-label') || cell.textContent
            ),
            row.dataset.note,
            anchor.href
        ]);
    }
    return records.map(row=>row.map(csvCell).join(',')).join('\r\n') + '\r\n';
}

function exportButton({one, el}) {
    const table = one('#tc-trades');
    const results = one('#tc-results');
    const button = el('button','Export page','tc-view-button tc-export');
    button.type = 'button';
    const count = table.tBodies[0].rows.length;
    button.title = 'Download the ' + count + ' rows on this page as CSV';
    button.setAttribute('aria-label','Export page as CSV, ' + count + ' rows');
    button.addEventListener('click',()=>{
        const file = new Blob(['\uFEFF', pageCsv(table)], {type:'text/csv;charset=utf-8'});
        const a = document.createElement('a');
        const number = Number(results.dataset.page) || 1;
        a.download = results.dataset.tool + '-page-' + number + '.csv';
        a.href = URL.createObjectURL(file);
        a.click();
        setTimeout(()=>URL.revokeObjectURL(a.href),30000);
    });
    const all = one('.tc-export-all', results);
    if (!all) return;
    // Keep a direct CSV link when scripts are disabled. Once both exports
    // are available, put them together and explain which snapshot they use.
    const menu = el('details', '', 'tc-dock tc-csv');
    const toggle = el('summary', 'Export');
    const options = el('div', '', 'tc-dock-body');
    button.append(el('small', count + (count === 1 ? ' row' : ' rows') + ' as shown'));
    all.append(el('small', 'Refresh every match'));
    all.replaceWith(menu);
    options.append(button, all);
    menu.append(toggle, options);
    options.addEventListener('click', () => { menu.open = false; toggle.focus(); });
    menu.addEventListener('keydown', e => {
        if (e.key === 'Escape') { menu.open = false; toggle.focus(); }
    });
    document.addEventListener('click', closeExports);
}

// Compare the displayed snapshot, including its rounding. Missing prices,
// timestamps, durations and other text still appear but get no invented delta.
const signed = new Intl.NumberFormat('en-US', {signDisplay:'exceptZero', maximumFractionDigits:6});
export function difference(selected, pinned) {
    const numeric = /^[+-]?\d+(?:\.\d{1,6})?%?$/;
    const a = csvCell(selected);
    const b = csvCell(pinned);
    if (!numeric.test(a) || !numeric.test(b) || a.endsWith('%') !== b.endsWith('%')) return '';
    const delta = parseFloat(a) - parseFloat(b);
    return signed.format(delta).replace('-', '−') + (a.endsWith('%') ? ' pp' : '');
}

function closeExports(event) {
    if (!event.target.closest?.('.tc-csv')) document.querySelector('.tc-csv[open]')?.removeAttribute('open');
}

// Changing the form is local until Apply. A sort link, export or saved view
// still describes the server snapshot, including after a stock refresh.
function watchFilters({one, attach}, {signal, effect}) {
    const fold = one('#tc-filter-fold');
    const form = fold?.querySelector('form');
    const note = one('.tc-unapplied');
    const lifetime = note && attach(form)?.signal;
    if (!lifetime) return;
    const snapshot = source => new URLSearchParams(new FormData(source)).toString();
    // Native controls can change while the modules are loading. Read the
    // server defaults from a detached form, leaving any edits untouched.
    const original = form.cloneNode(true);
    original.reset();
    const applied = snapshot(original);
    const dirty = signal(snapshot(form) !== applied);
    const refresh = () => dirty.set(snapshot(form) !== applied);
    effect(() => { note.hidden = !dirty(); }, lifetime);
    const [apply, undo] = note.querySelectorAll('button');
    apply.addEventListener('click', () => form.requestSubmit());
    undo.addEventListener('click', () => {
        form.reset();
        refresh();
        const toggle = one('summary', fold);
        (toggle.getClientRects().length ? toggle : one('button[type=submit]', form)).focus();
    });
    form.addEventListener('input', refresh, {signal:lifetime});
    form.addEventListener('change', refresh, {signal:lifetime});
}

// A ranking and its filters form one snapshot. Keep the existing document,
// list picker and stock editor alive, then install both server sections in
// the same task. Private on-hand estimates use a separate opt-in POST flow.
function navigation({one, enhanceRanking, revision, savedViews}) {
    const root = one('#tc-analysis');
    if (!root || one('#tc-page[data-navigate], #tc-stock-results')) return;
    const tool = one('#tc-results')?.dataset.tool;
    // Use the server-selected option even when the form has unapplied edits.
    const market = 'select[name=world] option[selected]';
    let world = one(market, root)?.value;
    const worlds = new Set(Array.from(one('select[name=world]',root)?.options || [],o=>o.value));
    const fold = one('#tc-filter-fold', root);
    const tabs = one('.tc-section-tabs', root);
    const active = tabs && one('a[aria-current=true]', tabs);
    const modes = one('.tc-flip-modes .tc-tabs', root);
    const stock = one('#tc-stock-scan', root);
    const stockLink = stock && one('[data-stock-start]', stock);
    if (!tool || !world || !fold || !active || (stock && !stockLink)) return;
    const controls = [
        '#tc-filter-fold > form', '#tc-filter-fold form > a', '#tc-add-rule',
        '.tc-flip-modes a', '.tc-applied-limits a', '.tc-rule-chips a', '#tc-column-filters > a',
        '#tc-trades thead a', '#tc-results .tc-pager :is(a,form)', '#tc-columns', '#tc-columns a',
        '#tc-results .tc-market-fields', '#tc-results .tc-estimates a', '#tc-results .tc-note a',
    ].join(',');
    function accept(url, control) {
        if (url.pathname !== '/' + tool && !url.pathname.startsWith('/' + tool + '/')) return false;
        const query = url.searchParams;
        if (query.has('full') || query.get('on-hand') === '1') return false;
        return !control || control.matches(controls);
    }
    function apply(fragment, url, control) {
        const next = one('#tc-analysis', fragment);
        const results = one('#tc-results', fragment);
        const previous = one('#tc-results');
        const destination = next && one(market, next)?.value;
        if (!next || !previous || results?.dataset.tool !== tool || !one('h2', results) ||
            !destination || !worlds.has(destination) || one('#tc-stock-results', next)) return false;
        const changed = world !== destination;
        const title = one(':scope > .tc-title', next);
        const fresh = one('#tc-filter-fold', next);
        const selected = one('.tc-section-tabs a[aria-current=true][href]', next);
        const scan = one('.tc-flip-modes .tc-tabs', next);
        const start = one('#tc-stock-scan [data-stock-start][href]', next);
        if (!title || !fresh || !selected || Boolean(start) !== Boolean(stock) ||
            Boolean(scan) !== Boolean(modes)) return false;

        const sort = control?.closest('#tc-trades thead');
        const columns = control?.closest('#tc-columns');
        const paging = control?.closest('.tc-pager');
        const switchMode = control?.closest('.tc-flip-modes');
        const filters = control?.matches('#tc-filter-fold > form');
        const left = one('#tc-table-page', previous)?.scrollLeft || 0;
        const details = filters && document.activeElement?.closest('#tc-limits, #tc-model');
        const picker = one(':scope > .tc-title .tc-view-button', root);
        // Changing the table should leave the controls above it in place.
        if (sort || paging || columns) {
            for (const selector of ['#tc-limits','#tc-model','#tc-column-filters','.tc-market-scope']) {
                const after = one(selector, fragment);
                if (after) after.open = !!one(selector)?.open;
            }
        }
        const density = one('#tc-dense', results);
        if (density && one('#tc-dense', previous)?.checked) density.checked = true;
        // These elements own persistent listeners for saved views, tab
        // alignment, mobile folding and browser stock changes.
        one('#tc-views[open]', root)?.close();
        // The active world also determines sibling tool links, the saved
        // view's pinned market, and where on-hand pricing will be applied.
        if (!changed && picker) title.append(picker);
        const freshTabs = selected.closest('.tc-section-tabs');
        tabs.replaceChildren(...freshTabs.childNodes);
        freshTabs.replaceWith(tabs);
        if (modes) {
            modes.replaceChildren(...scan.childNodes);
            scan.replaceWith(modes);
        }
        if (stock) {
            const panel = start.closest('#tc-stock-scan');
            stock.dataset.endpoint = panel.dataset.endpoint;
            stockLink.setAttribute('href', start.getAttribute('href'));
            panel.replaceWith(stock);
        }
        fold.replaceChildren(...fresh.childNodes);
        if (filters) fold.open = false;
        fresh.replaceWith(fold);
        root.replaceChildren(...next.childNodes);
        previous.replaceWith(results);
        world = destination;

        return () => {
            if (changed) savedViews();
            enhanceRanking();
            results.dispatchEvent(new CustomEvent('ultros:offers', {bubbles:true}));
            const table = one('#tc-table-page', results);
            if (table) table.scrollLeft = left;
            const error = one('#tc-column-filters [role=alert]', root);
            if (error) return error;
            if (sort && table) return one('th[aria-sort] a', table) || table;
            if (paging && table) return table;
            if (columns && table) return one('.tc-pick', results);
            if (switchMode) return one('[aria-current=true]', modes);
            if (control?.matches('#tc-add-rule, .tc-rule-chips a') || url.hash === '#tc-column-filters') {
                return one('#tc-column-filters summary', root);
            }
            if (filters) {
                const toggle = one('summary', fold);
                if (toggle.getClientRects().length) return toggle;
                const drawer = details && one('#' + details.id, fold);
                if (drawer) drawer.open = true;
                return one('button', drawer || fold);
            }
            return one('h2', results);
        };
    }
    import('./workspace-navigate.js' + revision)
        .then(({navigate}) => navigate({key:'analysis', accept, apply}))
        .catch(() => { /* Native forms and links remain available. */ });
}

export function inspector(helpers, runtime) {
    const {one, all, el, link, attach} = helpers;
    const {signal, effect, flush} = runtime;
    navigation(helpers);
    watchFilters(helpers, runtime);
    const panel = one('#tc-inspect');
    const lifetime = attach(panel)?.signal;
    if (!lifetime) return;
    exportButton({one, el});
    const table = one('#tc-trades');
    const rows = all('tbody tr', table);
    const selected = signal(null);
    const anchor = signal(null);
    let opener;
    const name = row => one('th span', row).firstChild.textContent;
    const context = row => one('th small', row)?.textContent;
    const identity = row => [name(row), context(row)].filter(Boolean).join(' · ');
    const summary = one('.tc-inspect-item', panel);
    const body = one('.tc-inspect-body', panel);
    const actionsTemplate = one('#tc-inspect-actions', panel).content.firstElementChild;
    const comparison = one('#tc-comparison', panel).content.firstElementChild;
    const [prev,next,pin,close] = all('.tc-inspect-heading button', panel);
    prev.addEventListener('click', () => move(-1));
    next.addEventListener('click', () => move(1));
    pin.addEventListener('click', togglePin);
    pin.hidden = rows.length < 2;
    close.addEventListener('click', clear);

    function clear() {
        const target = opener || selected();
        selected.set(null);
        anchor.set(null);
        opener = null;
        flush();
        target?.focus({preventScroll:true});
    }
    function togglePin() {
        anchor.set(anchor() ? null : selected());
    }
    function move(step, from=selected()) {
        const row = rows[rows.indexOf(from) + step];
        if (!row) return;
        if (document.activeElement === from) row.focus({preventScroll:true});
        inspect(row);
    }
    function compare(row, pinned) {
        const table = document.importNode(comparison, true);
        const caption = table.caption;
        caption.textContent = 'Pinned · ' + identity(pinned);
        const values = table.tBodies[0];
        let rates = false;
        for (const cell of all('td[data-field]', row)) {
            const base = pinned.cells[cell.cellIndex];
            const a = cell.textContent.trim(), b = base.textContent.trim();
            if (!a && !b) continue; // Sparklines link to the detailed item history.
            const delta = cell.classList.contains('tc-text') ? '' : difference(a, b);
            rates ||= delta.endsWith(' pp');
            const line = values.insertRow();
            const title = el('th', cell.dataset.column);
            title.scope = 'row';
            const gil = cell.classList.contains('tc-gil') ? 'tc-gil' : '';
            line.append(title, el('td', b, base.classList.contains('tc-gil') ? 'tc-gil' : ''),
                el('td', a, gil), el('td', delta || '—', delta ? gil : 'tc-dim'));
        }
        if (values.rows.length) {
            body.append(table);
            if (rates) body.append(el('small', 'Changes in rates are in percentage points (pp).'));
        } else {
            body.append(caption.textContent, el('p','Choose a numeric column to compare values.'));
        }
    }
    function inspect(row) {
        const trigger = one('.tc-inspect-open', row);
        opener = document.activeElement === trigger ? trigger : null;
        selected.set(row);
    }
    // One selection for the whole snapshot. A pin or row change never
    // re-reads prices or inserts a second set of bindings into every cell.
    effect(() => {
        const row = selected();
        const old = one('tr.tc-selected', table);
        if (old) {
            old.classList.remove('tc-selected');
            old.removeAttribute('aria-current');
            one('.tc-inspect-open', old).setAttribute('aria-expanded', 'false');
        }
        panel.hidden = !row;
        if (!row) return;
        one('.tc-inspect-open', row).setAttribute('aria-expanded', 'true');
        row.classList.add('tc-selected');
        row.setAttribute('aria-current','true');
        prev.setAttribute('aria-disabled', String(row === rows[0]));
        next.setAttribute('aria-disabled', String(row === rows.at(-1)));
        const action = one('td:last-child a', row);
        const title = el('strong', name(row));
        if (context(row)) title.append(el('small', context(row)));
        summary.replaceChildren(one('th img', row).cloneNode(), title, link(action.href,action.textContent));
    }, lifetime);
    effect(() => {
        const pinned = anchor();
        one('tr.tc-pinned',table)?.classList.remove('tc-pinned');
        pinned?.classList.add('tc-pinned');
        pin.textContent = pinned ? 'Unpin' : 'Pin';
        pin.title = pinned ? 'Unpin ' + name(pinned) : 'Pin to compare results';
        pin.setAttribute('aria-label', pin.title);
        pin.setAttribute('aria-pressed', String(Boolean(pinned)));
    }, lifetime);
    effect(() => {
        const row = selected();
        if (!row) return;
        const pinned = anchor();
        body.replaceChildren();
        if (pinned === row) body.append(el('strong','Pinned · Select another result to compare.'));
        else if (pinned) compare(row, pinned);
        body.append(el('p', row.dataset.note));
        body.scrollTop = 0;
        // Keep the selected row above the inspector on small screens. Avoid
        // scrolling sideways or moving a row that is already in view.
        const bounds = row.getBoundingClientRect();
        const bottom = panel.getBoundingClientRect().top - 8;
        if (bounds.top < 8 || bounds.bottom > bottom) {
            row.style.scrollMarginBottom = Math.max(0, innerHeight - bottom) + 'px';
            row.scrollIntoView({block:bounds.height > bottom ? 'start' : 'center', inline:'nearest'});
            row.style.removeProperty('scroll-margin-bottom');
        }
    }, lifetime);
    panel.addEventListener('keydown', e => { if (e.key === 'Escape') clear(); });
    rows.forEach(row => {
        // The row shortcut alone is undiscoverable, especially on a phone.
        // Preserve the direct market / planner link and its script-free fallback.
        const action = one('td:last-child a', row);
        const actions = document.importNode(actionsTemplate, true);
        // On a narrow card keep the action verb next to the inspector.
        // The link's full name stays available to assistive technology.
        const [verb, ...detail] = action.textContent.split(' ');
        action.replaceChildren(verb, el('span', ' ' + detail.join(' ')));
        const trigger = one('button', actions);
        trigger.setAttribute('aria-label', 'Inspect ' + identity(row));
        trigger.addEventListener('click', e => {
            if (selected() === row) { clear(); return; }
            inspect(row);
            if (!e.detail) {
                flush();
                (pin.hidden ? body : pin).focus({preventScroll:true});
            }
        });
        trigger.addEventListener('keydown', e => { if (e.key === 'Escape') clear(); });
        action.replaceWith(actions);
        actions.append(action);
        row.tabIndex = 0;
        row.setAttribute('aria-controls', panel.id);
        row.setAttribute('aria-keyshortcuts', 'Enter ArrowUp ArrowDown Escape P');
        row.setAttribute('aria-description', 'Enter for details, P to pin, up or down to move, Escape to close.');
        row.addEventListener('click', e => { if (!e.target.closest('a,button')) inspect(row); });
        row.addEventListener('keydown', e => {
            if (e.target !== row || e.shiftKey || e.altKey || e.ctrlKey || e.metaKey) return;
            if (e.key === 'Escape') { clear(); return; }
            if (!['Enter',' ','ArrowUp','ArrowDown','p','P'].includes(e.key)) return;
            e.preventDefault();
            if (e.key.startsWith('Arrow')) move(e.key === 'ArrowUp' ? -1 : 1, row);
            else {
                inspect(row);
                if (!e.repeat && e.key.toLowerCase() === 'p' && !pin.hidden) togglePin();
            }
        });
    });
    // Opening a search destination should not fight Back's scroll restore,
    // a fragment in a shared link, or someone already using the form.
    const match = one('#tc-search-match')?.closest('tr');
    if (match && !location.hash && !window.scrollY && document.activeElement === document.body &&
        performance.getEntriesByType('navigation')[0]?.type === 'navigate') {
        match.scrollIntoView({block:'center', inline:'nearest', behavior:'instant'});
    }
}
