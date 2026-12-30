// The whole ranking, held in the page. The server prices and ranks a view
// once and sends it as columns; sorting, narrowing and scrolling then happen
// here, on every match, without another request. The first page of rows is
// server markup and keeps working when none of this runs.

const i18n = () => globalThis.__ultrosI18n;
const loc = () => i18n()?.locale?.() || (typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en';
const bcp = () => i18n()?.bcp47?.() || (loc() === 'cn' ? 'zh-Hans' : loc() === 'tc' ? 'zh-Hant' : loc());
const fmtNum = (n, opts) => i18n()?.fmtNum ? i18n().fmtNum(n, opts) : new Intl.NumberFormat(bcp(), opts).format(n);
const t = (key, fallback, vars) => i18n()?.t ? i18n().t(key, vars, fallback) : fallback;
const group = new Intl.NumberFormat('en-US');
const fixed = (n, digits) => (Object.is(n, -0) ? '-' : '') + n.toFixed(digits);
const SPANS = [['d', 86400], ['h', 3600], ['m', 60], ['s', 1]];
// Mirrors `Format` in topcoat/analysis/board.rs, which only sends a number
// after checking that this text is what the server would have printed.
export const FORMATS = {
    whole: n => n < 0 ? '−' + group.format(-n) : group.format(n),
    pct: n => n + '%',
    pct1: n => fixed(n, 1) + '%',
    change: n => (n < 0 || Object.is(n, -0) ? '' : '+') + fixed(n, 1) + '%',
    dec1: n => fixed(n, 1),
    dec2: n => fixed(n, 2),
    time: n => {
        const parts = [];
        for (const [suffix, size] of SPANS) if (n >= size) { parts.push(Math.floor(n / size) + suffix); n %= size; }
        return parts.join(' ') || '0m';
    },
};
/** No duration up to `n` seconds prints wider than this. */
const longest = n => {
    const lead = SPANS.findIndex(([, size]) => n >= size);
    return [FORMATS.time(n).split(' ')[0], ...['23h', '59m', '59s'].slice(lead < 0 ? 3 : lead)].join(' ');
};

const at = (coded, row) => coded.d[coded.i ? coded.i[row] : 0];

export function cell(col, row) {
    if (col.text) return at(col.text, row);
    const n = col.n[row];
    return n === null ? '—' : FORMATS[col.format](n);
}

// What people type in a spreadsheet filter: 5k, >1.2m, <2d, 10k-50k, =3.
// A plain amount is the limit that improves this column: at most for a cost,
// at least for a profit. Bounds include the amount itself, as on the server.
const NUMBER = '[+−-]?(?:\\d[\\d,]*(?:\\.\\d+)?|\\.\\d+)\\s*[a-z%]*';
const SPAN = new RegExp('^(' + NUMBER + ')\\s*(?:\\.\\.+|…|–|-|to)\\s*(' + NUMBER + ')$', 'i');
const LIMIT = new RegExp('^(<=?|>=?|≤|≥|=)?\\s*(' + NUMBER + ')(\\+)?$', 'i');
const SCALE = {number:{'':1, '%':1, k:1e3, m:1e6, b:1e9}, time:{'':3600, s:1, m:60, h:3600, d:86400, w:604800}};
function amount(text, unit) {
    const [, digits, suffix] = /^(.*?)\s*([a-z%]*)$/i.exec(text.trim());
    const scale = SCALE[unit][suffix.toLowerCase()];
    const n = parseFloat(digits.replaceAll(',', '').replace('−', '-')) * scale;
    return Number.isFinite(n) ? Number(n.toPrecision(12)) : NaN;
}
/** @returns {null|undefined|object} null for no filter, undefined when unreadable. */
export function parse(raw, col) {
    const text = raw.trim();
    if (!text) return null;
    if (col.unit === 'text') {
        if (text.startsWith('=')) {
            const value = text.slice(1).trim();
            return value ? {eq:value, raw:'=' + value} : undefined;
        }
        const exact = col.exact?.get(text.toLowerCase());
        if (exact !== undefined) return {eq:exact, raw:exact};
        return {has:text.toLowerCase(), raw:text};
    }
    const span = SPAN.exec(text);
    if (span) {
        // "10-50k" reads as ten to fifty thousand, "500-20k" as written.
        const suffix = /[a-z]+$/i.exec(span[2])?.[0] || '';
        const high = amount(span[2], col.unit), shared = amount(span[1] + suffix, col.unit);
        const ends = [!/[a-z%]$/i.test(span[1]) && shared <= high ? shared : amount(span[1], col.unit), high];
        if (ends.some(Number.isNaN)) return;
        return {lo:Math.min(...ends), hi:Math.max(...ends), raw:text};
    }
    const limit = LIMIT.exec(text);
    if (!limit) return;
    const n = amount(limit[2], col.unit);
    if (Number.isNaN(n)) return;
    const op = limit[1]?.[0] || (limit[3] ? '>' : col.asc ? '<' : '>');
    if (op === '=') return {lo:n, hi:n, raw:text};
    return op === '<' || op === '≤' ? {hi:n, raw:text} : {lo:n, raw:text};
}
export function wire(rule) {
    if (rule.eq !== undefined) return {op:'eq', value:rule.eq};
    return rule.has !== undefined ? {op:'contains', value:rule.has} :
        {op:'range', value:(rule.lo ?? '') + ',' + (rule.hi ?? '')};
}
function short(n, unit) {
    const units = unit === 'time' ? [['w',604800],['d',86400],['h',3600],['m',60],['s',1]] : [['b',1e9],['m',1e6],['k',1e3]];
    for (const [suffix, size] of units) if (n && n % size === 0) return n / size + suffix;
    return unit === 'time' ? n + 's' : String(n);
}
// A rule from the address belongs in its column's box when the box can say
// the same thing. Everything else stays with the server.
export function adopt(filter, col) {
    if (!filter || !col || col.unit === 'none') return;
    if (col.unit === 'text') {
        const text = String(filter.value ?? '').trim();
        if (!text) return;
        if (filter.op === 'contains') return {has:text.toLowerCase(), raw:text};
        if (filter.op === 'eq') {
            const exact = col.exact?.get(text.toLowerCase());
            return exact !== undefined ? {eq:exact, raw:exact} : {eq:text, raw:'=' + text};
        }
        return;
    }
    const value = String(filter.value ?? '');
    const sides = {range:value.split(','), between:value.split(','), gte:[value,''], lte:['',value]}[filter.op];
    if (sides?.length !== 2) return;
    const [lo, hi] = sides.map(s => s.trim() === '' ? undefined : Number(s));
    if (Number.isNaN(lo) || Number.isNaN(hi) || lo === undefined && hi === undefined) return;
    const text = lo === undefined ? '<' + short(hi, col.unit) : hi === undefined ? '>' + short(lo, col.unit)
        : lo === hi ? '=' + short(lo, col.unit) : short(lo, col.unit) + ' to ' + short(hi, col.unit);
    return {...(lo !== undefined && {lo}), ...(hi !== undefined && {hi}), raw:text};
}

// Positions of texts in alphabetical order. Rank each distinct text once.
function ranks(coded, count) {
    const lower = coded.d.map(t => t.toLowerCase());
    const sorted = [...new Set(lower)].sort((a, b) => a < b ? -1 : a > b ? 1 : 0);
    const place = new Map(sorted.map((t, i) => [t, i]));
    const by = lower.map(t => t === '—' || t === '' ? NaN : place.get(t));
    return Float64Array.from({length:count}, (_, i) => by[coded.i ? coded.i[i] : 0]);
}
function keys(pack, id) {
    pack.keys ??= new Map();
    let values = pack.keys.get(id);
    if (!values) {
        const col = pack.byKey.get(id);
        values = !col ? undefined : col.n ? Float64Array.from(col.n, n => n ?? NaN) : ranks(col.text, pack.item.length);
        pack.keys.set(id, values);
    }
    return values;
}
export function prepare(pack) {
    const item = {key:'item', label:t('item', 'Item'), unit:'text', asc:true, text:pack.name};
    for (const col of pack.cols) {
        if (col.pair && col.text) {
            const exact = new Map();
            for (const text of col.text.d) {
                if (text && text !== '—') exact.set(text.toLowerCase(), text);
            }
            col.exact = exact;
        }
    }
    pack.byKey = new Map([item, ...pack.cols].map(col => [col.key, col]));
    return pack;
}
/** Adopt Flip Finder's `?source=` param when it names a world or DC present in `pack`. */
export function adoptSource(pack, value) {
    const wanted = (value || '').trim().toLowerCase();
    if (!wanted) return null;
    for (const key of ['source', 'dc']) {
        const col = pack.byKey.get(key);
        const matched = col?.exact?.get(wanted);
        if (matched !== undefined) return {col:key, rule:{eq:matched, raw:matched}};
    }
    return null;
}
/** Toggle an exact world/DC filter on a place column, clearing its paired DC/world column. */
export function toggleRule(pack, rules, id, value) {
    const col = pack.byKey.get(id);
    if (!col?.pair || !value || value === '—') return false;
    const current = rules.get(id);
    if (current?.eq !== undefined && current.eq.toLowerCase() === value.toLowerCase()) {
        rules.delete(id);
        return false;
    }
    rules.delete(col.pair);
    const exact = col.exact?.get(value.toLowerCase()) ?? value;
    rules.set(id, {eq:exact, raw:exact});
    return true;
}
/** Row numbers that pass every rule, in order. Missing values go last both ways. */
export function arrange(pack, {rank, asc, rules, find = ''}) {
    const tests = [];
    const words = find.toLowerCase().split(/\s+/).filter(Boolean);
    if (words.length) {
        // Every word, in the name on screen or the English one, as on the server.
        const found = names => {
            const pass = names.d.map(name => { const text = name.toLowerCase(); return words.every(word => text.includes(word)); });
            return row => pass[names.i ? names.i[row] : 0];
        };
        const shown = found(pack.name), english = pack.alt && found(pack.alt);
        tests.push(row => shown(row) || english?.(row));
    }
    for (const [id, rule] of rules) {
        const col = pack.byKey.get(id);
        if (!col) continue;
        if (rule.eq !== undefined) {
            const wanted = rule.eq.toLowerCase();
            const pass = col.text.d.map(t => t !== '—' && t.toLowerCase() === wanted);
            tests.push(row => pass[col.text.i ? col.text.i[row] : 0]);
        } else if (rule.has !== undefined) {
            const pass = col.text.d.map(t => t !== '—' && t.toLowerCase().includes(rule.has));
            tests.push(row => pass[col.text.i ? col.text.i[row] : 0]);
        } else {
            const values = col.n || [], {lo = -Infinity, hi = Infinity} = rule;
            tests.push(row => values[row] != null && values[row] >= lo && values[row] <= hi);
        }
    }
    const order = [];
    for (let row = 0; row < pack.item.length; row++) if (tests.every(test => test(row))) order.push(row);
    // The server already ranked this one, with its own tie-breaks.
    if (rank === pack.rank && asc === pack.asc) return order;
    const values = keys(pack, rank);
    if (!values) return order;
    const sign = asc ? 1 : -1;
    return order.sort((a, b) => {
        const x = values[a], y = values[b];
        if (x !== x || y !== y) return (x !== x) - (y !== y) || a - b;
        return sign * (x - y) || a - b;
    });
}

// Back and forward, or a second look at a view, should not download it again.
const packs = new Map();
function load(url) {
    const kept = packs.get(url);
    if (kept && performance.now() - kept.at < 60_000) return kept.pack;
    const pack = fetch(url, {headers:{accept:'application/json'}, signal:AbortSignal.timeout(25_000)})
        .then(r => r.ok ? r.json() : Promise.reject(new Error('board ' + r.status)))
        .then(prepare);
    packs.delete(url);
    packs.set(url, {at:performance.now(), pack});
    if (packs.size > 6) packs.delete(packs.keys().next().value);
    pack.catch(() => packs.delete(url));
    return pack;
}
// Where a reader was in each history entry, including rows far from the top.
const places = new Map();
const entry = () => window.navigation?.currentEntry?.key;

const PAGE = 40, OVERSCAN = 8, STATE = ['q', 'gf', 'rank', 'dir', 'metrics', 'col-widths'];
const revision = new URL(import.meta.url).search;
const LAYOUT = STATE.slice(4);
const phone = matchMedia('(max-width: 720px)');

/** `source` is the inspector's view of the rows. See workspace-analysis.js. */
export async function openBoard({one, all, el}, source, lifetime) {
    const results = one('#tc-results');
    const url = results?.dataset.board && new URL(results.dataset.board, location.href);
    if (!url) return;
    const giveUp = () => { if (!lifetime.aborted) delete results.dataset.board; };
    if (navigator.connection?.saveData) { giveUp(); return; }
    // Rules the filter boxes can hold are applied here, so widening one again
    // needs no request either. The rest narrow the ranking on the server.
    const query = new URLSearchParams(url.search);
    let filters = {};
    try { filters = JSON.parse(query.get('gf') || '{}'); } catch { /* The server rejected it too. */ }
    const heads = new Map(all('#tc-trades thead th[data-width-key]').map(th => [th.dataset.widthKey, th]));
    const kept = {};
    for (const [id, filter] of Object.entries(filters)) {
        const simple = id !== 'item' && heads.has(id) && ['contains','eq','range','between','gte','lte'].includes(filter.op);
        if (!simple) kept[id] = filter;
    }
    url.searchParams.delete('q');
    url.searchParams.delete('gf');
    if (Object.keys(kept).length) url.searchParams.set('gf', JSON.stringify(kept));
    const initialSource = query.get('source') || '';
    const stripSource = Boolean(
        initialSource && results.dataset.tool === 'flip-finder' && query.get('scan') === 'all' &&
        (heads.has('source') || heads.has('dc'))
    );
    if (stripSource) url.searchParams.delete('source');
    let pack, loaded = url, keptSource = stripSource ? '' : initialSource, adoptedSource = null;
    try {
        pack = await load(url.href);
        adoptedSource = stripSource ? adoptSource(pack, initialSource) : null;
        // A column can turn out not to be a plain amount, or `?source=` can name
        // a whole region. Ask for the server-narrowed view rather than dropping it.
        const badGf = Object.entries(filters).some(([id, f]) => !(id in kept) && !adopt(f, pack.byKey.get(id)));
        const badSource = stripSource && (!adoptedSource || adoptedSource.col in filters);
        if (badGf || badSource) {
            if (badGf) Object.assign(kept, filters);
            if (badSource) { keptSource = initialSource; adoptedSource = null; }
            const retry = new URL(results.dataset.board, location.href);
            retry.searchParams.delete('q');
            retry.searchParams.delete('gf');
            if (Object.keys(kept).length) retry.searchParams.set('gf', JSON.stringify(kept));
            if (!keptSource) retry.searchParams.delete('source');
            loaded = retry;
            pack = await load(retry.href);
        }
    } catch { giveUp(); return; }
    if (lifetime.aborted || !pack.item.length) return;

    const table = one('#tc-trades'), scroller = one('#tc-table-page'), body = table.tBodies[0];
    // The results stream in beside the filter form, not inside it.
    const root = one('#tc-page');
    const dense = one('#tc-dense');
    const heading = one('.tc-title h2', results);
    const first = (Number(results.dataset.page) || 1) - 1;
    // What the pack holds, and which of it is on screen in what order. Only
    // workspace-board-columns.js changes the second, after a reader asks.
    let count = pack.item.length, cols = pack.cols;
    const rules = new Map();
    for (const [id, filter] of Object.entries(filters)) {
        if (!(id in kept)) rules.set(id, adopt(filter, pack.byKey.get(id)));
    }
    if (!keptSource && adoptedSource) rules.set(adoptedSource.col, adoptedSource.rule);
    // The search box in the bar above. Text typed while this loaded counts.
    const search = one('form.tc-bar input[name=q]');
    const view = {rank:pack.rank, asc:pack.asc, rules, find:(search ? search.value : query.get('q') || '').trim()};
    const sourceParam = !keptSource && pack.source_param ? pack.source_param : '';
    const stateKeys = sourceParam ? [...STATE, sourceParam] : STATE;
    // The ranking's own address leaves widths out. They do not change it.
    const full = one('.tc-export-all', results);
    let widths = full && new URL(full.href).searchParams.get('col-widths') || '';
    const applied = {...Object.fromEntries(stateKeys.map(k => [k, query.get(k) || ''])), 'col-widths':widths};
    const layoutOf = () => cols.map(col => col.key).join(','), opened = layoutOf();

    // --- Rows. Clone the server's own row so both look and behave alike.
    const pattern = body.rows[0].cloneNode(true);
    one('.tc-live-quote', pattern)?.remove();
    one('#tc-search-match', pattern)?.remove();
    pattern.classList.remove('tc-selected', 'tc-pinned');
    pattern.removeAttribute('aria-current');
    const rows = new Map(), numbers = new WeakMap();
    let order = [], positions = new Int32Array(count).fill(-1);
    const name = row => at(pack.name, row);
    function build(row, tr = pattern.cloneNode(true)) {
        const id = pack.item[row], label = name(row), link = one('th a', tr), text = one('span', link);
        tr.dataset.note = pack.note[row];
        tr.cells[0].dataset.listItem = id;
        tr.cells[0].dataset.listQuality = at(pack.quality, row);
        link.setAttribute('href', at(pack.href, row).replace('{}', id));
        one('img', link).src = '/static/itemicon/' + id + '?size=Small';
        const meta = at(pack.meta, row), cut = meta.lastIndexOf(' · ');
        const small = el('small', cut < 0 ? meta : meta.slice(0, cut));
        if (cut >= 0) small.append(el('span', meta.slice(cut), 'tc-meta-place'));
        const warning = at(pack.warning, row);
        if (warning) {
            const strong = el('strong', warning, 'tc-caution');
            strong.title = pack.note[row];
            small.append(strong);
        }
        text.replaceChildren(label, small);
        text.title = label;
        const copy = one('.tc-copy-row', tr), add = one('.tc-list-pick', tr);
        if (copy) { copy.dataset.copy = label; copy.title = t('copy', 'Copy') + ' ' + label; copy.setAttribute('aria-label', copy.title); }
        if (add) { add.title = loc() === 'en' ? 'Add ' + label + ' to a list' : t('add_to_list', 'Add to list') + ' · ' + label; add.setAttribute('aria-label', add.title); }
        cols.forEach((col, i) => write(tr.cells[i + 1], col, row));
        const action = one('td:last-child a', tr), href = at(pack.action, row).replace('{}', id);
        action.setAttribute('href', href);
        if (href.startsWith('/item/')) action.dataset.topcoatLink = 'intent';
        else delete action.dataset.topcoatLink;
        const [verb, ...rest] = (at(pack.verb, row) + ' ↗︎').split(' ');
        action.replaceChildren(verb, el('span', ' ' + rest.join(' ')));
        source.prepare(tr);
        return tr;
    }
    function write(td, col, row) {
        td.className = at(col.class, row);
        const value = cell(col, row);
        if (col.key === 'trend' && pack.trace) td.replaceChildren(trace(row));
        else if (col.pair && value && value !== '—') {
            const toggle = el('a', value, 'tc-filter-toggle');
            toggle.dataset.topcoatLink = 'never';
            toggle.dataset.filterCol = col.key;
            toggle.dataset.filterVal = value;
            td.replaceChildren(toggle);
        } else td.textContent = value;
    }
    let chart = one('.tc-trace', body);
    function trace(row) {
        const path = pack.trace.path[row];
        if (!path || !chart) return el('span', '—', 'tc-dim');
        const svg = chart.cloneNode(true), label = pack.trace.label[row];
        svg.setAttribute('aria-label', label);
        svg.dataset.spark = pack.trace.prices[row];
        one('desc', svg).textContent = label;
        one('path', svg).setAttribute('d', path);
        return svg;
    }
    function row(index) {
        let tr = rows.get(index);
        if (!tr) {
            tr = build(index);
            rows.set(index, tr);
            numbers.set(tr, index);
            if (rows.size > 600) {
                for (const [key, old] of rows) {
                    if (rows.size <= 400) break;
                    // The inspector holds on to its selection and pin.
                    if (!old.isConnected && !old.matches('.tc-selected,.tc-pinned') && key !== index) rows.delete(key);
                }
            }
        }
        return tr;
    }
    // Take over the rows already on screen when they show the same trade at
    // the same price. The market can move between the two requests.
    const charts = new Set(['market-trend-7','market-drift-7','market-floor-30']);
    function claim() {
        [...body.rows].forEach((tr, i) => {
            const index = order[first * PAGE + i];
            if (index === undefined || rows.has(index)) return;
            const [head, ...cells] = tr.cells;
            if (Number(head.dataset.listItem) !== pack.item[index] ||
                head.dataset.listQuality !== at(pack.quality, index) || tr.dataset.note !== pack.note[index] ||
                cols.some((col, c) => col.key !== 'trend' && !charts.has(col.key) && cells[c].textContent.trim() !== cell(col, index).trim())) return;
            rows.set(index, tr);
            numbers.set(tr, index);
        });
    }

    // --- Frame: filter boxes, the space of unrendered rows, fixed widths.
    const narrow = el('tr', '', 'tc-narrow'), sizer = el('tr', '', 'tc-sizer'), above = el('tr', '', 'tc-space');
    const foot = el('tfoot'), below = el('tr', '', 'tc-space');
    for (const [line, tag] of [[above, 'td'], [below, 'td']]) {
        line.append(el(tag));
        line.setAttribute('aria-hidden', 'true');
        line.hidden = true;
    }
    const inputs = new Map();
    const wipe = el('button', t('clear_all', 'Clear'));
    wipe.type = 'button';
    wipe.addEventListener('click', () => { reset(); update(true); });
    function box(id) {
        const box = el('td'), col = pack.byKey.get(id);
        if (id === 'item') box.append(el('span', t('column_filters', 'Column filters')), wipe);
        else if (col && col.unit !== 'none') {
            const input = el('input');
            Object.assign(input, {type:'text', autocomplete:'off', spellcheck:false, value:rules.get(id)?.raw || ''});
            input.enterKeyHint = 'done';
            input.placeholder = col.pair ? 'any' : col.unit === 'text' ? 'contains' : col.asc ? 'max' : 'min';
            input.setAttribute('aria-label', 'Filter ' + col.label);
            input.title = col.pair ? 'Click a cell or type/choose a ' + col.label.toLowerCase()
                : col.unit === 'text' ? 'Show rows containing this text (prefix = for exact)'
                : 'Try ' + (col.unit === 'time' ? '2d, <12h or 1d-7d' : '50k, >1.5m, <200 or 10k-50k');
            if (id in kept) { input.disabled = true; input.placeholder = 'filtered'; }
            input.addEventListener('input', () => narrowBy(id, input.value));
            inputs.set(id, input);
            box.append(input);
            if (col.pair && col.text && !(id in kept)) {
                const list = el('datalist');
                list.id = 'tc-board-list-' + id;
                for (const choice of [...new Set(col.text.d.filter(t => t && t !== '—'))].sort((a, b) => a.localeCompare(b))) {
                    const option = el('option');
                    option.value = choice;
                    list.append(option);
                }
                input.setAttribute('list', list.id);
                box.append(list);
            }
        }
        if (id === 'item') box.className = 'tc-pinned-cell';
        return box;
    }
    narrow.append(...[...heads.keys()].map(box), el('td'));
    // Widths must not follow whichever rows are on screen. One collapsed row
    // carries the widest text of every column.
    const widest = texts => texts.reduce((a, b) => b.length > a.length ? b : a, '');
    sizer.setAttribute('aria-hidden', 'true');
    function size(col) {
        if (col.key === 'trend' && pack.trace) return el('td');
        if (!col.wide) {
            let low = 0, high = 0;
            for (const n of col.text ? [] : col.n) { if (n < low) low = n; if (n > high) high = n; }
            col.wide = widest(col.text?.d || (col.format === 'time' ? [longest(high)] : [low, high].map(FORMATS[col.format])));
        }
        return el('td', col.wide, at(col.class, 0));
    }
    sizer.append(el('td'), ...cols.map(size), el('td'));
    function span() { for (const line of [above, below]) line.firstChild.colSpan = cols.length + 2; }
    span();
    table.tHead.append(narrow, sizer, above);
    foot.append(below);
    table.append(foot);
    const empty = el('p', t('no_matches', 'No items match.') + ' ', 'tc-note tc-board-empty');
    const clear = el('button', loc() === 'en' ? 'Clear search and column filters' : t('clear_filter', 'Clear filter'), 'tc-view-button');
    clear.type = 'button';
    clear.addEventListener('click', () => {
        reset();
        view.find = '';
        if (search) search.value = '';
        update(true);
        search?.focus({preventScroll:true});
    });
    empty.append(clear);
    empty.hidden = true;
    scroller.append(empty);

    // Cards have no header row to click or type into.
    const bar = el('div', '', 'tc-board-bar'), sort = el('select'), flip = el('button', '', 'tc-view-button');
    sort.setAttribute('aria-label', 'Sort by');
    function choices() {
        sort.replaceChildren(...[...heads].filter(([, th]) => one('a', th)).map(([id, th]) => new Option(th.dataset.rankLabel, id)));
        if (!heads.has(view.rank)) sort.prepend(new Option('Current ranking', view.rank));
    }
    choices();
    flip.type = 'button';
    bar.append(sort, flip);
    // On a phone it shares one line with the count and the table button.
    (one(':scope > .tc-title', results) || results).append(bar);
    const more = el('button', '', 'tc-view-button tc-board-more'), earlier = el('button', 'Show from the top', 'tc-view-button tc-board-more');
    more.type = earlier.type = 'button';
    scroller.after(more);
    scroller.before(earlier);
    sort.addEventListener('change', () => rankBy(sort.value, defaultAscending(sort.value)));
    flip.addEventListener('click', () => rankBy(view.rank, !view.asc));
    more.addEventListener('click', () => {
        const next = shown;
        shown += PAGE;
        render(true);
        body.rows[next - from]?.focus({preventScroll:true});
    });
    earlier.addEventListener('click', () => { from = 0; render(true); });

    // --- Drawing
    // The amount beside the name on a phone is the one the rows are ranked by.
    function lead(tr) {
        const id = view.rank !== 'item' && heads.has(view.rank) ? view.rank : table.dataset.headline;
        const now = one('td[data-field="' + id + '"]', tr), old = one('td[data-lead]', tr);
        if (now === old) return;
        old?.removeAttribute('data-lead');
        now?.setAttribute('data-lead', 'true');
    }
    const cards = () => phone.matches && !dense?.checked;
    let from = first * PAGE, shown = from + PAGE, height = 0, drawn = '', toggleStamp = 1;
    function syncToggles(tr) {
        if (tr._toggleStamp === toggleStamp) return;
        tr._toggleStamp = toggleStamp;
        for (const link of all('a.tc-filter-toggle', tr)) {
            const {filterCol:id, filterVal:val} = link.dataset;
            const rule = rules.get(id);
            const active = rule?.eq !== undefined && rule.eq.toLowerCase() === val.toLowerCase();
            if (active) link.setAttribute('aria-current', 'true');
            else link.removeAttribute('aria-current');
            link.title = loc() !== 'en' ? (active ? t('clear_filter', 'Show all') : t('apply_filter', 'Only show')) + ': ' + val
                : active ? 'Show all · remove ' + val + ' filter' : 'Only show ' + val;
            const preview = new Map(rules);
            toggleRule(pack, preview, id, val);
            link.setAttribute('href', '?' + address(preview));
        }
    }
    function measure() {
        const headed = table.tHead.rows[0].getBoundingClientRect().height;
        height = body.rows[0]?.getBoundingClientRect().height || height;
        scroller.style.setProperty('--tc-head', headed + 'px');
    }
    function fill(line, rowsAway) {
        line.hidden = rowsAway <= 0;
        line.firstChild.style.height = Math.max(0, rowsAway) * height + 'px';
    }
    function render(force) {
        let start = from, end = Math.min(shown, order.length);
        const virtual = !cards();
        if (virtual) {
            const top = Math.max(0, scroller.scrollTop), room = scroller.clientHeight || innerHeight;
            // Stripes follow the row's place in the table, so begin on an even one.
            start = Math.max(0, Math.floor(top / height) - OVERSCAN) & ~1;
            end = Math.min(order.length, Math.ceil((top + room) / height) + OVERSCAN);
            start = Math.min(start, Math.max(0, end - 1) & ~1);
        }
        // A resize can change the spacers without changing the visible rows.
        // Sorting and filtering still force a redraw for the new order.
        const key = (virtual ? height : 'cards') + ':' + start + ':' + end;
        if (!force && key === drawn) return;
        drawn = key;
        const wanted = [];
        for (let i = start; i < end; i++) {
            const tr = row(order[i]);
            // Header and filter boxes are the first two rows of the grid.
            tr.setAttribute('aria-rowindex', i + 3);
            lead(tr);
            syncToggles(tr);
            wanted.push(tr);
        }
        const keep = new Set(wanted);
        for (const tr of [...body.rows]) {
            if (keep.has(tr)) continue;
            if (tr.contains(document.activeElement)) scroller.focus({preventScroll:true});
            tr.remove();
        }
        let next = body.firstChild;
        for (const tr of wanted) {
            if (tr === next) next = next.nextSibling;
            else body.insertBefore(tr, next);
        }
        fill(above, virtual ? start : 0);
        fill(below, virtual ? order.length - end : 0);
        more.hidden = virtual || end >= order.length;
        const nextCount = Math.min(PAGE, order.length - end);
        more.textContent = loc() === 'en' ? 'Show ' + nextCount + ' more' : t('show_more', 'Show more') + ' (' + fmtNum(nextCount) + ')';
        earlier.hidden = virtual || start === 0;
    }
    let frame;
    const soon = () => { frame ??= requestAnimationFrame(() => { frame = undefined; if (!lifetime.aborted) render(); }); };
    function layout() {
        // Phone cards use a fixed number of rows with no virtual scroll area.
        // Leave their heights to the browser and measure only in table mode.
        if (cards()) return render();
        measure();
        render();
        // The first pass can only guess at the height of a new kind of row.
        measure();
        render();
    }

    // --- Changing the view
    const defaultAscending = id => pack.byKey.get(id)?.asc ?? false;
    let typing;
    function narrowBy(id, text) {
        const input = inputs.get(id);
        const rule = parse(text, pack.byKey.get(id));
        input.setAttribute('aria-invalid', String(rule === undefined));
        if (rule === undefined) return;
        if (rule) rules.set(id, rule); else rules.delete(id);
        settle();
    }
    function settle() {
        clearTimeout(typing);
        // Large boards take a few milliseconds. Do not queue one per key.
        typing = setTimeout(() => { if (!lifetime.aborted) update(true); }, count > 4000 ? 90 : 0);
    }
    function reset() {
        clearTimeout(typing);
        for (const id of [...rules.keys()]) rules.delete(id);
        for (const box of inputs.values()) { box.value = ''; box.setAttribute('aria-invalid', 'false'); }
    }
    function rankBy(rank, asc) {
        view.rank = rank;
        view.asc = asc;
        update(true);
    }
    function togglePlace(id, value) {
        if (id in kept) return;
        const col = pack.byKey.get(id);
        if (!col?.pair) return;
        clearTimeout(typing);
        const active = toggleRule(pack, rules, id, value);
        const box = inputs.get(id);
        if (box) {
            box.value = active ? rules.get(id).raw : '';
            box.setAttribute('aria-invalid', 'false');
        }
        const pairBox = inputs.get(col.pair);
        if (active && pairBox) {
            pairBox.value = '';
            pairBox.setAttribute('aria-invalid', 'false');
        }
        update(true);
    }
    function reorder() {
        order = arrange(pack, view);
        positions.fill(-1);
        order.forEach((index, i) => { positions[index] = i; });
        table.setAttribute('aria-rowcount', order.length + 2);
        heading.textContent = order.length === count ? fmtNum(count) + (count === 1 && loc() === 'en' ? ' match' : ' ' + t('matches', 'matches'))
            : fmtNum(order.length) + (loc() === 'en' ? ' of ' : ' / ') + fmtNum(count) + ' ' + t('matches', 'matches');
        empty.hidden = Boolean(order.length);
        wipe.hidden = !rules.size;
    }
    function update(top) {
        toggleStamp++;
        reorder();
        if (top) {
            scroller.scrollTop = 0;
            from = 0;
            shown = PAGE;
        }
        render(true);
        publish();
        source.changed();
    }
    function headings() {
        for (const [id, th] of heads) {
            const link = one('a', th);
            if (!link) continue;
            const active = id === view.rank;
            if (active) th.setAttribute('aria-sort', view.asc ? 'ascending' : 'descending');
            else th.removeAttribute('aria-sort');
            link.classList.toggle('tc-rank', !active);
            link.title = active ? 'Reverse ranking' : 'Rank all matches by ' + th.dataset.rankLabel;
            const asc = active ? !view.asc : defaultAscending(id);
            const target = new URLSearchParams(address());
            target.set('rank', id);
            target.set('dir', asc ? 'asc' : 'desc');
            target.delete('page');
            link.setAttribute('href', '?' + target);
            // Sorted here, so hovering must not fetch the server's page.
            link.dataset.topcoatLink = 'never';
        }
        sort.value = view.rank;
        // A ranking by a hidden column arrives in order, without its amounts.
        flip.disabled = !pack.byKey.has(view.rank);
        const order = view.asc ? t('low_first', 'Low first') : t('high_first', 'High first');
        flip.textContent = view.asc ? '↑' : '↓';
        flip.title = order;
        flip.setAttribute('aria-label', loc() === 'en' ? order + '. Reverse order' : order);
    }
    // The applied view, as the server would read it back.
    function state(ruleMap = rules) {
        const gf = {...kept};
        let sourceValue = '';
        if (sourceParam) {
            const src = ruleMap.get('source'), dc = ruleMap.get('dc');
            if (src?.eq !== undefined && !dc) sourceValue = src.eq;
            else if (dc?.eq !== undefined && !src) sourceValue = dc.eq;
        }
        for (const [id, rule] of ruleMap) {
            if (sourceValue && (id === 'source' || id === 'dc') && rule.eq === sourceValue) continue;
            gf[id] = wire(rule);
        }
        const same = view.rank === pack.rank && view.asc === pack.asc;
        // Widths without a column list are a Classic address.
        const keys = layoutOf(), native = keys === opened && (query.get('metrics') || !widths);
        const next = {
            q:view.find,
            gf:Object.keys(gf).length ? JSON.stringify(gf) : '',
            rank:same ? (query.get('rank') || '') : view.rank,
            dir:same ? (query.get('dir') || '') : view.asc ? 'asc' : 'desc',
            metrics:native ? (query.get('metrics') || '') : keys,
            'col-widths':widths,
        };
        if (sourceParam) next[sourceParam] = sourceValue;
        return next;
    }
    function address(ruleMap = rules) {
        const here = new URLSearchParams(location.search), next = new URLSearchParams(query);
        if (!here.has('world')) next.delete('world');
        if (here.get('lang')) next.set('lang', here.get('lang'));
        for (const [key, value] of Object.entries(state(ruleMap))) {
            if (value) next.set(key, value); else next.delete(key);
        }
        // A bare address means the saved or default view, not this one.
        if (![...next.keys()].some(k => k !== 'lang' && k !== 'world')) next.set('page', '1');
        return next.toString();
    }
    // Links and forms elsewhere on the page still describe the server's
    // view. Move the parts they share with it along, and leave links whose
    // purpose is to change one of them alone.
    let edited = false;
    function publish() {
        const next = state();
        if (!edited && stateKeys.every(k => next[k] === applied[k])) { headings(); return; }
        edited = true;
        history.replaceState(history.state, '', location.pathname + '?' + address());
        const chips = one('.tc-rule-chips', root);
        if (chips) chips.hidden = next.gf !== (query.get('gf') || '');
        for (const link of all('a[href^="?"], a.tc-export-all', root)) {
            const [path, rest] = link.getAttribute('href').split('?');
            const [search, hash] = rest.split('#');
            const params = new URLSearchParams(search);
            if (link.matches('.tc-rule-chips a, .tc-applied-limits a, .tc-filter-toggle, .tc-clear-all, .tc-reset')) continue;
            for (const key of stateKeys) {
                if (key === sourceParam && link.closest('.tc-flip-modes') || LAYOUT.includes(key) && link.closest('#tc-columns')) continue;
                if ((params.get(key) || '') !== applied[key]) continue;
                if (next[key]) params.set(key, next[key]); else params.delete(key);
            }
            link.setAttribute('href', path + '?' + params + (hash ? '#' + hash : ''));
        }
        for (const form of all('form[data-tc-browse]', root)) {
            for (const key of stateKeys) {
                if (LAYOUT.includes(key) && form.id === 'tc-columns') continue;
                let field = form.elements.namedItem(key);
                if (!field && next[key]) {
                    field = el('input');
                    Object.assign(field, {type:'hidden', name:key});
                    form.prepend(field);
                }
                if (!field || field instanceof RadioNodeList) continue;
                if (field.tagName === 'SELECT') {
                    const wanted = [...field.options].find(o => o.value === (next[key] || (key === 'rank' ? view.rank : '')));
                    if (wanted) {
                        for (const option of field.options) option.defaultSelected = option === wanted;
                        field.value = wanted.value;
                        if (field.dataset.place) field.dispatchEvent(new Event('ultros:place-reset'));
                    }
                } else {
                    field.defaultValue = next[key];
                    // Leave the box someone is typing in as they typed it.
                    if (field !== document.activeElement) field.value = next[key];
                }
            }
        }
        Object.assign(applied, next);
        headings();
        results.dispatchEvent(new CustomEvent('ultros:view', {bubbles:true}));
    }

    // --- Start with what is on screen.
    reorder();
    claim();
    results.dataset.live = 'true';
    const pager = one('.tc-grid-pager', results);
    if (pager) pager.hidden = true;
    source.adopt({
        size:() => order.length,
        near:(tr, step) => {
            const place = positions[numbers.get(tr)];
            const index = place === undefined || place < 0 ? undefined : order[place + step];
            return index === undefined ? undefined : row(index);
        },
        // Bring a row that was scrolled past back into the document.
        reveal:tr => {
            const place = positions[numbers.get(tr)];
            if (tr.isConnected || place === undefined || place < 0) return;
            if (cards()) { from = Math.min(from, place); shown = Math.max(shown, place + 1); }
            else scroller.scrollTop = Math.max(0, (place + .5) * height - scroller.clientHeight / 2);
            render(true);
        },
        records:() => order.map(index => [
            name(index), at(pack.meta, index) + at(pack.warning, index),
            ...cols.map(col => col.key === 'trend' && pack.trace ? pack.trace.label[index] || '—' : cell(col, index)),
            pack.note[index], new URL(at(pack.href, index).replace('{}', pack.item[index]), location.href).href,
        ]),
    });
    const place = places.get(entry());
    if (!cards() && (place || first)) {
        measure();
        const back = place && !scroller.scrollTop ? place.top : undefined;
        // Give the scroller its full length before asking it to move.
        render(true);
        const top = back ?? (first && !scroller.scrollTop ? first * PAGE * height : undefined);
        if (top !== undefined) scroller.scrollTop = top;
    } else if (place) {
        from = place.from;
        shown = place.shown;
    }
    layout();
    headings();
    // The search box may have changed while this was on its way.
    if (view.find !== applied.q) publish();
    if (place?.item !== undefined && document.activeElement === document.body) {
        [...body.rows].find(tr => pack.item[numbers.get(tr)] === place.item)?.querySelector('th a')?.focus({preventScroll:true});
    }

    const options = {signal:lifetime};
    // Everything a change of columns needs. That code loads on the first one.
    const grid = {
        one, all, el, at, charts, source, lifetime, results, table, scroller, heads, rows, numbers, pattern,
        narrow, sizer, load, build, write, box, size, layout, update, address, view,
        get pack() { return pack; }, get cols() { return cols; }, get url() { return loaded; }, set chart(svg) { chart ??= svg; },
        /** Put these columns and widths into effect. The caller moves the cells. */
        use(next) {
            if (next.pack) {
                pack = next.pack;
                count = pack.item.length;
                positions = new Int32Array(count).fill(-1);
            }
            cols = next.cols ?? cols;
            widths = next.widths ?? widths;
            span();
            choices();
        },
    };
    const columns = () => import('./workspace-board-columns.js' + revision);
    if (cols.some(c => charts.has(c.key))) columns().then(m => m.history(grid)).catch(() => {});
    results.addEventListener('ultros:layout', event => {
        event.preventDefault();
        // Without that code the server can still draw them.
        columns().then(m => m.arrange(grid, event.detail)).catch(() => { if (!lifetime.aborted) location.assign(event.detail.href); });
    }, options);
    one('#tc-columns', results)?.dispatchEvent(new Event('ultros:live'));
    search?.addEventListener('input', () => {
        view.find = search.value.trim();
        // This box is applied as you type, so nothing waits to be sent.
        search.defaultValue = search.value;
        settle();
    }, options);
    search?.addEventListener('keydown', event => {
        if (event.key === 'Enter' && !event.isComposing) event.preventDefault();
    }, options);
    scroller.addEventListener('scroll', soon, {...options, passive:true});
    table.tHead.addEventListener('click', event => {
        const link = event.target.closest('th[data-width-key] a');
        if (!link || event.button || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
        const id = link.closest('th').dataset.widthKey;
        event.preventDefault();
        event.stopPropagation();
        rankBy(id, id === view.rank ? !view.asc : defaultAscending(id));
    }, options);
    table.tHead.addEventListener('keydown', event => {
        if (event.key !== 'Escape' || !event.target.matches('input') || !event.target.value) return;
        event.stopPropagation();
        event.target.value = '';
        event.target.dispatchEvent(new Event('input'));
    }, options);
    body.addEventListener('click', event => {
        const toggle = event.target.closest('a.tc-filter-toggle');
        if (toggle) {
            if (event.button || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
            event.preventDefault();
            event.stopPropagation();
            togglePlace(toggle.dataset.filterCol, toggle.dataset.filterVal);
            return;
        }
        const link = event.target.closest('a[href]');
        const key = entry();
        if (!link || !key || event.defaultPrevented || event.ctrlKey || event.metaKey || event.shiftKey) return;
        places.set(key, {top:scroller.scrollTop, from, shown, item:pack.item[numbers.get(link.closest('tr'))]});
        if (places.size > 30) places.delete(places.keys().next().value);
    }, options);
    const resized = new ResizeObserver(() => { if (!lifetime.aborted) layout(); });
    resized.observe(scroller);
    dense?.addEventListener('change', () => requestAnimationFrame(layout), options);
    phone.addEventListener('change', layout, options);
    // Topcoat reuses these nodes for the next page. Hand back plain markup.
    lifetime.addEventListener('abort', () => {
        clearTimeout(typing);
        resized.disconnect();
        for (const part of [narrow, sizer, above, foot, empty, bar, more, earlier]) part.remove();
        delete results.dataset.live;
        if (pager) pager.hidden = false;
        scroller.style.removeProperty('--tc-head');
    }, {once:true});
}
