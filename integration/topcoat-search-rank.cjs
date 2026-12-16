'use strict';
const assert = require('node:assert/strict');

// Search must preserve the complete ranking and land on the first matching
// row. Gathered turn-ins work even without sales or listings in the database.
module.exports = async function searchRank(tab, visit, world, noScript = false) {
    const paths = ['/scrip-sources/'+world+'?scrip=PurpleGatherers&rank=amount'];
    if (!noScript && process.env.TEST_PRICING === '1') {
        paths.push('/venture-analyzer/'+world+'?v=1&jobs=BTN,MIN&sort=level&dir=desc');
    }
    const ids = () => tab.$$eval('#tc-trades tbody [data-list-item]', nodes => nodes.map(n => n.dataset.listItem));
    for (const path of paths) {
        await visit(path);
        const first = await ids();
        assert.ok(first.length);
        const next = await tab.$eval('#tc-results .tc-pager a[href*="page=2"]', a=>a.href).catch(()=>null);
        if (next) await visit(next);
        const expected = await ids();
        const item = expected.find((id,i)=>i>0 && (!next || !first.includes(id))) || expected[0];
        const rank = (next ? first.length : 0) + expected.indexOf(item) + 1;
        await visit(path+'&item='+item);
        assert.deepEqual(await ids(),expected,'Search must preserve surrounding rows');
        assert.equal(await tab.$eval('#tc-results', s=>Number(s.dataset.page)),next?2:1);
        assert.equal(await tab.$$eval('#tc-search-match',all=>all.length),1);
        assert.equal(await tab.$eval('#tc-search-match',n=>n.closest('th').dataset.listItem),item);
        assert.equal(await tab.$eval('#tc-search-match',n=>n.textContent),'Search result · Rank '+rank);
        assert.ok(await tab.$('.tc-reveal a[href="#tc-search-match"]'));
        assert.equal(await tab.$eval('#tc-analysis a[aria-label="Advanced table · Classic"]',
            a=>new URL(a.href).searchParams.get('item')),item);
        assert.ok(await tab.$$eval('#tc-results .tc-pager a, #tc-results .tc-rank, .tc-export-all',
            links=>links.length>0 && links.every(a=>!new URL(a.href).searchParams.has('item'))));
        if (next) {
            const back = await tab.$eval('#tc-results .tc-pager a[href*="page=1"]',a=>a.href);
            await visit(back);
            assert.deepEqual(await ids(),first);
            assert.equal(await tab.$('.tc-reveal'),null);
        }
        await visit(path+'&item=5057&q=zzzNoMatchingResult');
        assert.match(await tab.$eval('.tc-reveal',n=>n.textContent),/No matching result/);
        assert.equal(await tab.$('#tc-search-match'),null);
    }
};
