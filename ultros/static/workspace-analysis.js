// The downloaded file is exactly the visible page, including the inspector
// notes. This keeps the export consistent with the snapshot a player saw.
const i18n = () => globalThis.__ultrosI18n;
const loc = () => i18n()?.locale?.() || (typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en';
const t = (key, fallback, vars) => i18n()?.t ? i18n().t(key, vars, fallback) : fallback;
const bcp = () => i18n()?.bcp47?.() || (loc() === 'cn' ? 'zh-Hans' : loc() === 'tc' ? 'zh-Hant' : loc());
const fmtNum = (n, opts) => i18n()?.fmtNum ? i18n().fmtNum(n, opts) : new Intl.NumberFormat(bcp(), opts).format(n);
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
    return csv(records);
}
const csv = records => records.map(row => row.map(csvCell).join(',')).join('\r\n') + '\r\n';

function exportButton({one, el, lifetime, source}) {
    const table = one('#tc-trades');
    const results = one('#tc-results');
    const button = el('button','Export page','tc-view-button tc-export');
    button.type = 'button';
    const detail = el('small');
    // A board exports what its filters leave, not the few rows on screen.
    source.onchange = () => {
        const count = source.size(), whole = Boolean(source.records), shown = fmtNum(count);
        button.firstChild.data = whole ? 'Export view' : 'Export page';
        button.title = 'Download the ' + shown + (whole ? ' rows in this view as CSV' : ' rows on this page as CSV');
        button.setAttribute('aria-label', (whole ? 'Export view as CSV, ' : 'Export page as CSV, ') + shown + ' rows');
        detail.textContent = shown + (count === 1 ? ' row' : ' rows') + ' as shown';
    };
    source.onchange();
    button.addEventListener('click',()=>{
        const file = new Blob(['\uFEFF', source.records ? csv([
            ['Item', 'Context', ...[...table.tHead.rows[0].cells].slice(1,-1).map(c=>c.textContent), 'Details', 'Market URL'],
            ...source.records()
        ]) : pageCsv(table)], {type:'text/csv;charset=utf-8'});
        const a = document.createElement('a');
        const number = Number(results.dataset.page) || 1;
        a.download = results.dataset.tool + (source.records ? '-view' : '-page-' + number) + '.csv';
        a.href = URL.createObjectURL(file);
        a.click();
        setTimeout(()=>URL.revokeObjectURL(a.href),30000);
    }, {signal:lifetime});
    const all = one('.tc-export-all', results);
    if (!all) return;
    // Keep a direct CSV link when scripts are disabled. Once both exports
    // are available, put them together and explain which snapshot they use.
    const menu = el('details', '', 'tc-dock tc-csv');
    const toggle = el('summary', 'Export');
    const options = el('div', '', 'tc-dock-body');
    button.append(detail);
    all.append(el('small', 'Refresh every match'));
    all.replaceWith(menu);
    options.append(button, all);
    menu.append(toggle, options);
    options.addEventListener('click', () => { menu.open = false; toggle.focus(); }, {signal:lifetime});
    menu.addEventListener('keydown', e => {
        if (e.key === 'Escape') { menu.open = false; toggle.focus(); }
    }, {signal:lifetime});
    document.addEventListener('click', closeExports, {signal:lifetime});
}

// Compare the displayed snapshot, including its rounding. Missing prices,
// timestamps, durations and other text still appear but get no invented delta.
const signedOpts = {signDisplay:'exceptZero', maximumFractionDigits:6};
export function difference(selected, pinned) {
    const numeric = /^[+-]?\d+(?:\.\d{1,6})?%?$/;
    const a = csvCell(selected);
    const b = csvCell(pinned);
    if (!numeric.test(a) || !numeric.test(b) || a.endsWith('%') !== b.endsWith('%')) return '';
    const delta = parseFloat(a) - parseFloat(b);
    return fmtNum(delta, signedOpts).replace('-', '−') + (a.endsWith('%') ? ' pp' : '');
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
    // Read server defaults from DOM default* properties without cloning 150+ world options.
    const defaultSnapshot = source => {
        const params = new URLSearchParams();
        for (const field of source.elements) {
            if (field.disabled || !field.name) continue;
            const tag = field.tagName;
            if (tag === 'SELECT') {
                if (field.multiple) {
                    for (const opt of field.options) {
                        if (!opt.disabled && opt.defaultSelected) params.append(field.name, opt.value);
                    }
                } else {
                    const chosen = Array.from(field.options).find(o => o.defaultSelected)
                        || Array.from(field.options).find(o => !o.disabled);
                    if (chosen) params.append(field.name, chosen.value);
                }
            } else if (tag === 'INPUT') {
                const type = field.type;
                if (type === 'checkbox' || type === 'radio') {
                    if (field.defaultChecked) params.append(field.name, field.value || 'on');
                } else if (!['submit','button','reset','image','file'].includes(type)) {
                    params.append(field.name, field.defaultValue);
                }
            } else if (tag === 'TEXTAREA') {
                params.append(field.name, field.defaultValue);
            }
        }
        return params.toString();
    };
    let applied = defaultSnapshot(form);
    const dirty = signal(snapshot(form) !== applied);
    const refresh = () => dirty.set(snapshot(form) !== applied);
    effect(() => { note.hidden = !dirty(); }, lifetime);
    const [apply, undo] = note.querySelectorAll('button');
    apply.addEventListener('click', () => form.requestSubmit(), {signal:lifetime});
    undo.addEventListener('click', () => {
        form.reset();
        refresh();
        const toggle = one('summary', fold);
        (toggle.getClientRects().length ? toggle : one('button[type=submit]', form)).focus();
    }, {signal:lifetime});
    form.addEventListener('input', refresh, {signal:lifetime});
    form.addEventListener('change', refresh, {signal:lifetime});
    // Sorting or narrowing the table moves the applied view, not a draft.
    document.addEventListener('ultros:view', () => { applied = defaultSnapshot(form); refresh(); }, {signal:lifetime});
}

export function inspector(helpers, runtime) {
    const {one, all, el, attach} = helpers;
    const {signal, effect, flush} = runtime;
    watchFilters(helpers, runtime);
    const panel = one('#tc-inspect');
    const lifetime = attach(panel)?.signal;
    if (!lifetime) return;
    const table = one('#tc-trades');
    const rows = all('tbody tr', table);
    // The rows to step through and export. The board takes this over once it
    // holds the whole ranking and only keeps the visible part in the page.
    const source = {
        size:() => rows.length,
        near:(row, step) => rows[rows.indexOf(row) + step],
        reveal:() => {},
        prepare,
        adopt(board) { Object.assign(source, board); source.changed(); },
        changed() {
            source.onchange?.();
            pin.hidden = source.size() < 2 && !anchor();
            steps();
        },
    };
    exportButton({one, el, lifetime, source});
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
    const [prev,next,pin,add,close] = all('.tc-inspect-heading button', panel);
    prev.addEventListener('click', () => move(-1), {signal:lifetime});
    next.addEventListener('click', () => move(1), {signal:lifetime});
    pin.addEventListener('click', togglePin, {signal:lifetime});
    pin.hidden = rows.length < 2;
    const pinLabel = pin.textContent;
    // Phone rows leave their own button out to stay short.
    add.addEventListener('click', () => one('.tc-list-pick', selected())?.click(), {signal:lifetime});
    close.addEventListener('click', clear, {signal:lifetime});

    let marked, pinnedRow;
    function steps() {
        const row = selected();
        prev.setAttribute('aria-disabled', String(!row || !source.near(row, -1)));
        next.setAttribute('aria-disabled', String(!row || !source.near(row, 1)));
    }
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
        const row = from && source.near(from, step);
        if (!row) return;
        source.reveal(row);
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
            const tone = delta.startsWith('+') ? ' tc-gain' : delta.startsWith('−') ? ' tc-loss' : '';
            const deltaClass = delta ? (gil + tone).trim() : 'tc-dim';
            line.append(title, el('td', b, base.classList.contains('tc-gil') ? 'tc-gil' : ''),
                el('td', a, gil), el('td', delta || '—', deltaClass));
        }
        if (values.rows.length) {
            body.append(table);
            if (rates) body.append(el('small', 'Changes in rates are in percentage points (pp).'));
        } else {
            body.append(caption.textContent, el('p','Choose a numeric column to compare values.'));
        }
    }
    function figures(row) {
        const list = el('dl', '', 'tc-inspect-figures');
        for (const cell of all('td[data-field]', row)) {
            const group = el('div'), value = el('dd', '', cell.className);
            value.append(...[...cell.childNodes].map(node => node.cloneNode(true)));
            group.append(el('dt', cell.dataset.column), value);
            list.append(group);
        }
        return list;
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
        // A board can scroll the last selection out of the document.
        const old = marked;
        marked = row;
        if (old && old !== row) {
            old.classList.remove('tc-selected');
            old.removeAttribute('aria-current');
            one('.tc-inspect-open', old).setAttribute('aria-expanded', 'false');
        }
        panel.hidden = !row;
        if (!row) return;
        one('.tc-inspect-open', row).setAttribute('aria-expanded', 'true');
        row.classList.add('tc-selected');
        row.setAttribute('aria-current','true');
        steps();
        const action = one('td:last-child a', row);
        const title = el('strong', name(row));
        if (context(row)) title.append(el('small', context(row)));
        summary.replaceChildren(one('th img', row).cloneNode(), title, action.cloneNode(true));
    }, lifetime);
    effect(() => {
        const pinned = anchor();
        pinnedRow?.classList.remove('tc-pinned');
        pinnedRow = pinned;
        pinned?.classList.add('tc-pinned');
        pin.textContent = pinned ? t('unpin', 'Unpin') : pinLabel;
        pin.title = pinned ? t('unpin', 'Unpin') + ' ' + name(pinned) : loc() === 'en' ? 'Pin to compare results' : pinLabel;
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
        // Wide tables already show these in the row itself.
        else body.append(figures(row));
        body.append(el('p', row.dataset.note));
        body.scrollTop = 0;
        source.reveal(row);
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
    panel.addEventListener('keydown', e => { if (e.key === 'Escape') clear(); }, {signal:lifetime});
    const tbody = table.tBodies[0];
    function prepare(row) {
        // Reuse SSR-rendered inspector controls when present (zero layout shift),
        // falling back to cloning the template for dynamic or legacy rows.
        let trigger = one('.tc-inspect-open', row);
        if (trigger) {
            trigger.hidden = false;
            trigger.setAttribute('aria-label', 'Inspect ' + identity(row));
        } else {
            const action = one('td:last-child a', row);
            const actions = document.importNode(actionsTemplate, true);
            const [verb, ...detail] = action.textContent.split(' ');
            action.replaceChildren(verb, el('span', ' ' + detail.join(' ')));
            trigger = one('button', actions);
            trigger.setAttribute('aria-label', 'Inspect ' + identity(row));
            action.replaceWith(actions);
            actions.append(action);
        }
        row.tabIndex = 0;
        row.setAttribute('aria-controls', panel.id);
        row.setAttribute('aria-keyshortcuts', 'Enter ArrowUp ArrowDown Escape P');
        row.setAttribute('aria-description', 'Enter for details, P to pin, up or down to move, Escape to close.');
    }
    rows.forEach(prepare);
    tbody.addEventListener('click', e => {
        const row = e.target.closest('tr');
        if (!row || row.parentElement !== tbody) return;
        const trigger = e.target.closest('.tc-inspect-open');
        if (trigger) {
            if (selected() === row) { clear(); return; }
            inspect(row);
            if (!e.detail) {
                flush();
                (pin.hidden ? body : pin).focus({preventScroll:true});
            }
            return;
        }
        if (!e.target.closest('a,button')) inspect(row);
    }, {signal:lifetime});
    tbody.addEventListener('keydown', e => {
        const trigger = e.target.closest('.tc-inspect-open');
        if (trigger && e.key === 'Escape') { clear(); return; }
        const row = e.target.closest('tr');
        if (!row || e.target !== row || e.shiftKey || e.altKey || e.ctrlKey || e.metaKey) return;
        if (e.key === 'Escape') { clear(); return; }
        if (!['Enter',' ','ArrowUp','ArrowDown','p','P'].includes(e.key)) return;
        e.preventDefault();
        if (e.key.startsWith('Arrow')) move(e.key === 'ArrowUp' ? -1 : 1, row);
        else {
            inspect(row);
            if (!e.repeat && e.key.toLowerCase() === 'p' && !pin.hidden) togglePin();
        }
    }, {signal:lifetime});
    // Opening a search destination should not fight Back's scroll restore,
    // a fragment in a shared link, or someone already using the form.
    const match = one('#tc-search-match')?.closest('tr');
    if (match && !location.hash && !window.scrollY && document.activeElement === document.body &&
        performance.getEntriesByType('navigation')[0]?.type === 'navigate') {
        match.scrollIntoView({block:'center', inline:'nearest', behavior:'instant'});
    }
    return {source, lifetime};
}
