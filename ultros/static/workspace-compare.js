// Where to get an item: which world, how many stacks, or whether to make it.
// Loaded only when a reader opens one of these sections.
const revision = new URL(import.meta.url).search;
const [M, {html, load}] = await Promise.all([import('./workspace-market.js' + revision), import('./workspace-plot.js' + revision)]);
const {DAY, gil, short, count, day, ago} = M;
const i18n = () => globalThis.__ultrosI18n;
const loc = () => {
    const fn = i18n()?.locale;
    if (fn) return fn();
    const raw = ((typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en').trim().toLowerCase().replace(/_/g, '-');
    if (raw === 'zh-hans' || raw.startsWith('zh-cn') || raw === 'zh') return 'cn';
    if (raw === 'zh-hant' || raw.startsWith('zh-tw') || raw.startsWith('zh-hk') || raw.startsWith('zh-mo')) return 'tc';
    const base = raw.split('-')[0];
    return ['en', 'ja', 'de', 'fr', 'cn', 'ko', 'tc'].includes(base) ? base : 'en';
};
const t = (key, fallback, vars) => (i18n()?.t && i18n().locale?.() !== 'en') ? i18n().t(key, vars, fallback) : fallback;
const NS = 'http://www.w3.org/2000/svg';
const time = text => Date.parse(text + 'Z') / 1000;
const path = (name, d) => { const el = document.createElementNS(NS, 'path'); el.setAttribute('class', name); el.setAttribute('d', d); return el; };
function svg(width, height, label) {
    const el = document.createElementNS(NS, 'svg');
    el.setAttribute('viewBox', '0 0 ' + width + ' ' + height);
    el.setAttribute('role', 'img');
    el.setAttribute('aria-label', label);
    return el;
}
const since = (facts, days) => Math.floor(facts.now / 60) * 60 - days * DAY;
const grade = high => high === null ? 'any' : high ? 'hq' : 'nq';
/** Join neighbouring days and leave a gap where nothing sold for a week. */
function trace(points, x, y) {
    let d = '', last;
    for (const point of points) {
        if (point.p === null) { last = undefined; continue; }
        d += (last && point.t - last.t <= 7 * DAY ? 'L' : 'M') + x(point.t).toFixed(1) + ' ' + y(point.p).toFixed(1);
        last = point;
    }
    // A lone point is still a point.
    return d.replace(/M([\d. -]+)(?=M|$)/g, 'M$1h0');
}

// Match overview::world_href. The path selects the world for both renderers.
export function worldHref(search, world, item) {
    const query = new URLSearchParams(search);
    for (const key of ['world', 'market', 'page', 'against', 'worlds', 'compare-buy-from']) query.delete(key);
    query.set('view', 'listings');
    return '/item/' + encodeURIComponent(world) + '/' + item + '?' + query + '#listings';
}

export async function worlds({place, facts, high, signal}) {
    const region = encodeURIComponent(facts.region);
    const [book, history] = await Promise.all([load('/api/v1/listings/' + region + '/' + facts.item),
        load('/api/v1/price_series/' + region + '/' + facts.item + '?group=world&buckets_only=true&hq=' + grade(high) + '&from=' + since(facts, 30) + '&bucket=' + DAY).catch(() => ({series:[]}))]);
    if (signal?.aborted) return;
    // Someone after NQ can use HQ. Someone after HQ cannot use NQ.
    const listings = book.listings.map(([l]) => ({p:l.price_per_unit, u:l.quantity, hq:l.hq ? 1 : 0, w:l.world_id})).filter(l => l.p > 0 && l.u > 0 && (!high || l.hq));
    const seen = new Map((book.last_updated || []).map(w => [w.world_id, time(w.updated_at)]));
    const known = new Map(history.series.map(s => [Number(s.id), s.buckets.filter(b => b.p50 > 0).map(b => ({t:time(b.ts) + DAY / 2, p:b.p50, n:b.sales})).sort((a, b) => a.t - b.t)]));
    const rows = facts.worlds.map(([id, name, dc]) => {
        const own = listings.filter(l => l.w === id);
        return {id, name, dc, p:own.length ? Math.min(...own.map(l => l.p)) : null, units:own.reduce((sum, l) => sum + l.u, 0), points:known.get(id) || [], seen:seen.get(id)};
    });
    const home = rows.find(r => r.id === facts.world);
    rows.sort((a, b) => (a.p ?? Infinity) - (b.p ?? Infinity) || a.name.localeCompare(b.name));
    // Every small chart uses one scale. A freak price must not flatten them all.
    const usual = M.ordered(rows.flatMap(r => [...r.points.map(p => p.p), ...(r.p ? [r.p] : [])]));
    const top = usual.length ? Math.min(usual.at(-1), M.quantile(usual, .75) * 2.2) : 1;
    const start = facts.now - 30 * DAY, W = 200, H = 56;
    const card = row => {
        const x = t => 2 + (W - 4) * (t - start) / (30 * DAY), y = p => H - 3 - (H - 8) * Math.min(p, top) / top;
        const picture = svg(W, H, row.points.length ? row.name + ': sales over 30 days' : row.name + ': no sales in 30 days');
        picture.setAttribute('preserveAspectRatio', 'none');
        picture.append(path('tc-grid', 'M0 ' + (H - 3) + 'H' + W));
        if (row.p && row.p <= top) picture.append(path('tc-listed', 'M0 ' + y(row.p) + 'H' + W));
        picture.append(path('tc-line', trace(row.points.filter(p => p.p <= top), x, y)));
        const gap = home?.p && row.p ? (home.p - row.p) / home.p : null;
        const saving = row === home ? t('home_world', 'Your world') : !row.p ? 'None listed' : gap === null ? '' : gap > .005 ? 'Save ' + Math.round(gap * 100) + '%' : gap < -.005 ? Math.round(-gap * 100) + '% more' : 'Same price';
        const stale = row.seen && facts.now - row.seen > DAY;
        const href = worldHref(location.search, row.name, facts.item);
        return html('li', {'data-home':row === home ? 'true' : undefined, 'data-save':gap > .005 ? 'true' : undefined},
            html('div', {}, html('a', {href}, row.name), html('small', {}, row.dc)),
            html('div', {}, html('strong', {}, row.p ? short(row.p) : '—'), html('span', {class:'tc-save'}, saving)), picture,
            html('small', {'data-stale':stale ? 'true' : undefined}, (row.p ? count(row.units, 'unit') + ' · ' : '') + (row.seen ? 'checked ' + ago(facts.now - row.seen) : 'age unknown')));
    };
    const FEW = 12, grid = html('ul', {class:'tc-world-grid'}, ...rows.slice(0, FEW).map(card));
    if (home && rows.indexOf(home) >= FEW) grid.append(card(home));
    const all = html('button', {type:'button', class:'tc-plot-tool'}, loc() === 'en' ? 'Show all ' + rows.length + ' worlds' : t('show_more', 'Show more') + ' (' + gil(rows.length) + ')');
    all.addEventListener('click', () => { grid.replaceChildren(...rows.map(card)); all.remove(); }, {signal});
    const input = html('input', {type:'number', min:'1', max:'999999', inputmode:'numeric', id:'tc-need', value:'1'}), plan = html('div', {class:'tc-plan', role:'status'});
    const names = new Map(facts.worlds.map(([id, name]) => [id, name]));
    const buy = () => {
        const need = Math.max(1, Math.min(999_999, Math.floor(Number(input.value)) || 1)), best = M.shop(listings, need);
        if (!best.picked.length) { plan.textContent = 'Nothing is listed in ' + facts.region + '.'; return; }
        const stops = new Map();
        for (const l of best.picked) { const s = stops.get(l.w) || {n:0, u:0, total:0}; s.n++; s.u += l.u; s.total += l.p * l.u; stops.set(l.w, s); }
        const got = best.picked.reduce((sum, l) => sum + l.u, 0);
        const single = facts.worlds.map(([id]) => ({id, ...M.shop(listings.filter(l => l.w === id), need)})).filter(s => !s.short && s.picked.length).sort((a, b) => a.total - b.total)[0];
        const gilWord = t('gil', 'gil');
        plan.replaceChildren(html('p', {}, html('strong', {}, (best.short ? 'Only ' + gil(got) + ' listed: ' : 'Cheapest: ') + gil(best.total) + ' ' + gilWord),
            ' for ' + count(got, 'unit') + ', ' + gil(best.total / got) + ' each, on ' + count(stops.size, 'world') + (got > need ? '. Stacks sell whole, so you get ' + gil(got - need) + ' extra' : '') + '.'),
        html('ul', {}, ...[...stops].sort((a, b) => b[1].u - a[1].u).slice(0, 8).map(([id, s]) => html('li', {}, html('strong', {}, names.get(id) || 'Unknown world'), ': ' + count(s.n, 'stack') + ', ' + count(s.u, 'unit') + ', ' + gil(s.total) + ' ' + gilWord)),
            ...(stops.size > 8 ? [html('li', {}, 'and ' + count(stops.size - 8, 'more world'))] : [])),
        ...(single && stops.size > 1 ? [html('p', {}, 'One stop instead: ' + names.get(single.id) + ' for ' + gil(single.total) + ' ' + gilWord + ', ' + gil(single.total - best.total) + ' more.')] : []));
    };
    input.addEventListener('input', buy, {signal});
    buy();
    place.replaceChildren(html('div', {class:'tc-ask-head'}, html('label', {for:'tc-need'}, t('units', 'Units needed')), input), plan,
        html('p', {class:'tc-dim'}, 'Cheapest listing on each world, over 30 days of sales. Every chart shares one scale. Prices can change before you arrive.'), grid,
        ...(rows.length > FEW ? [all] : []));
}

const medians = result => (result.series[0]?.buckets || []).filter(b => b.p50 > 0).map(b => ({t0:time(b.ts), p:b.p50, n:b.sales})).sort((a, b) => a.t0 - b.t0);
const daily = (facts, id, hq) => load('/api/v1/price_series/' + encodeURIComponent(facts.market) + '/' + id + '?group=region&buckets_only=true&hq=' + hq +
    '&from=' + since(facts, 90) + '&bucket=' + DAY).then(medians);
async function recipes(facts) {
    const ids = [...new Set(facts.recipes.flatMap(r => r.parts.map(p => p[0])))];
    const prices = new Map(await Promise.all(ids.map(async id => [id, await daily(facts, id, 'any').catch(() => [])])));
    const first = M.floorTo(since(facts, 90), DAY), days = Array.from({length:91}, (_, i) => first + i * DAY);
    const made = facts.recipes.map(recipe => ({recipe, line:M.crafting(recipe, prices, days)}));
    made.sort((a, b) => (a.line.at(-1).p ?? Infinity) - (b.line.at(-1).p ?? Infinity));
    return {days, prices, best:made[0]};
}
export async function craftCost(facts) {
    const cost = (await recipes(facts)).best?.line.at(-1).p;
    return cost ? Math.round(cost) : undefined;
}

export async function sources({place, facts, high, signal}) {
    const [bought, made] = await Promise.all([daily(facts, facts.item, grade(high)), recipes(facts)]);
    if (signal?.aborted) return;
    const {days, best, prices} = made;
    const buy = M.crafting({yield:1, parts:[[0, '', 1, null]]}, new Map([[0, bought]]), days);
    const craft = best?.line || days.map(t => ({t, p:null}));
    const floor = Math.min(...facts.book.filter(l => high === null || l[2] === high).map(l => l[0]));
    const away = facts.elsewhere?.filter(row => high === null || row[2] === Number(high)).sort((a, b) => a[1] - b[1])[0];
    const today = [['Buy today', Number.isFinite(floor) ? floor : null, 'cheapest listing'], ['Buy on ' + away?.[0], away?.[1], 'cheapest world nearby'], ['Usual sale price', buy.at(-1).p, 'latest daily median'],
        ['Craft it', craft.at(-1).p, 'materials per unit'], ['NPC', high ? null : facts.vendor, 'fixed price']].filter(r => r[1]);
    const cheapest = today.filter(r => r[0] !== 'Usual sale price').sort((a, b) => a[1] - b[1])[0];
    const next = today.filter(r => r[0].startsWith('Buy')).sort((a, b) => a[1] - b[1])[0];
    const turn = M.crossing(buy, craft);
    const sentence = !cheapest ? 'Not enough recent prices to compare.' : cheapest[0] === 'Craft it' ? 'Crafting is cheapest: ' + short(cheapest[1]) + ' in materials' + (next ? ', against ' + short(next[1]) + ' to buy' : '') + '.'
        : cheapest[0] === 'NPC' ? 'An NPC is cheapest at ' + short(cheapest[1]) + '.'
        : cheapest[0] === 'Buy today' ? 'Buying here is cheapest at ' + short(cheapest[1]) + '.' : 'Buying on ' + away[0] + ' is cheapest at ' + short(cheapest[1]) + '.';
    const history = !turn ? '' : turn.since === null ? ' Over these 90 days, ' + (turn.craft ? 'materials always cost less than the item usually sold for.' : 'the item always sold for less than its materials.')
        : turn.craft ? ' Materials have cost less than the usual sale price since ' + day(turn.since) + '.' : ' The item has sold for less than its materials since ' + day(turn.since) + '.';
    const out = [html('p', {class:'tc-verdict'}, html('strong', {}, sentence), history),
        html('dl', {class:'tc-ways'}, ...today.map(row => html('div', {'data-best':row === cheapest ? 'true' : undefined}, html('dt', {}, row[0]), html('dd', {}, short(row[1])), html('dd', {class:'tc-aside'}, row[2]))))];
    const all = M.ordered([...buy, ...craft].filter(p => p.p !== null).map(p => p.p));
    if (all.length > 3) {
        const W = Math.max(280, Math.min(1100, place.clientWidth || 700)), H = 190, RIGHT = 54, FOOT = 20;
        const vendor = high ? null : facts.vendor, high_ = Math.max(Math.min(all.at(-1), M.quantile(all, .9) * 1.6), vendor && vendor < all.at(-1) * 1.5 ? vendor : 0) * 1.08;
        const x = t => 4 + (W - RIGHT - 8) * (t - days[0]) / (90 * DAY), y = p => H - FOOT - (H - FOOT - 8) * Math.min(p, high_) / high_;
        const text = (value, a, b, anchor) => { const el = document.createElementNS(NS, 'text'); el.textContent = value; el.setAttribute('x', a); el.setAttribute('y', b); el.setAttribute('text-anchor', anchor); return el; };
        const picture = svg(W, H, 'Usual sale price against material cost over 90 days. ' + sentence);
        picture.style.height = H + 'px';
        // Shade the days when making it was the cheaper way.
        let shade = '';
        days.forEach((t, i) => { if (buy[i].p !== null && craft[i].p !== null && craft[i].p < buy[i].p) shade += 'M' + x(t) + ' 8H' + Math.min(x(t + DAY), W - RIGHT) + 'V' + (H - FOOT) + 'H' + x(t) + 'Z'; });
        picture.append(path('tc-saving', shade));
        for (const n of M.ticks(0, high_, 3)) picture.append(path('tc-grid', 'M4 ' + y(n) + 'H' + (W - RIGHT)), text(short(n), W - RIGHT / 2, y(n) + 4, 'middle'));
        for (const t of M.timeTicks(days[0], days.at(-1), W > 600 ? 7 : 3)) if (x(t) > 24) picture.append(text(day(t), x(t), H - 5, 'middle'));
        if (vendor && vendor <= high_) picture.append(path('tc-listed', 'M4 ' + y(vendor) + 'H' + (W - RIGHT)));
        picture.append(path('tc-line', trace(buy, x, y)), path('tc-line tc-made', trace(craft, x, y)));
        const key = html('span', {class:'tc-key'}, html('span', {}, 'Usual sale price'), ...(best ? [html('span', {class:'tc-alt'}, 'Materials')] : []),
            ...(vendor ? [html('span', {class:'tc-stocked'}, 'NPC')] : []), ...(shade ? [html('span', {class:'tc-range tc-saved'}, 'Crafting costs less')] : []));
        out.push(html('div', {class:'tc-axis'}, key), picture);
    }
    if (best) {
        const at = facts.now, rows = best.recipe.parts.map(([id, name, quantity, vendor]) => {
            const last = prices.get(id)?.at(-1), market = last && at - last.t0 <= 15 * DAY ? last.p : null;
            const npc = vendor && (!market || vendor <= market), unit = npc ? vendor : market;
            return html('tr', {}, html('td', {}, html('a', {href:location.pathname.replace(/\d+$/, id) + location.search.replace(/([?&])(period|against|hq|page|view)=[^&]*/g, '$1')}, name)), html('td', {}, gil(quantity)),
                html('td', {}, unit ? gil(unit) + (npc ? ' (NPC)' : '') : t('history_no_listings', 'No recent sales')), html('td', {}, unit ? gil(unit * quantity) : '—'));
        });
        out.push(html('details', {class:'tc-materials'}, html('summary', {}, 'Materials' + (best.recipe.yield > 1 ? ' for ' + gil(best.recipe.yield) : '')),
            html('table', {}, html('thead', {}, html('tr', {}, ...[t('item', 'Material'), t('qty', 'Needed'), t('unit_price', 'Usual price'), t('total', 'Total')].map(h => html('th', {scope:'col'}, h)))), html('tbody', {}, ...rows))),
        html('p', {class:'tc-dim'}, 'Materials at their usual sale price or an NPC’s, whichever is lower. Your time and crafting level are not counted.'));
    }
    place.replaceChildren(...out);
}
