'use strict';
// What the item chart says about sales and listings, without a browser.
const {describe, it, before} = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs'), path = require('node:path');
let M;
const DAY = 86400, NOW = 1_797_811_200; // A Monday, midnight UTC.
const sale = (days, p, u = 1, hq = 0) => ({t:NOW - days * DAY, p, u, hq, w:1});
const many = (n, days, p) => Array.from({length:n}, (_, i) => sale(days * (1 - i / n), p + i % 7, 2));

before(async () => {
    const source = fs.readFileSync(path.join(__dirname, '../ultros/static/workspace-market.js'), 'utf8');
    M = await import('data:text/javascript,' + encodeURIComponent(source));
});

describe('item market analysis', () => {
    it('widens the bucket until most of them hold enough sales', () => {
        const pick = sales => M.chooseBucket(sales, sales[0].t, NOW);
        assert.equal(pick(many(2000, 30, 100)), DAY);
        const slow = pick(many(28, 28, 75_000));
        assert.ok(slow >= 3 * DAY, 'one sale a day needs days, not hours: ' + slow);
        const filled = M.bucketize(many(28, 28, 75_000), slow);
        assert.ok(filled.filter(b => b.n >= 3).length >= filled.length * .7);
        assert.ok(pick([sale(300, 5), sale(200, 6), sale(20, 5)]) >= 30 * DAY);
        assert.equal(M.chooseBucket([], 0, NOW), DAY);
    });

    it('starts weeks on Monday', () => {
        assert.equal(M.floorTo(NOW + 3 * DAY, 7 * DAY), NOW);
        assert.equal(M.floorTo(NOW - 1, DAY), NOW - DAY);
    });

    it('draws no trend from a few sales and never bends to a single one', () => {
        assert.deepEqual(M.trend(M.bucketize(many(7, 7, 10), DAY)), []);
        const buckets = M.bucketize([...many(30, 10, 100), sale(20, 9_000)], DAY);
        assert.ok(M.trend(buckets).length >= 3);
        assert.ok(M.trend(buckets).every(b => b.p < 200));
        const spiky = [100, 110, 900, 105, 95, 40].map((p, i) => ({t0:i, p, n:i === 2 ? 4 : 9}));
        assert.deepEqual(M.trend(spiky).map(b => b.p), [100, 110, 105, 95, 40]);
        const agreed = (a, b) => M.trend(spiky.map(s => s.p === 900 ? {...s, n:6, a, b} : s)).length;
        assert.equal(agreed(300, 1_900), 5, 'six sales from 300 to 1,900 settle nothing');
        assert.equal(agreed(850, 950), 6, 'six sales near 900 are a real rise');
    });

    it('breaks a line at long gaps and at prices off the scale', () => {
        const at = (n, p = 10) => ({t0:n * DAY, p, n:4});
        const parts = M.runs([at(1), at(2), at(4), at(8), at(9, 900), at(10)], DAY, 100);
        assert.deepEqual(parts.map(run => run.map(b => b.t0 / DAY)), [[1, 2, 4], [8], [10]]);
    });

    it('shades only neighbours with enough sales', () => {
        const run = [4, 5, 6, 2, 9, 9, 1, 4, 4, 4, 4].map((n, i) => ({t0:i * DAY, n}));
        assert.deepEqual(M.bands(run).map(b => b.length), [3, 4]);
    });

    it('leaves stray sales off the scale but keeps a real new level on it', () => {
        const prices = [...many(40, 20, 100).map(s => s.p), 5_000];
        const stray = M.scale({prices, listed:120});
        assert.equal(stray.above, 1);
        assert.ok(stray.high < 200);
        assert.equal(M.scale({prices, everything:true}).above, 0);
        const moved = M.scale({prices:[...prices, 390, 400, 410], points:[{n:3, p:400}]});
        assert.ok(moved.high >= 400 && moved.above >= 1);
        assert.equal(M.scale({prices:[]}), undefined);
        assert.equal(M.scale({prices:[], listed:50}).low, 0);
    });

    it('explains a jump with how many sales support it', () => {
        const old = many(28, 28, 75_000).map(s => ({...s, t:s.t - 6 * DAY}));
        const sales = [...old, sale(4, 290_000), sale(3, 288_000), sale(2, 291_000), sale(1, 290_000)];
        const points = M.trend(M.bucketize(sales, 2 * DAY));
        const [jump] = M.jumps(points);
        assert.equal(jump.since, 4);
        assert.equal(jump.level, 'low');
        const [event] = M.explain({points, sales, patches:[[jump.t - DAY, '7.4']], start:0, now:NOW});
        assert.match(event.text, /^Rose from 75,?\.?\d*K to 29\dK around .+\. 4 sales since, low confidence\. Patch 7\.4 arrived/);
        assert.deepEqual(M.jumps(M.trend(M.bucketize(many(60, 30, 100), DAY))), []);
    });

    it('says nothing of a fall that has since recovered', () => {
        const points = [140, 136, 140, 77, 80, 78, 145].map((p, i) => ({t0:NOW - (7 - i) * DAY, p, n:9}));
        assert.equal(M.jumps(points).some(j => j.ratio < 1), true);
        const told = M.explain({points, start:0, now:NOW}).filter(e => e.kind === 'jump');
        assert.ok(told.every(e => !e.text.startsWith('Fell')), JSON.stringify(told));
        assert.match(M.explain({points:points.slice(0, 6), start:0, now:NOW})[0].text, /^Fell from 140 to 78/);
    });

    it('calls a lone extreme sale an outlier, not a run of them', () => {
        const sales = many(30, 30, 100);
        sales.splice(10, 0, {...sales[10], p:9_000});
        assert.equal(M.outliers(sales).length, 1);
        sales.splice(11, 0, {...sales[10], p:9_100});
        assert.equal(M.outliers(sales).length, 0);
    });

    it('finds when nothing was listed', () => {
        const H = 3600;
        assert.deepEqual(M.shortages([[0, 5], [H, null], [2 * H, 6], [3 * H, null], [4 * H, null], [20 * H, 7], [30 * H, null]], 40 * H),
            [[3 * H, 20 * H], [30 * H, 40 * H]]);
    });

    it('weighs a price against the queue and the buyers who would pay it', () => {
        const sales = Array.from({length:30}, (_, i) => sale(i + .5, i % 2 ? 100 : 80, 2));
        const book = [{p:70, u:4, hq:0}, {p:95, u:2, hq:0}, {p:100, u:50, hq:0}];
        const tried = M.ask({price:90, book, sales, now:NOW});
        assert.equal(tried.ahead, 4);
        assert.equal(tried.reached, 15);
        // Two days for the four units ahead, then two days per willing buyer.
        assert.equal(tried.wait, 4);
        assert.equal(M.ask({price:500, book, sales, now:NOW}).wait, null);
        assert.equal(M.ask({price:90, book, sales:sales.slice(0, 5), now:NOW}).why, 'Not enough sales');
        assert.equal(M.ask({price:90, book, sales, now:NOW, high:1}).sales, 0);
        assert.equal(M.net(101), 95);
        assert.equal(M.wait(.01), 'under an hour');
        assert.equal(M.wait(3.2), 'about 3 days');
    });

    it('starts just under the cheapest listing unless that is far too dear', () => {
        const sales = many(20, 20, 100);
        assert.equal(M.suggest([{p:110}], sales, NOW), 109);
        assert.ok(M.suggest([{p:400}], sales, NOW) < 110);
        assert.equal(M.suggest([], [], NOW), undefined);
    });

    it('buys whole stacks without paying for ones it does not need', () => {
        const l = (p, u, w = 1) => ({p, u, w});
        assert.equal(M.shop([l(5, 10), l(6, 10), l(7, 99)], 20).total, 110);
        // Eleven units: the big cheap stack would cost more than a small one.
        assert.equal(M.shop([l(5, 10), l(6, 99), l(9, 1)], 11).total, 59);
        assert.equal(M.shop([l(1, 1), l(2, 50)], 50).total, 100);
        assert.equal(M.shop([l(5, 3)], 9).short, 6);
        // Far too large to solve exactly. Still whole, sensible stacks.
        const bulk = M.shop(Array.from({length:3000}, (_, i) => l(10 + i % 40, 99)), 100_000);
        const units = bulk.picked.reduce((sum, s) => sum + s.u, 0);
        assert.ok(units >= 100_000 && units < 100_099 && bulk.total / units < 17);
    });

    it('prices a craft from its materials and says when it became cheaper', () => {
        const days = [0, 1, 2, 3].map(n => n * DAY);
        const prices = new Map([[7, [{t0:0, p:50}, {t0:2 * DAY, p:10}]]]);
        const craft = M.crafting({yield:2, parts:[[7, 'Ore', 4, null], [8, 'Shard', 2, 3]]}, prices, days);
        assert.deepEqual(craft.map(c => c.p), [103, 103, 23, 23]);
        const buy = days.map(t => ({t, p:60}));
        assert.deepEqual(M.crossing(buy, craft), {craft:true, since:2 * DAY});
        assert.equal(M.crafting({yield:1, parts:[[9, 'Unknown', 1, null]]}, prices, days)[0].p, null);
    });

    it('reads sales and buckets from the page and from the API alike', () => {
        const page = M.unpack({sales:[[20, 5, 2, 1, 9], [10, 4, 1, 0, 9], [11, 0, 1, 0, 9]]});
        assert.deepEqual(page.sales.map(s => s.t), [10, 20]);
        const api = M.fromApi({bucket_seconds:DAY, raw:null, series:[{buckets:[{ts:'2026-12-20T00:00:00', sales:3, units:9, p25:1, p50:2, p75:3}, {ts:'2026-12-21T00:00:00', sales:0, units:0, p25:0, p50:0, p75:0}]}]});
        assert.equal(api.buckets.length, 1);
        assert.equal(api.buckets[0].p, 2);
        assert.deepEqual(M.unpack(null).sales, []);
        assert.equal(M.volume(undefined, api.buckets, 7 * DAY)[0].u, 9);
    });

    it('labels round prices and round times', () => {
        assert.deepEqual(M.ticks(0, 100, 4), [0, 25, 50, 75, 100]);
        assert.deepEqual(M.ticks(68_240, 291_100, 4), [100_000, 200_000]);
        const months = M.timeTicks(Date.UTC(2026, 0, 15) / 1000, Date.UTC(2026, 11, 15) / 1000, 6);
        assert.ok(months.length <= 6 && months.every(t => new Date(t * 1000).getUTCDate() === 1));
        assert.equal(M.short(68_825), '68.8K');
        assert.equal(M.ago(3 * DAY + 9), '3 days ago');
    });
});
