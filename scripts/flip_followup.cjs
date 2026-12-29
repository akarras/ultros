// Snapshot both top tens from a single candidate set, then check the same
// routes later. Never send the snapshot to the site or store buyer identities.
'use strict';
const fs = require('node:fs');
const zlib = require('node:zlib');

function picks(pack) {
    const column = key => pack.cols.find(c => c.key === key);
    const read = (coded, i) => coded.d[coded.i?.[i] ?? 0];
    const rows = pack.item.map((id, i) => ({
        id, hq:read(pack.quality, i) === 'hq', source:read(column('source').text, i),
        cost:column('cost').n[i], safe:column('safe').n[i],
        best:column('best').n?.[i] ?? null, profit_per_day:column('profit_per_day').n[i],
    }));
    const daily = [...rows].sort((a,b) => b.profit_per_day-a.profit_per_day || a.id-b.id || a.hq-b.hq);
    return {best:rows.slice(0,10), profit_per_day:daily.slice(0,10)};
}

function check(trade, since, source, home) {
    const available = source.listings.some(([l]) => l.hq === trade.hq && l.quantity > 0 && l.price_per_unit <= trade.cost);
    const sales = home.sales.filter(s => s.hq === trade.hq && Date.parse(s.sold_date+'Z') > since);
    const supported = sales.some(s => s.price_per_item >= trade.safe);
    const profitable = sales.some(s => Math.floor(s.price_per_item * 95 / 100) > trade.cost);
    return {available, supported, profitable};
}

async function main([mode, file, world]) {
    if (!file || !['capture','check'].includes(mode) || mode === 'capture' && !world) {
        throw Error('Usage: BASE_URL=http://127.0.0.1:8080 node scripts/flip_followup.cjs capture snapshot.json Gilgamesh | check snapshot.json');
    }
    const base = process.env.BASE_URL || 'http://127.0.0.1:8080';
    const get = async path => {
        const res = await fetch(new URL(path,base),{headers:{Cookie:'TOPCOAT=1'},signal:AbortSignal.timeout(30000)});
        if (!res.ok) throw Error(path + ' returned ' + res.status);
        return res.json();
    };
    if (mode === 'capture') {
        const params = new URLSearchParams({world,lang:'en',scan:'all',rank:'best',roi:'30','min-buy':'5000',
            'last-sold':'1d',metrics:'best,cost,safe,source,profit_per_day'});
        const pack = await get('/market-beta/flip-finder/board?' + params);
        if (pack.rank !== 'best' || !pack.item.length) throw Error('No ranked trades');
        const groups = picks(pack);
        fs.writeFileSync(file, JSON.stringify({world, since:Date.now(), groups}, null, 2), {flag:'wx'});
        console.log('Candidates', pack.item.length, 'evaluation board bytes gzip', zlib.gzipSync(JSON.stringify(pack)).length);
        return;
    }
    const snapshot = JSON.parse(fs.readFileSync(file, 'utf8'));
    const seen = new Map();
    const market = (name, id) => {
        const path = '/api/v1/listings/' + encodeURIComponent(name) + '/' + Number(id);
        if (!seen.has(path)) seen.set(path, get(path));
        return seen.get(path);
    };
    console.log('Elapsed hours', ((Date.now()-snapshot.since)/3600000).toFixed(2));
    for (const [name, trades] of Object.entries(snapshot.groups)) {
        const counts = {available:0, supported:0, profitable:0};
        for (const trade of trades) {
            const result = check(trade, snapshot.since, await market(trade.source, trade.id), await market(snapshot.world, trade.id));
            for (const key of Object.keys(counts)) counts[key] += Number(result[key]);
        }
        console.log(name, trades.length, counts);
    }
}
if (require.main === module) main(process.argv.slice(2)).catch(err => {console.error(err); process.exitCode=1;});
module.exports = {picks,check};
