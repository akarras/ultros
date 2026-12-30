// The item's price chart. The server draws a plain SVG with a list of
// readings; this redraws the same history beside today's listings on one
// price axis, and lets a reader inspect it, zoom and try a price of their own.
// The analysis lives in workspace-market.js, where tests can reach it.
const revision = new URL(import.meta.url).search;
const M = await import('./workspace-market.js' + revision);
const {HOUR, DAY, gil, short, count, when, day, stamp} = M;
const i18n = () => globalThis.__ultrosI18n;
const t = (key, fallback, vars) => (i18n()?.t && i18n().locale?.() !== 'en') ? i18n().t(key, vars, fallback) : fallback;
const NS = 'http://www.w3.org/2000/svg';
const TOP = 20, FOOT = 20, LEFT = 4;

const node = (tag, attributes = {}, text) => {
    const el = document.createElementNS(NS, tag);
    for (const [key, value] of Object.entries(attributes)) if (value !== undefined) el.setAttribute(key, value);
    if (text !== undefined) el.textContent = text;
    return el;
};
export const html = (tag, attributes = {}, ...children) => {
    const el = document.createElement(tag);
    for (const [key, value] of Object.entries(attributes)) {
        if (value === undefined || value === false) continue;
        if (key in el && typeof value !== 'string') el[key] = value; else el.setAttribute(key, value);
    }
    el.append(...children);
    return el;
};
const button = (text, className) => html('button', {type:'button', class:className}, text);

// Repeat visits to a period, and the hover before a click, share a request.
const kept = new Map();
export function load(url) {
    const old = kept.get(url);
    if (old && performance.now() - old.at < 60_000) return old.data;
    const data = fetch(url, {signal:AbortSignal.timeout(20_000)}).then(r => r.ok ? r.json() : Promise.reject(new Error(url + ' ' + r.status)));
    kept.set(url, {at:performance.now(), data});
    if (kept.size > 60) kept.delete(kept.keys().next().value);
    data.catch(() => kept.delete(url));
    return data;
}
// A price being tried survives a live refresh of the plot.
const tried = new WeakMap();

// Match history::expand_period after an in-place period change. A compact
// link uses period, a study also needs its range, and Classic reads only
// the range or the two epoch bounds. Preserve explicit HQ overrides.
export function setChartWindow(url, period, now, hq = url.searchParams.get('hq')) {
    const p = url.searchParams;
    const classic = p.get('full') === '1';
    for (const key of ['period','range','from','to']) if (p.has(key)) p.delete(key);
    if (classic && !hq && ['hq','nq'].includes(p.get('quality'))) {
        if (period) p.set('hq', p.get('quality') === 'hq' ? 'true' : 'nq');
        else p.delete('hq');
    }
    if (!period) return;
    if (!classic) p.set('period', period);
    if (!classic && !['overlay','grid'].includes(p.get('view'))) return;
    if (period === '90') {
        p.set('from', now - 90 * DAY);
        p.set('to', now);
    } else {
        const preset = {7:'7d', 30:'1mo', 365:'1y'}[period];
        if (preset) p.set('range', preset);
    }
}

// World comparisons and return links carry the destination market in the path.
export function chartLinkHref(href, address, item, old, period, now) {
    const relative = href.startsWith('?');
    const there = new URL(href, address);
    if (!relative && (there.origin !== address.origin || there.searchParams.has('full')
        || there.pathname.match(/^\/item\/(?:[^/]+\/)?(\d+)$/)?.[1] !== String(item))) return;
    if ((there.searchParams.get('period') || '') !== old) return;
    setChartWindow(there, period, now);
    return (relative ? '' : there.pathname) + there.search + there.hash;
}

export function exploreChart(one, all, root = document, signal) {
    const plot = one('.tc-plot', root);
    const box = plot?.closest('#tc-market-series');
    if (!box?.dataset.history || plot.getAttribute('role') === 'slider') return;
    const fold = box.closest('#tc-chart-fold'), panel = one('#tc-ask', fold);
    const output = one('#tc-point', box), values = one('.tc-chart-table', box);
    const options = {signal};
    const readFacts = () => JSON.parse(one('#tc-market-depth', fold)?.dataset.market || '{"book":[]}');
    let facts = readFacts();
    const now = facts.now || Date.now() / 1000;
    const comparing = box.dataset.comparing === 'true';
    const first = {period:box.dataset.period || '', parts:JSON.parse(box.dataset.history).map(p => ({name:p.name, ...M.unpack(p.history)}))};
    const quality = /[?&]hq=(hq|nq)/.exec(box.dataset.series || '')?.[1];
    const only = quality === 'hq' ? 1 : quality === 'nq' ? 0 : null;
    let {parts, period} = first;

    // The folded phone preview refers to these shapes by ID.
    const thumbs = node('defs');
    thumbs.append(...all('#tc-thumb-primary, #tc-thumb-peer', plot));
    const scene = node('g'), pointer = node('g', {class:'tc-pointer'});
    plot.replaceChildren(thumbs, scene, pointer);
    plot.removeAttribute('preserveAspectRatio');
    plot.removeAttribute('hidden');
    box.classList.add('tc-live-plot');
    one('.tc-note', box)?.remove();
    const tip = html('div', {class:'tc-plot-tip', hidden:true, 'aria-hidden':'true'});
    const tag = html('div', {class:'tc-price-tag tc-listed-tag', 'aria-hidden':'true', hidden:true});
    const handle = html('div', {class:'tc-price-tag tc-ask-tag', role:'slider', tabindex:'0', 'aria-orientation':'vertical', 'aria-label':t('price', 'Your price'), hidden:true});
    const extra = button('', 'tc-plot-tool'), reset = button('Reset zoom', 'tc-plot-tool tc-plot-reset');
    const legend = html('span', {class:'tc-key'}), total = html('span', {class:'tc-count'});
    let axis = one('.tc-axis', box);
    if (!axis || axis.classList.contains('tc-time')) { axis = html('div', {class:'tc-axis'}); plot.before(axis); }
    axis.replaceChildren(legend, total, extra, reset);
    // Keep the price labels and tooltip in the plot's coordinate system.
    // Updating a label no longer forces layout to find the SVG's offset.
    const area = html('div', {class:'tc-plot-area'});
    plot.before(area);
    area.append(plot, tip, tag, handle);
    const story = html('ul', {class:'tc-events', 'aria-label':'What changed'});
    area.after(story);

    const memory = tried.get(fold) || {};
    if (fold) tried.set(fold, memory);
    const hidden = new Set();
    let everything = false, zoom = null, size = {width:0, height:0};
    let series = [], stops = [], sales = [], index = -1, inspecting = false, view, x, y, focus, rule;
    let gaps = [], mine = {listings:[], alerts:[], names:[]};

    // --- Model: what this window holds ------------------------------------
    const split = () => !comparing && only === null && facts.hq;
    const domain = () => {
        const known = parts.flatMap(p => p.sales ? [p.sales[0]?.t] : [p.buckets[0]?.t0]).filter(Boolean);
        const start = period ? now - Number(period) * DAY : Math.min(now - HOUR, ...known);
        return [start, Math.max(now, ...parts.flatMap(p => p.sales?.at(-1)?.t || []))];
    };
    function model() {
        const [start, end] = zoom || domain();
        const inside = t => t >= start && t <= end;
        const sides = split() && parts.length === 1 && parts[0].sales && parts[0].side === undefined
            ? [t('nq', 'NQ'), t('hq', 'HQ')].map((name, hq) => ({name, side:hq, sales:parts[0].sales.filter(s => s.hq === hq)}))
            : parts.map((part, i) => ({...part, name:part.name || (only === 1 ? t('hq', 'HQ') : t('nq', 'NQ')), side:part.side ?? i}));
        const fitting = part => part.sales ? M.chooseBucket(part.sales.filter(s => inside(s.t)), start, end) : part.width;
        // Two markets compare only over the same stretches of time.
        const shared = comparing && Math.max(...sides.map(fitting));
        series = sides.map(part => {
            const own = part.sales?.filter(s => inside(s.t));
            const width = own ? shared || fitting(part) : part.width;
            const buckets = own ? M.bucketize(own, width) : part.buckets.filter(b => b.t1 > start && b.t0 < end);
            return {...part, sales:own, width, buckets, line:M.trend(buckets), n:own ? own.length : buckets.reduce((sum, b) => sum + b.n, 0)};
        }).filter(part => part.n || sides.length === 1 || comparing);
        const shown = series.filter(s => !hidden.has(s.side));
        sales = shown.flatMap(s => (s.sales || []).map(sale => ({...sale, side:s.side})));
        const steps = new Map();
        for (const s of shown) {
            if (!s.line.length && s.sales && !comparing) {
                for (const sale of s.sales) steps.set('s' + s.side + ':' + steps.size, {t:sale.t, marks:[{side:s.side, sale}]});
            } else for (const b of s.buckets) {
                const key = b.t0 + ':' + s.width, stop = steps.get(key);
                if (stop) stop.marks.push({side:s.side, b}); else steps.set(key, {t:b.t, marks:[{side:s.side, b}]});
            }
        }
        stops = [...steps.values()].sort((a, b) => a.t - b.t);
        return {start, end, shown};
    }
    const nameOf = side => series.length > 1 || comparing ? (series.find(s => s.side === side)?.name || '') + ' ' : '';
    const world = id => (facts.worlds || []).find(w => w[0] === id)?.[1];
    const period_ = b => b.t1 - b.t0 < DAY ? stamp(b.t0) : b.t1 - b.t0 === DAY ? day(b.t0) : day(b.t0) + '–' + day(Math.min(b.t1 - 1, now));
    const lines = mark => mark.sale ? [
        [nameOf(mark.side) + gil(mark.sale.p) + ' ' + t('gil', 'gil'), 'price'],
        [count(mark.sale.u, 'unit') + (mark.sale.u > 1 ? ' · ' + gil(mark.sale.p * mark.sale.u) + ' ' + t('total', 'total') : '')],
        ...(world(mark.sale.w) ? [[world(mark.sale.w)]] : []),
    ] : [
        [nameOf(mark.side) + (mark.b.n > 1 ? 'median ' : '') + gil(mark.b.p) + ' ' + t('gil', 'gil'), 'price'],
        ...(mark.b.n >= 4 && mark.b.a < mark.b.b ? [['Middle 50% ' + gil(mark.b.a) + '–' + gil(mark.b.b)]] : []),
        ...(mark.b.n > 1 && mark.b.high > mark.b.low ? [['Low ' + gil(mark.b.low) + ', high ' + gil(mark.b.high)]] : []),
        [count(mark.b.n, 'sale') + ' · ' + count(mark.b.u, 'unit')],
    ];
    const title = stop => (stop.marks[0].sale ? stamp(stop.t) : period_(stop.marks[0].b)) + ' UTC';
    const missing = stop => comparing ? series.filter(s => !hidden.has(s.side) && !stop.marks.some(m => m.side === s.side)).map(s => s.name + ' no sales') : [];
    const reading = stop => [title(stop), ...stop.marks.flatMap(m => lines(m).map(l => l[0])), ...missing(stop)].join(' · ');

    // --- Drawing ------------------------------------------------------------
    function draw() {
        const {width, height} = size;
        if (!width || !height) return;
        const {start, end, shown} = model();
        const book = facts.book.map(([p, u, hq, w]) => ({p, u, hq, w})).filter(l => only === null || l.hq === only);
        const visible = book.filter(l => !split() || !hidden.has(l.hq));
        const listed = visible.length ? Math.min(...visible.map(l => l.p)) : undefined;
        const prices = shown.flatMap(s => s.sales ? s.sales.map(v => v.p) : s.buckets.flatMap(b => [b.a, b.b]));
        // The newest sales count too when they all agree on a new price.
        const late = shown.flatMap(s => { const run = s.sales && M.departure(s.sales, s.line); return run ? [{n:Math.max(3, run.n), p:run.p}] : []; });
        const fit = M.scale({prices, points:[...shown.flatMap(s => s.line), ...late], listed, everything});
        plot.setAttribute('viewBox', '0 0 ' + width + ' ' + height);
        if (!fit) {
            scene.replaceChildren(node('text', {class:'tc-empty', x:width / 2, y:height / 2, 'text-anchor':'middle'}, t('history_no_listings', 'No sales or listings in this window')));
            pointer.replaceChildren();
            handle.hidden = tag.hidden = true;
            view = undefined;
            finish(shown, fit);
            return;
        }
        const {low, high, limit, floor:least} = fit;
        const marks = M.ticks(low, high, height > 260 ? 6 : 4);
        const column = Math.max(52, ...marks.map(n => short(n).length * 7 + 14), listed ? short(listed).length * 7 + 14 : 0);
        const strip = visible.length ? (width > 700 ? 170 : width > 440 ? 100 : 58) : 0;
        const right = width - strip - column, bottom = height - FOOT;
        const lane = Math.round((bottom - TOP) * .13), base = bottom - lane - 8;
        x = t => LEFT + 6 + (right - LEFT - 12) * (t - start) / (end - start || 1);
        y = p => base - (base - TOP) * (Math.max(low, Math.min(p, high)) - low) / (high - low || 1);
        view = {start, end, right, column, strip, base, bottom, low, high, limit, least, visible, listed:listed <= high ? listed : undefined, labels:[], price:py => low + (base - py) / (base - TOP) * (high - low)};
        const out = [];
        for (const n of marks) {
            out.push(node('path', {class:'tc-grid', d:'M' + LEFT + ' ' + y(n) + 'H' + right}));
            const label = node('text', {x:right + column / 2, y:y(n) + 4, 'text-anchor':'middle'}, short(n));
            view.labels.push([label, y(n)]);
            out.push(label);
        }

        // Dates share one row with what the bars mean.
        const times = M.timeTicks(start, end, Math.max(2, (right - LEFT) / (width > 440 ? 90 : 52)));
        let after = LEFT;
        for (const t of times) {
            const label = times.length > 1 && times[1] - times[0] < DAY && t % DAY ? when(t, {hour:'2-digit', minute:'2-digit'})
                : end - start > 200 * DAY ? when(t, {month:'short', year:'2-digit'}) : day(t);
            // A date at either edge leans in rather than going missing.
            const half = label.length * 3.2, at = Math.max(LEFT + half, Math.min(right - half, x(t)));
            if (at - half < after) continue;
            out.push(node('text', {x:at, y:height - 5, 'text-anchor':'middle'}, label));
            after = at + half + 5;
        }

        // Volume: one quiet colour, whole days or weeks.
        const wide = period === '365' ? M.WEEK : period === '30' ? DAY : M.volumeWidth(end - start);
        const amounts = new Map();
        for (const s of shown) for (const v of M.volume(s.sales, s.buckets, s.sales ? wide : Math.max(wide, s.width))) {
            const sum = amounts.get(v.t0) || {...v, u:0, n:0};
            sum.u += v.u;
            sum.n += v.n;
            amounts.set(v.t0, sum);
        }
        const most = Math.max(1, ...[...amounts.values()].map(v => v.u));
        let bars = '';
        for (const v of amounts.values()) {
            const a = Math.max(LEFT, x(Math.max(start, v.t0))) + .75, b = Math.min(right, x(Math.min(end, v.t1))) - .75;
            const tall = Math.max(1.5, lane * v.u / most);
            if (b > a) bars += 'M' + a.toFixed(1) + ' ' + bottom + 'V' + (bottom - tall).toFixed(1) + 'H' + b.toFixed(1) + 'V' + bottom + 'Z';
        }
        out.push(node('path', {class:'tc-volume', d:bars}));

        // Times nothing was listed, along the foot of the price area.
        for (const [a, b] of gaps) if (b > start && a < end) {
            const from = x(Math.max(a, start)), to = x(Math.min(b, end));
            out.push(node('rect', {class:'tc-dry', x:from, y:TOP, width:Math.max(2, to - from), height:base - TOP}));
        }
        const patches = (facts.patches || []).filter(([t]) => t > start && t < end).sort((a, b) => b[0] - a[0]);
        let clear = right + 1;
        for (const [t, name] of patches) {
            out.push(node('path', {class:'tc-patch', d:'M' + x(t) + ' ' + TOP + 'V' + base}));
            if (clear - x(t) < (width > 700 ? 66 : 34) || x(t) < 40) continue;
            out.push(node('text', {class:'tc-patch-name', x:x(t), y:TOP - 7, 'text-anchor':'middle'}, (width > 700 ? 'Patch ' : '') + name));
            clear = x(t);
        }

        for (const s of shown) {
            const group = node('g', {class:s.side ? 'tc-peer' : 'tc-primary'});
            const joined = M.runs(s.line, s.width, high, low);
            if (shown.length === 1) for (const run of joined) for (const area of M.bands(run)) {
                const edge = side => area.map(b => x(b.t).toFixed(1) + ' ' + y(b[side]).toFixed(1));
                group.append(node('path', {class:'tc-band', d:'M' + edge('b').join('L') + 'L' + edge('a').reverse().join('L') + 'Z'}));
            }
            if (s.sales) group.append(node('path', {class:'tc-dots' + (joined.length ? '' : ' tc-alone' + (shown.some(o => o.line.length) ? ' tc-beside' : '')),
                d:s.sales.filter(v => v.p <= limit && v.p >= least).map(v => 'M' + x(v.t).toFixed(1) + ' ' + y(v.p).toFixed(1) + 'h0').join('')}));
            else if (!joined.length) group.append(node('path', {class:'tc-dots tc-alone', d:s.buckets.filter(b => b.p <= limit).map(b => 'M' + x(b.t).toFixed(1) + ' ' + y(b.p).toFixed(1) + 'h0').join('')}));
            group.append(node('path', {class:'tc-line', d:joined.map(run => 'M' + run.map(b => x(b.t).toFixed(1) + ' ' + y(b.p).toFixed(1)).join('L') + (run.length === 1 ? 'h0' : '')).join('')}));
            const mark = joined.at(-1)?.at(-1);
            s.end = mark && {x:x(mark.t), y:y(mark.p)};
            out.push(group);
        }
        // Name each line where it ends. Two close ends move apart.
        const ends = shown.filter(s => s.end).sort((a, b) => a.end.y - b.end.y);
        const clash = ends.length === 2 && ends[1].end.y - ends[0].end.y < 18;
        ends.forEach((s, i) => {
            const text = comparing || series.length > 1 ? s.name : 'Median';
            // Step under the line when the cheapest listing runs where the name would sit.
            const crowded = listed <= high && Math.abs(y(listed) - (s.end.y - 13)) < 9;
            const below = clash ? i === 1 : crowded || s.end.y < TOP + 14;
            out.push(node('text', {class:'tc-name' + (s.side ? ' tc-peer' : ''), x:Math.min(s.end.x, right - 6), y:s.end.y + (below ? 17 : -9), 'text-anchor':'end'}, text));
        });

        if (strip) {
            const from = right + column, reach = strip - 6, step = 6, bins = new Map();
            let over = 0;
            for (const l of visible) {
                if (l.p > high) { over++; continue; }
                const row = Math.floor((base - y(l.p)) / step), bin = bins.get(row) || {u:0, n:0, low:l.p, high:l.p, w:l.w, rows:[]};
                bin.u += l.u;
                bin.n++;
                bin.high = Math.max(bin.high, l.p);
                if (l.p < bin.low) { bin.low = l.p; bin.w = l.w; }
                bins.set(row, bin);
            }
            const top = Math.max(1, ...[...bins.values()].map(b => b.u));
            view.bins = bins;
            view.step = step;
            out.push(node('path', {class:'tc-grid', d:'M' + (from + .5) + ' ' + TOP + 'V' + base}));
            for (const [row, bin] of bins) out.push(node('rect', {class:'tc-stock-bar', x:from + 1, y:base - (row + 1) * step + .5, height:step - 1, width:Math.max(3, reach * Math.sqrt(bin.u / top))}));
            const shownCount = facts.listings > facts.book.length && over ? facts.listings - (visible.length - over) : over;
            if (over) out.push(node('text', {x:from + 4, y:TOP - 7}, width > 440 ? gil(shownCount) + ' listed higher' : '+' + gil(shownCount)));
            out.push(node('text', {x:from + 4, y:height - 5}, width > 440 ? t('market_listing', 'Listed now') : t('market_listing', 'Listed')));
            if (listed <= high) out.push(node('path', {class:'tc-listed', d:'M' + LEFT + ' ' + y(listed) + 'H' + (width - 4)}));
            for (const l of mine.listings) if (l.p <= high) out.push(node('path', {class:'tc-mine', d:'M' + (from + reach) + ' ' + (y(l.p) - 5) + 'l5 5l-5 5l-5 -5z'}));
        }
        for (const a of mine.alerts) if (a.p <= high && a.p >= low) out.push(node('path', {class:'tc-alert', d:'M' + LEFT + ' ' + y(a.p) + 'H' + right}),
            node('text', {class:'tc-alert-name', x:LEFT + 4, y:y(a.p) - 4}, t('alerts', 'Alert')));
        for (const s of sales) if (mine.names.some(([t, p]) => t === s.t && p === s.p) && s.p <= limit) out.push(node('circle', {class:'tc-bought', cx:x(s.t), cy:y(s.p), r:6}));
        scene.replaceChildren(...out);

        rule = node('path', {class:'tc-cursor', visibility:'hidden'});
        focus = [0, 1].map(side => node('circle', {r:5, class:'tc-focus' + (side ? ' tc-alt' : ''), visibility:'hidden'}));
        view.select = node('rect', {class:'tc-zooming', visibility:'hidden'});
        view.ask = node('path', {class:'tc-asking', visibility:'hidden'});
        pointer.replaceChildren(view.select, rule, view.ask, ...focus);
        tag.hidden = view.listed === undefined;
        finish(shown, fit);
        placeAsk();
    }
    function place(el, at, text) {
        el.textContent = text;
        el.style.left = view.right + 2 + 'px';
        el.style.width = view.column - 4 + 'px';
        el.style.top = at + 'px';
    }
    /** The listing's label makes way for yours, and the scale for both. */
    function placeTags(asked) {
        const taken = asked === undefined ? [] : [asked];
        if (!tag.hidden) {
            const own = y(view.listed), room = 25;
            let at = own;
            if (Math.abs(own - asked) < room) {
                const above = asked - room, below = asked + room;
                at = (own <= asked ? above >= TOP : below > view.base) ? above : below;
            }
            place(tag, at, short(view.listed));
            taken.push(at);
        }
        for (const [label, at] of view.labels) label.setAttribute('visibility', taken.some(t => Math.abs(t - at) < 19) ? 'hidden' : 'visible');
    }
    function finish(shown, fit) {
        const n = shown.reduce((sum, s) => sum + s.n, 0);
        total.textContent = count(n, 'sale');
        if (series.length > 1 || comparing) legend.replaceChildren(...series.map(s => {
            const toggle = button(s.name, 'tc-series' + (s.side ? ' tc-alt' : ''));
            toggle.setAttribute('aria-pressed', String(!hidden.has(s.side)));
            toggle.title = (hidden.has(s.side) ? 'Show ' : 'Hide ') + s.name;
            toggle.addEventListener('click', () => {
                if (hidden.has(s.side)) hidden.delete(s.side);
                else if (hidden.size < series.length - 1) hidden.add(s.side);
                draw();
                [...legend.children].find(b => b.textContent === s.name)?.focus();
            }, options);
            return toggle;
        }));
        else legend.replaceChildren(...[shown[0]?.line.length ? ['Median', ''] : ['Each sale', 'tc-dot-key'],
            ...(shown[0] && M.runs(shown[0].line, shown[0].width).some(run => M.bands(run).length) ? [['Middle 50%', 'tc-range']] : [])]
            .map(([text, name]) => html('span', {class:name}, text)));
        const away = fit ? fit.above + fit.below : 0;
        extra.hidden = !away && !everything;
        extra.textContent = everything ? 'Fit usual prices' : !fit ? '' : fit.above && fit.below ? gil(away) + ' sales off scale · Show'
            : fit.above ? (size.width < 440 ? gil(fit.above) : count(fit.above, 'sale')) + ' above ' + short(fit.limit) + ' · Show' : count(fit.below, 'sale') + ' below ' + short(fit.floor) + ' · Show';
        reset.classList.toggle('tc-idle', !zoom);
        reset.disabled = !zoom;
        if (index < 0 || index >= stops.length) index = stops.length - 1;
        plot.setAttribute('aria-valuemin', '1');
        plot.setAttribute('aria-valuemax', String(Math.max(1, stops.length)));
        if (values) {
            one('ol', values).replaceChildren(...stops.map(stop => html('li', {}, reading(stop))));
            const all = shown.flatMap(s => s.sales ? s.sales.map(v => v.p) : s.buckets.flatMap(b => [b.a, b.b]));
            const note = one('p', values);
            if (note && all.length) note.textContent = 'Lowest ' + gil(Math.min(...all)) + ', highest ' + gil(Math.max(...all)) + '.';
        }
        choose(index, false);
        tell(shown);
        preview(shown);
    }
    function tell(shown) {
        const events = shown.flatMap((s, i) => M.explain({points:s.line, patches:i ? [] : facts.patches, sales:s.sales || [], gaps:i ? [] : gaps,
            start:view?.start ?? now, now, label:nameOf(s.side)?.trim() || ''}).map(e => ({...e, side:s.side})));
        const few = shown.length && shown.every(s => !s.line.length) && shown.some(s => s.n);
        if (few) events.unshift({text:'Too few sales here for a trend. Each dot is one sale.'});
        if (!shown.some(s => s.n)) events.unshift({text:t('history_no_listings', 'No sales here. Try a longer period.')});
        events.sort((a, b) => (b.kind === 'jump') - (a.kind === 'jump'));
        const rows = events.slice(0, 3).map(e => html('li', {'data-kind':e.kind || 'note', 'data-side':e.side ? '1' : undefined}, e.text));
        story.replaceChildren(...rows);
        story.hidden = false;
    }

    // --- Inspecting -----------------------------------------------------------
    function choose(next, inspect, stop = stops[next]) {
        index = next;
        inspecting = inspect;
        for (const dot of focus || []) dot.setAttribute('visibility', 'hidden');
        rule?.setAttribute('visibility', 'hidden');
        tip.hidden = true;
        const text = stop ? reading(stop) : t('history_no_listings', 'No sales in this window');
        if (output) output.textContent = text;
        plot.setAttribute('aria-valuenow', String(Math.max(1, next + 1)));
        plot.setAttribute('aria-valuetext', text);
        if (!inspect || !stop || !view) return;
        let top = view.base;
        for (const {side, b, sale} of stop.marks) {
            const p = b ? b.p : sale.p;
            if (p > view.high || p < view.low) continue;
            focus[side].setAttribute('cx', x(b ? b.t : sale.t));
            focus[side].setAttribute('cy', y(p));
            focus[side].setAttribute('visibility', 'visible');
            top = Math.min(top, y(p));
        }
        const px = Math.max(LEFT, Math.min(view.right, x(stop.t)));
        rule.setAttribute('d', 'M' + px + ' ' + TOP + 'V' + view.bottom);
        rule.setAttribute('visibility', 'visible');
        show(px, top, title(stop), stop.marks.flatMap(m => lines(m).map(([text, kind]) => [text, kind && 'tc-tip-price' + (m.side ? ' tc-alt' : '')])).concat(missing(stop).map(text => [text])));
    }
    function show(px, top, heading, rows) {
        tip.replaceChildren(html('small', {}, heading), ...rows.map(([text, name]) => html('div', {class:name || undefined}, text)));
        tip.hidden = false;
        const room = tip.offsetWidth + 14;
        tip.style.left = (px + room > size.width ? Math.max(0, px - room) : px + 14) + 'px';
        tip.style.top = Math.max(0, Math.min(top - 10, view.bottom - tip.offsetHeight)) + 'px';
    }
    const local = event => {
        const bounds = plot.getBoundingClientRect();
        return [(event.clientX - bounds.left) * size.width / bounds.width, (event.clientY - bounds.top) * size.height / bounds.height];
    };
    function inspect([px, py]) {
        if (!view) return;
        if (view.strip && px > view.right + view.column) {
            const row = Math.floor((view.base - py) / view.step);
            const near = [0, 1, -1, 2, -2].map(d => view.bins.get(row + d)).find(Boolean);
            choose(index, false);
            if (near) show(px, py, t('market_listing', 'Listed now'), [[near.low === near.high ? gil(near.low) + ' ' + t('gil', 'gil') : gil(near.low) + '–' + gil(near.high) + ' ' + t('gil', 'gil'), 'tc-tip-price tc-stocked'],
                [count(near.n, 'listing') + ' · ' + count(near.u, 'unit')], ...(world(near.w) ? [[(near.n > 1 ? 'cheapest on ' : '') + world(near.w)]] : [])]);
            return;
        }
        let best, reach = 100;
        for (const sale of sales) {
            if (sale.p > view.limit || sale.p < view.least) continue;
            const d = (x(sale.t) - px) ** 2 + (y(sale.p) - py) ** 2;
            if (d < reach) { reach = d; best = sale; }
        }
        let near = -1, distance = Infinity;
        stops.forEach((stop, i) => {
            const tall = stop.marks[0].sale ? Math.abs(y(stop.marks[0].sale.p) - py) * .35 : 0;
            const d = Math.abs(x(stop.t) - px) + tall;
            if (d < distance) { distance = d; near = i; }
        });
        if (near < 0) return;
        choose(near, true, best && !stops[near].marks[0].sale ? {t:best.t, marks:[{side:best.side, sale:best}]} : stops[near]);
    }
    function zoomTo(a, b) {
        const [start, end] = domain(), from = Math.max(start, Math.min(a, b)), to = Math.min(end, Math.max(a, b));
        const own = parts.flatMap(p => p.sales || p.buckets).filter(s => s.t >= from && s.t <= to).length;
        // A view of one sale has nothing to read it against.
        if (own < 2) return;
        zoom = from <= start && to >= end ? null : [from, to];
        index = -1;
        draw();
    }
    const unzoom = () => { zoom = null; index = -1; draw(); };
    let drag, frame, last;
    plot.addEventListener('pointerdown', event => {
        if (event.button) return;
        const spot = local(event);
        inspect(spot);
        if (event.pointerType !== 'touch' && view && spot[0] <= view.right) drag = {x:spot[0], id:event.pointerId};
    }, options);
    plot.addEventListener('pointermove', event => {
        last = local(event);
        frame ??= requestAnimationFrame(() => {
            frame = undefined;
            if (signal?.aborted || !view) return;
            inspect(last);
            if (!drag || Math.abs(last[0] - drag.x) <= 5) return;
            if (!drag.moved) { drag.moved = true; try { plot.setPointerCapture(drag.id); } catch { /* Already released. */ } }
            const a = Math.max(LEFT, Math.min(drag.x, last[0])), b = Math.min(view.right, Math.max(drag.x, last[0]));
            for (const [key, value] of Object.entries({x:a, y:TOP, width:Math.max(0, b - a), height:view.bottom - TOP, visibility:'visible'})) view.select.setAttribute(key, value);
        });
    }, options);
    const release = event => {
        const moved = drag?.moved && view, from = drag?.x;
        drag = undefined;
        view?.select.setAttribute('visibility', 'hidden');
        if (!moved || event.type !== 'pointerup') return;
        const time = px => view.start + (px - LEFT - 6) / (view.right - LEFT - 12) * (view.end - view.start);
        zoomTo(time(from), time(Math.min(view.right, local(event)[0])));
    };
    plot.addEventListener('pointerup', release, options);
    plot.addEventListener('pointercancel', release, options);
    plot.addEventListener('pointerleave', event => { if (!drag && event.pointerType !== 'touch' && !plot.matches(':focus-visible')) choose(index, false); }, options);
    plot.addEventListener('dblclick', unzoom, options);
    plot.addEventListener('blur', () => choose(index, false), options);
    plot.addEventListener('keydown', event => {
        if (event.ctrlKey || event.metaKey || event.altKey) return;
        const keys = {ArrowLeft:index - 1, ArrowRight:index + 1, ArrowDown:index - 1, ArrowUp:index + 1,
            Home:0, End:stops.length - 1, PageUp:index + 10, PageDown:index - 10};
        if (Object.hasOwn(keys, event.key)) {
            event.preventDefault();
            if (stops.length) choose(Math.max(0, Math.min(stops.length - 1, keys[event.key])), true);
        } else if (['+', '=', '-'].includes(event.key) && stops.length) {
            event.preventDefault();
            const [a, b] = zoom || domain(), middle = stops[index].t, factor = event.key === '-' ? 2 : .5;
            zoomTo(middle - (middle - a) * factor, middle + (b - middle) * factor);
            let near = 0;
            stops.forEach((stop, i) => { if (Math.abs(stop.t - middle) < Math.abs(stops[near].t - middle)) near = i; });
            choose(near, true);
        } else if (event.key === 'Escape' && zoom) {
            event.preventDefault();
            unzoom();
        }
    }, options);
    reset.addEventListener('click', () => { unzoom(); plot.focus({preventScroll:true}); }, options);
    extra.addEventListener('click', () => { everything = !everything; draw(); }, options);

    // --- Your price -------------------------------------------------------------
    const bookRows = () => facts.book.map(([p, u, hq, w]) => ({p, u, hq, w})).filter(l => facts.world ? l.w === facts.world : true);
    let known = first.parts[0]?.sales || [];
    const busiest = () => known.filter(s => s.hq).length > known.length / 2 ? 1 : 0;
    const grade = () => only ?? (facts.hq ? memory.high ?? busiest() : null);
    // The month's sales, whichever period is on screen.
    async function month() {
        const covered = () => known.length && known[0].t <= now - 29 * DAY;
        if (covered() || !box.dataset.series) return;
        for (const days of [30, 7, 2]) {
            const from = Math.floor(now / 60) * 60 - days * DAY;
            const result = M.fromApi(await load(box.dataset.series + '&from=' + from + '&bucket=' + (days === 30 ? 6 * HOUR : HOUR)));
            if (!result.sales) continue;
            known = result.sales;
            memory.days = days;
            return;
        }
    }
    const setPrice = price => {
        memory.price = Math.max(1, Math.min(999_999_999, Math.round(price) || 1));
        placeAsk();
        answer();
    };
    function placeAsk() {
        if (!panel || !memory.price || !view) { handle.hidden = true; if (view) placeTags(); return; }
        const p = memory.price, off = p > view.high ? '↑ ' : p < view.low ? '↓ ' : '';
        handle.hidden = false;
        place(handle, y(p), off + short(p));
        placeTags(y(p));
        handle.setAttribute('aria-valuemin', String(Math.max(1, Math.round(view.low))));
        handle.setAttribute('aria-valuemax', String(Math.max(p, Math.round(view.high))));
        handle.setAttribute('aria-valuenow', String(p));
        handle.setAttribute('aria-valuetext', gil(p) + ' ' + t('gil', 'gil'));
        view.ask.setAttribute('d', 'M' + LEFT + ' ' + y(p) + 'H' + view.right + 'M' + (view.right + view.column) + ' ' + y(p) + 'H' + (size.width - 4));
        view.ask.setAttribute('visibility', off ? 'hidden' : 'visible');
        view.ask.classList.toggle('tc-quiet', !memory.used);
    }
    const nice = price => {
        const step = Math.max(1, 10 ** (Math.floor(Math.log10(Math.max(1, view.high))) - 2));
        return Math.max(1, Math.round(price / step) * step);
    };
    handle.addEventListener('pointerdown', event => {
        if (event.button) return;
        event.preventDefault();
        handle.focus({preventScroll:true});
        handle.setPointerCapture(event.pointerId);
        memory.used = true;
        const bounds = plot.getBoundingClientRect(), grip = event.clientY - bounds.top - y(memory.price);
        const move = e => setPrice(nice(view.price(Math.max(TOP, Math.min(view.base, e.clientY - plot.getBoundingClientRect().top - grip)))));
        const stop = () => { handle.removeEventListener('pointermove', move); };
        handle.addEventListener('pointermove', move, options);
        handle.addEventListener('pointerup', stop, {once:true, signal});
        handle.addEventListener('pointercancel', stop, {once:true, signal});
    }, options);
    handle.addEventListener('keydown', event => {
        if (event.ctrlKey || event.metaKey || event.altKey || !view) return;
        const step = nice((view.high - view.low) / 100), move = {ArrowUp:step, ArrowRight:step, ArrowDown:-step, ArrowLeft:-step, PageUp:step * 10, PageDown:-step * 10}[event.key];
        const to = event.key === 'Home' ? Math.max(1, view.low) : event.key === 'End' ? view.high : move && memory.price + move;
        if (!to) return;
        event.preventDefault();
        memory.used = true;
        setPrice(to);
    }, options);

    let fields, settled = false;
    function sources() {
        const high = grade(), list = [];
        // One per quality. An item without HQ only has the first.
        const [place, price] = facts.elsewhere?.find(row => row[2] === Number(high)) || [];
        if (place) list.push(['world', 'Buy on ' + place, price]);
        if (facts.vendor && !high) list.push(['npc', 'Buy from an NPC', facts.vendor]);
        if (mine.paid) list.push(['paid', 'What you last paid', mine.paid]);
        if (facts.recipes?.length) list.push(['craft', 'Craft it', memory.craft]);
        list.push(['own', 'My own cost', memory.cost]);
        return list;
    }
    function build() {
        if (!panel) return;
        const input = html('input', {type:'number', min:'1', max:'999999999', inputmode:'numeric', id:'tc-ask-price'});
        const cost = html('input', {type:'number', min:'0', max:'999999999', inputmode:'numeric', 'aria-label':'My own cost per unit', placeholder:'Cost each'});
        const basis = html('select', {id:'tc-ask-cost'});
        const facts_ = html('dl', {}), more = html('p', {class:'tc-ask-more'});
        const sides = html('span', {class:'tc-ask-quality', role:'group', 'aria-label':'Quality'});
        input.addEventListener('input', () => { memory.used = true; if (Number(input.value) >= 1) setPrice(Number(input.value)); }, options);
        cost.addEventListener('input', () => { memory.cost = cost.value === '' ? undefined : Number(cost.value); answer(); }, options);
        basis.addEventListener('change', () => { memory.basis = basis.value; if (basis.value === 'craft') craft(); answer(); }, options);
        if (facts.hq && only === null) for (const [text, high] of [[t('nq', 'NQ'), 0], [t('hq', 'HQ'), 1]]) {
            const pick = button(text, '');
            pick.addEventListener('click', () => { memory.high = high; memory.price = start(); placeAsk(); answer(); }, options);
            sides.append(pick);
        }
        fields = {input, cost, basis, list:facts_, more, sides};
        panel.replaceChildren(html('div', {class:'tc-ask-head'}, html('label', {for:'tc-ask-price'}, t('price', 'Your price')), input, sides,
            html('label', {for:'tc-ask-cost'}, 'Cost'), basis, cost), facts_, more);
        panel.classList.add('tc-ready');
    }
    const start = () => {
        const high = grade(), own = row => high === null || row.hq === high;
        return M.suggest(bookRows().filter(own), known.filter(own), now);
    };
    async function craft() {
        if (memory.craft || memory.crafting) return;
        memory.crafting = true;
        try {
            const {craftCost} = await import('./workspace-compare.js' + revision);
            memory.craft = await craftCost(facts);
        } catch { /* The panel says that the cost is unknown. */ }
        memory.crafting = false;
        if (!signal?.aborted) answer();
    }
    function answer() {
        if (!fields) return;
        const {input, cost, basis, list, more, sides} = fields, price = memory.price, high = grade();
        panel.toggleAttribute('data-empty', !price);
        if (!price && settled) { list.replaceChildren(html('div', {}, html('dt', {}, 'Your price'), html('dd', {}, 'Type a price to try it'))); return; }
        if (price && document.activeElement !== input) input.value = String(price);
        [...sides.children].forEach((pick, i) => pick.setAttribute('aria-pressed', String(high === i)));
        const from = sources();
        if (!from.some(s => s[0] === memory.basis)) memory.basis = undefined;
        const chosen = from.find(s => s[0] === memory.basis) || from.filter(s => s[2] && s[0] !== 'craft').sort((a, b) => a[2] - b[2])[0] || from.at(-1);
        basis.replaceChildren(...from.map(([key, text, amount]) => html('option', {value:key}, text + (amount && key !== 'own' ? ' · ' + short(amount) : ''))));
        basis.value = chosen[0];
        cost.hidden = chosen[0] !== 'own';
        if (!settled && !known.length) {
            list.replaceChildren(html('div', {}, html('dt', {}, 'Recent sales'), html('dd', {}, t('loading', 'Loading…'))));
            return;
        }
        const result = M.ask({price, book:bookRows(), sales:known, now, high, complete:!!known.length && known[0].t <= now - 29 * DAY});
        const kept_ = M.net(price), profit = Number.isFinite(chosen[2]) ? kept_ - chosen[2] : undefined;
        const span = result.days >= 1.5 ? 'last ' + Math.round(result.days) + ' days' : 'last ' + count(Math.max(1, Math.round(result.days * 24)), 'hour');
        const row = (name, value, note, tone) => html('div', {'data-tone':tone}, html('dt', {}, name), html('dd', {}, value), html('dd', {class:'tc-aside'}, note));
        const more_ = facts.listings > facts.book.length && price > facts.book.at(-1)[0] ? '+' : '';
        list.replaceChildren(
            row('Listed for less', count(result.ahead, 'unit') + more_, result.ahead ? 'sell before yours' : 'yours would be the cheapest'),
            row('Sold at this price or more', result.sales ? gil(result.reached) + ' of ' + count(result.sales, 'sale') : 'No sales', result.sales ? span : 'in the history shown'),
            facts.world ? row('Likely time to sell', result.wait === null ? result.why : M.wait(result.wait), result.wait === null ? (result.why === 'Not enough sales' ? 'to estimate a wait' : 'in the ' + span) : result.level + ' confidence')
                : row('Likely time to sell', t('choose_world', 'Pick a world'), 'to estimate a wait'),
            profit === undefined ? row('You receive', gil(kept_), 'each, after 5% tax' + (memory.crafting ? ' · pricing materials…' : chosen[0] === 'craft' ? ' · material cost unknown' : ''))
                : row(profit < 0 ? 'Loss after tax' : 'Profit after tax', (profit < 0 ? '−' : '') + gil(Math.abs(profit)), 'each · you receive ' + gil(kept_), profit < 0 ? 'bad' : 'good'));
        personal(more, price, high);
    }
    const newAlert = (price, high) => '/alerts?' + new URLSearchParams({tab:'new', item:facts.item, market:facts.market, price, ...(high ? {hq:1} : {})});
    function personal(more, price, high) {
        const out = [];
        if (facts.item) {
            const link = html('a', {href:newAlert(price, high)}, 'Alert me at ' + gil(price) + ' or less');
            out.push(link);
        }
        const alert = mine.alerts.find(a => a.p !== price);
        if (alert) {
            const move = button('Move alert from ' + gil(alert.p), 'tc-plot-tool');
            move.addEventListener('click', async () => {
                move.disabled = true;
                try {
                    const answer_ = await fetch('/api/v1/alerts/' + alert.id, {method:'PATCH', headers:{'Content-Type':'application/json'}, body:JSON.stringify({price_threshold:price})});
                    if (!answer_.ok) throw new Error(String(answer_.status));
                    alert.p = price;
                    kept.delete('/api/v1/alerts');
                    draw();
                    answer();
                } catch { move.disabled = false; move.textContent = 'Could not move the alert. Try again'; }
            }, options);
            out.push(move);
        }
        if (mine.listings.length) {
            const lowest = Math.min(...mine.listings.map(l => l.p));
            const under = bookRows().filter(l => l.p < lowest && mine.listings.some(m => m.hq === l.hq)).reduce((sum, l) => sum + l.u, 0);
            out.push(html('span', {class:'tc-own'}, 'You list ' + count(mine.listings.reduce((sum, l) => sum + l.u, 0), 'unit') + ' from ' + gil(lowest) + ', ' +
                (under ? 'undercut by ' + count(under, 'unit') : 'the cheapest') + '.'));
        }
        more.replaceChildren(...out);
    }
    async function position() {
        if (!facts.signed || !facts.item) return;
        const [stock, alerts, people] = await Promise.all(['/api/v1/user/retainer/listings', '/api/v1/alerts', '/api/v1/characters']
            .map(url => load(url).catch(() => null)));
        if (signal?.aborted) return;
        const places = new Set([facts.world, ...(facts.world ? [] : facts.book.map(l => l[3]))]);
        const listings = (stock?.retainers || []).flatMap(([, own]) => own.flatMap(([, rows]) => rows))
            .filter(l => l.item_id === facts.item && places.has(l.world_id)).map(l => ({p:l.price_per_unit, u:l.quantity, hq:l.hq ? 1 : 0, w:l.world_id}));
        const watching = (alerts || []).filter(a => a.enabled && a.trigger.type === 'below_threshold' && a.trigger.item_id === facts.item)
            .map(a => ({id:a.id, p:a.trigger.price_threshold}));
        const names = new Set((people || []).map(c => [c.first_name, c.last_name].filter(Boolean).join(' ') || c.name).filter(Boolean));
        let bought = [];
        if (names.size) {
            const rows = await load('/api/v1/listings/' + encodeURIComponent(facts.market) + '/' + facts.item).catch(() => null);
            bought = (rows?.sales || []).filter(s => names.has(s.buyer_name)).map(s => [Date.parse(s.sold_date + 'Z') / 1000, s.price_per_item])
                .sort((a, b) => b[0] - a[0]);
        }
        if (signal?.aborted) return;
        mine = {listings, alerts:watching, names:bought, paid:bought[0]?.[1]};
        if (listings.length || watching.length || bought.length) { draw(); answer(); }
    }

    // --- Periods. Prices for another window arrive in place; the address
    // follows, so a reload, a share and Classic all open the same one.
    const tabs = one('#market-history .tc-tabs', root);
    const url = (days, hq) => {
        // The server rounds the start the same way, so both share a cache entry.
        const from = Math.floor(Date.now() / 60_000) * 60 - days * DAY;
        const base = hq ? box.dataset.series.replace('hq=any', 'hq=' + hq) : box.dataset.series;
        return base + '&from=' + from + '&bucket=' + (days === 7 ? HOUR : days === 30 ? 6 * HOUR : days === 365 ? M.WEEK : DAY);
    };
    async function fetchPeriod(days) {
        const result = M.fromApi(await load(url(days)));
        return result.sales ? [result] : qualities(days, [result]);
    }
    // Medians of a mix of qualities describe neither. Ask for each.
    async function qualities(days, fallback) {
        if (!split()) return fallback;
        const both = await Promise.all(['nq', 'hq'].map(async hq => M.fromApi(await load(url(days, hq)))));
        return both.map((part, side) => ({...part, name:side ? t('hq', 'HQ') : t('nq', 'NQ'), side})).filter(p => (p.sales || p.buckets).length);
    }
    const target = event => {
        const link = event.target.closest?.('a[href]');
        if (!link || comparing || !box.dataset.series || !box.isConnected) return;
        const next = new URL(link.href).searchParams.get('period') || '';
        // Recent sales come with the page or not at all.
        return next || !first.period ? {link, period:next} : undefined;
    };
    let wanted = first.period;
    const warm = event => {
        const next = target(event);
        if (next?.period && !navigator.connection?.saveData) load(url(Number(next.period))).catch(() => {});
    };
    tabs?.addEventListener('pointerover', warm, options);
    tabs?.addEventListener('focusin', warm, options);
    tabs?.addEventListener('click', async event => {
        if (event.button || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
        const next = target(event);
        if (!next) return;
        event.preventDefault();
        event.stopPropagation();
        wanted = next.period;
        box.setAttribute('aria-busy', 'true');
        try {
            const result = next.period === first.period ? first.parts : await fetchPeriod(Number(next.period));
            if (!signal?.aborted && wanted === next.period) change(result, next);
        } catch {
            // Let the server explain an unavailable window.
            if (!signal?.aborted && wanted === next.period) location.assign(next.link.href);
        } finally { if (wanted === next.period) box.removeAttribute('aria-busy'); }
    }, options);
    function change(result, {link, period:next}) {
        // The server may have derived the visible period from Classic's
        // range or a comparison default. Links use that resolved period.
        const old = period;
        parts = result;
        period = next;
        zoom = null;
        everything = false;
        hidden.clear();
        index = -1;
        for (const other of all('a', tabs)) other.setAttribute('aria-current', String(other === link));
        const address = new URL(location.href);
        const end = Math.floor(Date.now() / 1000);
        setChartWindow(address, period, end);
        window.history.replaceState(window.history.state, '', address);
        const classic = one('.tc-tools .tc-mode');
        if (classic) {
            const url = new URL(classic.href);
            setChartWindow(url, period, end, address.searchParams.get('hq'));
            classic.href = url.href;
        }
        for (const other of all('a[href^="?"], a[href*="/item/"][href$="#listings"]')) {
            if (tabs.contains(other)) continue;
            const href = chartLinkHref(other.getAttribute('href'), address, facts.item, old, period, end);
            if (href !== undefined) other.setAttribute('href', href);
        }
        for (const field of all('#overview [name=period], .tc-basket-form [name=period]')) {
            field.value = field.defaultValue = period;
        }
        const compare = one('.tc-compare [name=period]', root);
        if (compare) compare.value = compare.defaultValue = period || '30';
        const live = one('#tc-watch');
        if (live) live.dataset.recent = String(!period);
        draw();
        stockOuts();
    }
    // The folded phone summary keeps showing the period in view.
    function preview(shown) {
        shown.forEach(s => {
            let shape = one(s.side ? '#tc-thumb-peer' : '#tc-thumb-primary', thumbs);
            if (!shape) { shape = node('g', {id:s.side ? 'tc-thumb-peer' : 'tc-thumb-primary', fill:'none', stroke:'currentColor'}); thumbs.append(shape); }
            if (!view) return;
            const points = s.line.length ? s.line : shown.some(o => o.line.length) ? [] : s.sales || s.buckets;
            shape.replaceChildren(...M.runs(points.map(b => ({...b, t0:b.t0 ?? b.t})), s.line.length ? s.width : Infinity, view.high, view.low).map(run => node('polyline', {
                points:run.map(b => ((x(b.t) - LEFT) / (view.right - LEFT) * 788 + 6).toFixed(1) + ',' + (9 + (y(b.p) - TOP) / (view.base - TOP) * 130).toFixed(1)).join(' '),
                'stroke-width':2, 'vector-effect':'non-scaling-stroke'})));
        });
    }
    async function stockOuts() {
        if (comparing || !facts.item || !view) return;
        const from = Math.floor(domain()[0] / 60) * 60, asked = period;
        try {
            const result = await load('/api/v1/floor_history/' + encodeURIComponent(facts.market) + '/' + facts.item + '?from=' + from + (quality ? '&hq=' + quality : ''));
            if (signal?.aborted || asked !== period) return;
            gaps = M.shortages((result.points || []).map(p => [typeof p.timestamp === 'number' ? p.timestamp : Date.parse(p.timestamp + (/Z|[+-]\d\d:/.test(p.timestamp) ? '' : 'Z')) / 1000, p.price ?? null]), now);
            if (gaps.length) draw();
        } catch { /* An extra. The chart stands without it. */ }
    }

    plot.setAttribute('role', 'slider');
    plot.setAttribute('tabindex', '0');
    plot.setAttribute('aria-label', 'Price history' + (comparing ? ' for ' + parts.map(p => p.name).join(' and ') : '') +
        '. Use the arrow keys to inspect, plus and minus to zoom.');
    const measure = () => {
        const {width, height} = plot.getBoundingClientRect();
        if (!width || width === size.width && height === size.height) return;
        size = {width, height};
        draw();
    };
    // The pricing window is independent of the plot dimensions. Start its
    // request before laying out the controls and drawing the first series.
    const recent = month().catch(() => {});
    build();
    memory.price ??= start();
    measure();
    answer();
    if (!parts[0]?.sales && !comparing && split()) {
        qualities(Number(period), parts).then(result => { if (!signal?.aborted && period === first.period && result.length) { first.parts = parts = result; draw(); } }).catch(() => {});
    }
    // The price beside a chart that came without individual sales.
    recent.then(() => {
        if (signal?.aborted) return;
        settled = true;
        if (!memory.used) memory.price = start() ?? memory.price;
        placeAsk();
        answer();
    });
    // The first draw establishes the visible range for floor history.
    stockOuts();
    const later = window.requestIdleCallback || (run => setTimeout(run, 200));
    later(() => { if (!signal?.aborted) position(); });
    if (window.ResizeObserver) {
        const observer = new ResizeObserver(() => { if (plot.isConnected) measure(); else observer.disconnect(); });
        observer.observe(plot);
        signal?.addEventListener('abort', () => observer.disconnect(), {once:true});
    }
    document.addEventListener('ultros:book', () => {
        if (!plot.isConnected) return;
        facts = readFacts();
        draw();
        answer();
    }, options);
    for (const [id, name] of [['#tc-travel', 'worlds'], ['#tc-sources', 'sources']]) {
        const tool = one(id, fold);
        if (!tool || tool.dataset.ready || comparing || (name === 'worlds' ? !(facts.worlds?.length > 1) : !(facts.recipes?.length || facts.vendor))) continue;
        tool.dataset.ready = 'true';
        tool.hidden = false;
        const open = () => {
            if (!tool.open || tool.dataset.loaded) return;
            tool.dataset.loaded = 'true';
            const place = one(':scope > div', tool);
            place.textContent = t('history_loading', 'Loading prices…');
            import('./workspace-compare.js' + revision).then(module => module[name]({place, facts:readFacts(), high:only ?? (facts.hq ? grade() : null), signal}))
                .catch(() => { if (!signal?.aborted) { delete tool.dataset.loaded; place.textContent = t('history_unavailable', 'These prices are unavailable. Close and open this to try again.'); } });
        };
        tool.addEventListener('toggle', open, options);
        open();
    }
}
