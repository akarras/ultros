// What an item's sales and listings say, without drawing any of it. Times are
// Unix seconds. A sale is {t, p, u, hq, w}: time, unit price, units, 0|1, world.
export const HOUR = 3600, DAY = 86400, WEEK = 7 * DAY;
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
const bcp = () => i18n()?.bcp47?.() || (loc() === 'cn' ? 'zh-Hans' : loc() === 'tc' ? 'zh-Hant' : loc());
const _nf = new Map();
const fmtNum = (n, opts) => {
    if (i18n()?.fmtNum) return i18n().fmtNum(n, opts);
    const tag = bcp(), k = opts ? tag + '|' + JSON.stringify(opts) : tag;
    let f = _nf.get(k);
    if (!f) { if (_nf.size > 16) _nf.clear(); _nf.set(k, f = new Intl.NumberFormat(tag, opts)); }
    return f.format(n);
};
const _df = new Map();
const fmtDate = (d, opts) => {
    if (i18n()?.fmtDate) return i18n().fmtDate(d, opts);
    const v = d instanceof Date ? d : new Date(d);
    if (Number.isNaN(v.getTime())) return '';
    const tag = bcp(), k = opts ? tag + '|' + JSON.stringify(opts) : tag;
    let f = _df.get(k);
    if (!f) { if (_df.size > 16) _df.clear(); _df.set(k, f = new Intl.DateTimeFormat(tag, opts)); }
    return f.format(v);
};
const _rtf = new Map();
const relTime = (value, unit) => {
    const tag = bcp();
    let f = _rtf.get(tag);
    if (!f) { if (_rtf.size > 8) _rtf.clear(); _rtf.set(tag, f = new Intl.RelativeTimeFormat(tag, {numeric:'auto'})); }
    return f.format(value, unit);
};
const t = (key, fallback, vars) => (i18n()?.t && i18n().locale?.() !== 'en') ? i18n().t(key, vars, fallback) : fallback;
const COMPACT_OPTS = {notation:'compact', maximumSignificantDigits:3};
export const gil = n => fmtNum(Math.round(n));
/** Three figures, for places where a price is compared, not paid. */
export const short = n => n < 10_000 ? gil(n) : fmtNum(n, COMPACT_OPTS);
export const count = (n, one, many = one + 's') => fmtNum(n) + ' ' + (loc() !== 'en' && one === 'unit' ? t('units', n === 1 ? one : many) : (n === 1 ? one : many));
export const when = (ts, options) => fmtDate(ts * 1000, {timeZone:'UTC', hourCycle:'h23', ...options});
export const day = ts => when(ts, {month:'short', day:'numeric'});
export const stamp = ts => day(ts) + ', ' + when(ts, {hour:'2-digit', minute:'2-digit'});
export function ago(seconds) {
    if (loc() !== 'en' && typeof Intl.RelativeTimeFormat === 'function') {
        if (seconds < 60) return relTime(0, 'second');
        const [n, unit] = seconds < HOUR ? [seconds / 60, 'minute'] : seconds < DAY ? [seconds / HOUR, 'hour'] : [seconds / DAY, 'day'];
        return relTime(-Math.floor(n), unit);
    }
    if (seconds < 60) return 'just now';
    const [n, unit] = seconds < HOUR ? [seconds / 60, 'minute'] : seconds < DAY ? [seconds / HOUR, 'hour'] : [seconds / DAY, 'day'];
    return count(Math.floor(n), unit) + ' ago';
}
export function quantile(sorted, part) {
    return sorted[Math.round((sorted.length - 1) * part)];
}
export const ordered = values => [...values].sort((a, b) => a - b);

/** Round values covering low..high, about `most` of them. */
export function ticks(low, high, most = 4) {
    if (!(high > low)) return [low];
    const rough = (high - low) / most, power = 10 ** Math.floor(Math.log10(rough));
    const step = Math.max(1, [1, 2, 2.5, 5, 10].map(n => n * power).find(n => n >= rough * .999));
    const marks = [];
    for (let n = Math.ceil(low / step); n * step <= high + step * 1e-6; n++) marks.push(n * step);
    return marks;
}
const STEPS = [900, 1800, HOUR, 2*HOUR, 3*HOUR, 6*HOUR, 12*HOUR, DAY, 2*DAY, 4*DAY, WEEK, 2*WEEK];
/** Times on round UTC hours, days or months, no more than `most`. */
export function timeTicks(start, end, most) {
    const span = end - start, marks = [];
    if (span <= 0) return [start];
    const step = STEPS.find(s => span / s <= most);
    if (step) {
        for (let t = Math.ceil(start / step) * step; t <= end; t += step) marks.push(t);
        return marks;
    }
    const months = [1, 2, 3, 6, 12, 24].find(n => span / (n * 30.4 * DAY) <= most) || 60;
    const date = new Date(start * 1000);
    let index = Math.ceil((date.getUTCFullYear() * 12 + date.getUTCMonth()) / months) * months;
    for (;; index += months) {
        const t = Date.UTC(Math.floor(index / 12), index % 12, 1) / 1000;
        if (t > end) return marks;
        if (t >= start) marks.push(t);
    }
}

// --- History ---------------------------------------------------------------

/** One market's history as the page sends it. */
export function unpack(history) {
    if (history?.sales) {
        return {sales:history.sales.map(([t, p, u, hq, w]) => ({t, p, u, hq, w})).filter(s => s.p > 0).sort((a, b) => a.t - b.t)};
    }
    if (!history?.buckets) return {sales:[]};
    return {width:history.bucket, buckets:history.buckets.filter(b => b[1] > 0 && b[4] > 0).map(([t, n, u, a, p, b]) => {
        const band = a > 0 && a <= p && p <= b;
        return {t0:t, t1:t + history.bucket, t:t + history.bucket / 2, n, u, a:band ? a : p, p, b:band ? b : p};
    }).sort((a, b) => a.t - b.t)};
}
/** The same shape from the public price history. */
export function fromApi(result) {
    const time = text => Date.parse(text + 'Z') / 1000;
    if (result.raw) return unpack({sales:result.raw.map(s => [time(s.sold_date), s.price_per_item, s.quantity, s.hq ? 1 : 0, s.world_id])});
    return unpack({bucket:result.bucket_seconds, buckets:(result.series[0]?.buckets || []).map(b => [time(b.ts), b.sales, b.units, b.p25, b.p50, b.p75])});
}

// Weeks start on Monday. The epoch was a Thursday.
const offset = width => width % WEEK ? 0 : 4 * DAY;
export const floorTo = (t, width) => Math.floor((t - offset(width)) / width) * width + offset(width);
export function bucketize(sales, width) {
    const groups = new Map();
    for (const sale of sales) {
        const start = floorTo(sale.t, width);
        if (groups.has(start)) groups.get(start).push(sale); else groups.set(start, [sale]);
    }
    return [...groups].map(([t0, own]) => {
        const prices = ordered(own.map(s => s.p));
        return {t0, t1:t0 + width, t:own.reduce((sum, s) => sum + s.t, 0) / own.length, n:own.length,
            u:own.reduce((sum, s) => sum + s.u, 0), a:quantile(prices, .25), p:quantile(prices, .5), b:quantile(prices, .75),
            low:prices[0], high:prices.at(-1)};
    }).sort((a, b) => a.t0 - b.t0);
}

const LADDER = [900, 1800, HOUR, 3*HOUR, 6*HOUR, 12*HOUR, DAY, 2*DAY, 3*DAY, WEEK, 2*WEEK, 30*DAY];
const MOST = 45, ENOUGH = 8;
/** The finest bucket most of whose slots hold enough sales for a median. */
export function chooseBucket(sales, start, end) {
    const inside = sales.filter(s => s.t >= start && s.t <= end);
    if (!inside.length) return DAY;
    const from = inside[0].t, span = Math.max(1, end - from);
    const fits = LADDER.filter(width => span / width <= MOST);
    // Fewer than five buckets have no direction to show.
    const useful = fits.filter(width => span / width >= 5);
    for (const enough of [ENOUGH, 5, 3]) {
        const good = useful.find(width => {
            const slots = Math.floor((floorTo(end, width) - floorTo(from, width)) / width) + 1;
            return bucketize(inside, width).filter(b => b.n >= enough).length / slots >= .7;
        });
        if (good) return good;
    }
    return useful.at(-1) || fits[0] || LADDER.at(-1);
}

/** A trend needs several times with more than one sale. Otherwise the sales
 *  speak for themselves. A lone sale never bends the line. */
export function trend(buckets) {
    if (!buckets.length) return [];
    const total = buckets.reduce((sum, b) => sum + b.n, 0);
    // Beside busy neighbours, two or three sales prove little.
    const least = Math.max(2, Math.min(3, quantile(ordered(buckets.map(b => b.n)), .5) / 3));
    const busy = buckets.filter(b => b.n >= least);
    // A few odd sales between ordinary ones are a spike, not a direction. Nor
    // are more of them, when they disagree with each other too.
    const points = busy.filter((b, i) => {
        const near = [busy[i - 1], busy[i + 1]].filter(Boolean);
        return b.n >= 5 && !(b.b > b.a * 3) || near.length < 2 || !(near.every(o => b.p >= o.p * 2) || near.every(o => b.p * 2 <= o.p));
    });
    return total >= 8 && points.length >= 3 ? points : [];
}
/** Split where nothing dependable sold for a while, or a price is off scale. */
export function runs(points, width, high = Infinity, low = -Infinity) {
    const parts = [];
    let last;
    for (const point of points) {
        if (point.p > high || point.p < low) { last = undefined; continue; }
        if (last && point.t0 - last.t0 <= 2 * width) parts.at(-1).push(point); else parts.push([point]);
        last = point;
    }
    return parts;
}
/** Neighbours that each have enough sales for quartiles to mean something. */
export function bands(run) {
    const parts = [[]];
    for (const point of run) if (point.n >= 4) parts.at(-1).push(point); else parts.push([]);
    return parts.filter(part => part.length >= 3);
}

/** The prices worth drawing. Lines stay on the scale; stray sales need not. */
export function scale({prices, points = [], listed, everything}) {
    const sorted = ordered(prices);
    if (!sorted.length) return listed ? {low:0, high:listed * 1.6, above:0, below:0, limit:Infinity, floor:0} : undefined;
    let low = sorted[0], high = sorted.at(-1);
    if (!everything && sorted.length >= 8) {
        const a = quantile(sorted, .25), middle = quantile(sorted, .5), b = quantile(sorted, .75);
        const reach = 2 * Math.max(b - a, middle * .08, 1);
        high = sorted.findLast(p => p <= b + reach);
        low = sorted.find(p => p >= a - reach);
        // Several sales at a new price are news, not noise.
        for (const point of points) if (point.n >= 3 && point.p <= middle * 6) {
            high = Math.max(high, point.p);
            low = Math.min(low, point.p);
        }
    }
    const limit = high, floor = low;
    const above = sorted.filter(p => p > high).length, below = sorted.filter(p => p < low).length;
    if (listed && listed <= high * 4) { high = Math.max(high, listed); low = Math.min(low, listed); }
    const pad = Math.max((high - low) * .08, high * .02, 1);
    // A scale that nearly reaches zero should. Then heights compare honestly.
    return {low:low - pad < high * .35 ? 0 : low - pad, high:high + pad, above, below, limit, floor};
}

export function volume(sales, buckets, width) {
    if (sales) return bucketize(sales, width).map(({t0, t1, u, n}) => ({t0, t1, u, n}));
    const groups = new Map();
    for (const b of buckets) {
        const t0 = floorTo(b.t0, width), kept = groups.get(t0) || {t0, t1:t0 + width, u:0, n:0};
        kept.u += b.u;
        kept.n += b.n;
        groups.set(t0, kept);
    }
    return [...groups.values()].sort((a, b) => a.t0 - b.t0);
}
export const volumeWidth = span => span > 120 * DAY ? WEEK : span > 4 * DAY ? DAY : span > DAY ? 6 * HOUR : HOUR;

// --- What happened ----------------------------------------------------------

export const sureness = n => n < 8 ? 'low' : n < 20 ? 'medium' : 'high';
/** The middle price of several buckets, each counting for its sales. */
function pooled(points) {
    const sorted = [...points].sort((a, b) => a.p - b.p), half = points.reduce((sum, p) => sum + p.n, 0) / 2;
    let sum = 0;
    return sorted.find(p => (sum += p.n) >= half).p;
}
/** Lasting changes of price, newest first. One odd bucket is not a change. */
export function jumps(points) {
    const found = [];
    for (let i = 1; i < points.length; i++) {
        const before = pooled(points.slice(Math.max(0, i - 3), i));
        const level = pooled(points.slice(i, i + 3));
        const ratio = level / before, own = points[i].p / before;
        const moved = r => r >= 1.5 || r <= .67;
        if (!moved(ratio) || !moved(own) || (ratio > 1) !== (own > 1)) continue;
        const last = found.at(-1);
        // A climb over several buckets is one move.
        if (last && i - last.i <= 3 && (last.ratio > 1) === (ratio > 1)) continue;
        const since = points.slice(i).reduce((sum, p) => sum + p.n, 0);
        found.push({i, t:points[i].t0, before, after:level, ratio, since, level:sureness(since)});
    }
    return found.reverse();
}
/** The latest sales, when all of them sit well away from the usual price but
 *  are too few to have moved it. */
export function departure(sales, points) {
    if (points.length < 3 || sales.length < 12) return undefined;
    const usual = pooled(points.slice(-4)), far = p => p >= usual * 1.5 ? 1 : p <= usual * .67 ? -1 : 0;
    const way = far(sales.at(-1).p);
    let from = sales.length;
    while (from && way && far(sales[from - 1].p) === way) from--;
    const run = sales.slice(from);
    if (run.length < 2 || run.length > sales.length / 3) return undefined;
    return {t:run[0].t, n:run.length, p:quantile(ordered(run.map(s => s.p)), .5), usual, ratio:way, level:sureness(run.length)};
}
/** Sales far beyond the rest. Often a gil transfer or a typing slip. */
export function outliers(sales) {
    if (sales.length < 12) return [];
    const sorted = ordered(sales.map(s => s.p));
    const middle = quantile(sorted, .5), spread = quantile(sorted, .75) - quantile(sorted, .25);
    const fence = Math.max(quantile(sorted, .75) + 6 * spread, middle * 4);
    // A run of high sales is a new price, not a mistake.
    return sales.filter((s, i) => s.p > fence &&
        ![sales[i - 1], sales[i + 1]].some(near => near && near.p > middle * 2));
}
/** Times nothing was listed, from the history of the cheapest listing. */
export function shortages(points, now, least = 6 * HOUR) {
    const spans = [];
    let from;
    for (const [t, price] of points) {
        if (price === null) from ??= t;
        else if (from !== undefined) { spans.push([from, t]); from = undefined; }
    }
    if (from !== undefined) spans.push([from, now]);
    return spans.filter(([a, b]) => b - a >= least);
}
export function explain({points, patches = [], sales = [], gaps = [], start, now, label = ''}) {
    const events = [], late = departure(sales, points), end = points.at(-1)?.p;
    // A price already back where it was has not changed.
    const lasting = jump => jump.ratio > 1 ? end > jump.before * 1.1 : end < jump.before * .9;
    const found = late ? [{t:late.t, before:late.usual, after:late.p, ratio:late.ratio > 0 ? 2 : .5, since:late.n, level:late.level}] : jumps(points).filter(lasting).slice(0, 1);
    for (const jump of found) {
        const patch = patches.find(([t]) => jump.t >= t - DAY && jump.t <= t + 8 * DAY);
        const dry = gaps.find(([a, b]) => b >= jump.t - 3 * DAY && a <= jump.t + DAY);
        const cause = patch ? ' Patch ' + patch[1] + ' arrived ' + day(patch[0]) + '.' : dry ? ' Nothing was listed from ' + day(dry[0]) + '.' : '';
        events.push({kind:'jump', t:jump.t, text:(label ? label + (jump.ratio > 1 ? ' rose' : ' fell') : jump.ratio > 1 ? 'Rose' : 'Fell') +
            ' from ' + short(jump.before) + ' to ' + short(jump.after) + ' around ' + day(jump.t) + '. ' + count(jump.since, 'sale') + ' since, ' + jump.level + ' confidence.' + cause});
    }
    for (const [a, b] of gaps.filter(([, b]) => b >= start).slice(-1)) {
        events.push({kind:'dry', t:Math.max(a, start), text:b >= now ? 'Nothing listed since ' + day(a) + '.' : 'Nothing listed ' + day(a) + (day(a) === day(b) ? '' : '–' + day(b)) + '.'});
    }
    const odd = outliers(sales);
    if (odd.length) {
        const top = odd.reduce((a, b) => b.p > a.p ? b : a);
        events.push({kind:'odd', t:top.t, text:odd.length === 1 ? 'One likely ' + (label && label + ' ') + 'outlier: ' + short(top.p) + ' on ' + day(top.t) + '.'
            : gil(odd.length) + ' likely ' + (label && label + ' ') + 'outliers, up to ' + short(top.p) + '.'});
    }
    return events;
}

// --- Your price ---------------------------------------------------------------

export const net = (price, tax = 5) => Math.floor(price * (100 - tax) / 100);
/** What asking this much would mean, from the last 30 days of sales. */
export function ask({price, book, sales, now, complete = true, high = null}) {
    const own = sales.filter(s => s.t >= now - 30 * DAY && (high === null || s.hq === high));
    const ahead = book.filter(l => l.p < price && (high === null || l.hq === high)).reduce((sum, l) => sum + l.u, 0);
    // A list that stops at so many sales covers less time than a month.
    const days = complete ? 30 : Math.max(.04, (now - Math.min(now, ...own.map(s => s.t))) / DAY);
    const reached = own.filter(s => s.p >= price);
    const result = {ahead, sales:own.length, days, reached:reached.length, wait:null, why:''};
    if (own.length < 10) result.why = 'Not enough sales';
    else if (reached.length < 2) result.why = reached.length ? 'Sold this high only once' : 'Nobody paid this much';
    else {
        const units = own.reduce((sum, s) => sum + s.u, 0);
        result.wait = days / reached.length + ahead / (units / days);
        result.level = sureness(reached.length);
    }
    return result;
}
export function wait(days) {
    if (days < 1 / 24) return 'under an hour';
    if (days < 1) return 'about ' + count(Math.max(1, Math.round(days * 24)), 'hour');
    if (days < 14) return 'about ' + count(Math.round(days), 'day');
    return days < 60 ? 'about ' + count(Math.round(days / 7), 'week') : 'over two months';
}
/** A sensible place to start: just under the cheapest, unless that is dear. */
export function suggest(book, sales, now) {
    const recent = ordered(sales.filter(s => s.t >= now - 30 * DAY).slice(-40).map(s => s.p));
    const usual = recent.length ? quantile(recent, .5) : sales.at(-1)?.p;
    const cheapest = book.length ? Math.min(...book.map(l => l.p)) : undefined;
    if (cheapest && (!usual || cheapest <= usual * 1.3)) return Math.max(1, cheapest - 1);
    return usual || cheapest;
}

// --- Where to get it -----------------------------------------------------------

/** The cheapest way to buy `need` units, whole stacks only. Exact until the
 *  order is very large, then the best of many near-greedy mixes. */
export function shop(listings, need) {
    const rows = listings.filter(l => l.p > 0 && l.u > 0).sort((a, b) => a.p - b.p || a.u - b.u);
    const cost = picked => picked.reduce((sum, l) => sum + l.p * l.u, 0);
    const stock = rows.reduce((sum, l) => sum + l.u, 0);
    if (stock < need) return {short:need - stock, picked:rows, total:cost(rows)};
    let picked;
    if (rows.length * need <= 5_000_000) {
        // best[n] is the least gil that brings home at least n units.
        const best = new Float64Array(need + 1).fill(Infinity), used = new Uint8Array(rows.length * (need + 1));
        best[0] = 0;
        rows.forEach((l, i) => {
            for (let n = need; n > 0; n--) {
                const total = best[Math.max(0, n - l.u)] + l.p * l.u;
                if (total < best[n]) { best[n] = total; used[i * (need + 1) + n] = 1; }
            }
        });
        picked = [];
        for (let i = rows.length - 1, n = need; i >= 0 && n > 0; i--) {
            if (used[i * (need + 1) + n]) { picked.unshift(rows[i]); n = Math.max(0, n - rows[i].u); }
        }
    } else {
        let have = 0, total = 0, least = Infinity;
        for (let k = 0; k < rows.length && have < need; k++) {
            let last;
            for (let i = k; i < rows.length; i++) if (rows[i].u >= need - have && (!last || rows[i].p * rows[i].u < last.p * last.u)) last = rows[i];
            if (last && total + last.p * last.u < least) { least = total + last.p * last.u; picked = [...rows.slice(0, k), last]; }
            have += rows[k].u;
            total += rows[k].p * rows[k].u;
            if (have >= need && total < least) picked = rows.slice(0, k + 1);
        }
    }
    return {short:0, picked, total:cost(picked)};
}

/** Material cost per day, carrying a price forward for up to two weeks. */
export function crafting(recipe, prices, days) {
    const series = recipe.parts.map(([id, , quantity, vendor]) => {
        const known = prices.get(id) || [];
        let next = 0, last;
        return days.map(t => {
            while (next < known.length && known[next].t0 <= t) last = known[next++];
            const market = last && t - last.t0 <= 14 * DAY ? last.p : Infinity;
            const unit = Math.min(vendor || Infinity, market);
            return Number.isFinite(unit) ? unit * quantity : null;
        });
    });
    return days.map((t, i) => {
        const costs = series.map(part => part[i]);
        return {t, p:costs.includes(null) || !costs.length ? null : costs.reduce((a, b) => a + b, 0) / recipe.yield};
    });
}
/** When the cheaper of two sources last changed hands. */
export function crossing(buy, craft) {
    const cheaper = i => buy[i].p === null || craft[i].p === null ? undefined : craft[i].p < buy[i].p;
    let last = buy.length - 1;
    while (last >= 0 && cheaper(last) === undefined) last--;
    if (last < 0) return undefined;
    const now = cheaper(last);
    for (let i = last; i >= 0; i--) {
        const then = cheaper(i);
        if (then !== undefined && then !== now) return {craft:now, since:buy[i + 1].t};
    }
    return {craft:now, since:null};
}
