'use strict';

const assert = require('node:assert/strict');
const { join } = require('node:path');
const { mkdirSync } = require('node:fs');
const { showTable } = require('./topcoat-phone-controls.cjs');
const follow = require('./topcoat-follow.cjs');

// Imported layouts, native GET forms and the optional width editor must all
// agree about the key of a column even after moving it to a new position.
module.exports = async function columnWidths(tab, visit, world) {
    const apply = '#tc-columns button[type=submit]';
    const picker = '.tc-pick[popovertarget="tc-columns"]';
    const size = '#tc-size-toggle';
    const open = async () => {
        await showTable(tab);
        await tab.click(picker);
        await tab.waitForSelector(size, {visible:true});
        // A table that changes in place leaves the picker as it was.
        if (await tab.$eval(size, button => button.getAttribute('aria-pressed') !== 'true')) {
            await tab.focus(size);
            await tab.keyboard.press('Space');
        }
        await tab.waitForSelector('#tc-size-item', {visible:true});
    };
    const commit = async () => {
        if (tab.isJavaScriptEnabled() && await tab.$('#tc-grid')) await follow.drawn(tab);
        else await follow(tab,apply,tab.isJavaScriptEnabled());
        assert.equal(await tab.$('#tc-columns:popover-open'), null);
        await tab.waitForSelector('#tc-table-page thead');
    };
    const setWidth = async (key, value) => {
        const field='#tc-size-'+key;
        await tab.$eval(field, n => n.select());
        await tab.type(field, String(value));
    };
    const rendered = () => tab.$$eval('#tc-table-page thead tr:first-child th',
        cells => cells.map(cell => cell.style.minWidth));
    const screens = [
        ['/scrip-sources/'+world+'?scrip=PurpleGatherers&rank=amount&metrics=amount,cost','amount'],
        ['/items?world='+world+'&metrics=hq,price','hq'],
        ['/currency-exchange/25?world='+world+'&show=all&metrics=trades,leftover','trades'],
    ];
    const artifacts=join(__dirname,'artifacts','topcoat');
    mkdirSync(artifacts,{recursive:true});
    const startResize=async () => {
        await open();
        await tab.click('#tc-adjust-widths');
        await tab.waitForSelector('.tc-size-bar',{visible:true});
        assert(await tab.evaluate(()=>document.activeElement.matches('th[data-width-key=item] [role=slider]')));
    };
    const grip=key=>'th[data-width-key="'+key+'"] .tc-size-grip';
    for (const [path,key] of screens) {
        await visit(path+'&col-widths='+key+'.174.item.320');
        const original=await rendered();
        assert(!await tab.$('.tc-size-grip'));
        assert(!await tab.evaluate(()=>performance.getEntriesByType('resource').some(r=>r.name.includes('workspace-resize.js'))));
        await startResize();
        // The catalog can start with its filter editor already visible.
        if(key==='amount')assert(!await tab.evaluate(()=>performance.getEntriesByType('resource').some(r=>r.name.includes('workspace-filters.js'))),
            'Resizing alone should not load the filter editor');
        await tab.focus(grip(key));
        await tab.keyboard.press('ArrowRight');
        assert.equal((await rendered())[1],'182px');
        await tab.keyboard.press('End');
        assert.equal((await rendered())[1],'800px');
        await tab.keyboard.press('Delete');
        assert.equal((await rendered())[1],'');
        await tab.keyboard.press('Escape');
        assert.deepEqual(await rendered(),original,'cancel restores automatic and explicit widths');
        assert(!await tab.$('.tc-size-grip'));
        await tab.click(picker);
        await tab.click('#tc-adjust-widths');
        await tab.waitForSelector('.tc-size-bar',{visible:true});
        await tab.$eval(grip(key),n=>n.scrollIntoView({block:'center',inline:'center'}));
        const handle=await tab.$(grip(key));
        const pos=await handle.boundingBox();
        const before=await handle.evaluate(n=>n.closest('th').getBoundingClientRect().width);
        await tab.mouse.move(pos.x+pos.width/2,pos.y+pos.height/2);
        await tab.mouse.down();
        await tab.mouse.move(pos.x+pos.width/2+40,pos.y+pos.height/2,{steps:6});
        await tab.mouse.up();
        const expected=Math.round(before+40);
        assert.equal((await rendered())[1],expected+'px');
        if(key==='amount'){
            await tab.addScriptTag({path:require.resolve('axe-core/axe.min.js')});
            const issues=await tab.evaluate(async ()=>(await window.axe.run({include:[['.tc-size-bar'],['#tc-table-page thead']]},{
                runOnly:{type:'tag',values:['wcag2a','wcag2aa','wcag21a','wcag21aa','wcag22aa']}
            })).violations.map(v=>[v.id,v.nodes[0].target,v.nodes[0].failureSummary]));
            assert.deepEqual(issues,[]);
            await tab.screenshot({path:join(artifacts,'resize-desktop.png')});
        }
        if (await tab.$('#tc-grid')) {
            await tab.click('.tc-size-bar .tc-button');
            await follow.drawn(tab);
        } else await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click('.tc-size-bar .tc-button')]);
        assert.equal((await rendered())[1],expected+'px');
        assert.equal((await rendered())[0],'320px');
        await open();
        assert.equal(await tab.$eval('#tc-size-'+key,n=>n.value),String(expected));
        await tab.keyboard.press('Escape');
    }
    for (const [path, key] of screens) {
        await visit(path+'&col-widths='+key+'.174.item.320');
        await open();
        assert.equal(await tab.$eval('#tc-size-'+key,n=>n.value),'174');
        assert.equal(await tab.$eval('#tc-size-item',n=>n.value),'320');
        await setWidth(key,212);
        await tab.click(size);
        await tab.click('.tc-col-choices .tc-col:first-child [data-move=down]');
        await commit();
        const after = new URL(tab.url()).searchParams;
        assert.equal(after.getAll('metrics').at(-1).split(',').at(-1),key);
        assert.deepEqual((await rendered()).slice(0,3),['320px','','212px']);
        assert.equal(after.getAll('col-widths').length,1);
        await open();
        await tab.click('.tc-size-tools button');
        await commit();
        assert.equal(new URL(tab.url()).searchParams.has('col-widths'),false);
        assert.deepEqual((await rendered()).slice(0,3),['','','']);
    }
    // The old packed format should survive an ordinary checkbox change,
    // including a change made when JavaScript is completely unavailable.
    await tab.setJavaScriptEnabled(false);
    try {
        await visit('/items?world='+world+'&l=3~hq.price~item.310.hq.176');
        await tab.click(picker);
        await tab.click('#tc-columns [name=metrics][value=vendor]');
        await commit();
        assert.equal(new URL(tab.url()).searchParams.get('col-widths'),'hq.176.item.310');
        assert.deepEqual((await rendered()).slice(0,3),['310px','176px','']);
    } finally { await tab.setJavaScriptEnabled(true); }

    const viewport = tab.viewport();
    try {
        for (const width of [320, 768]) {
            await tab.setViewport({width,height:844,isMobile:true,hasTouch:true});
            await visit(screens[0][0]+'&col-widths=item.800');
            await tab.waitForSelector('#tc-dense[data-ready]');
            await showTable(tab);
            if (!await tab.$eval('#tc-dense',n=>n.checked)) await tab.click('#tc-dense');
            assert.ok(await tab.$eval('#tc-table-page', wrap => {
                const first = wrap.querySelector('thead th');
                wrap.scrollLeft=wrap.scrollWidth;
                return first.getBoundingClientRect().width <= Math.max(165, innerWidth * .44)
                    && wrap.getBoundingClientRect().right - first.getBoundingClientRect().right > 90;
            }),'Pinned item column covers prices at '+width);
            await open();
            assert.ok(await tab.$eval('#tc-columns',form=>form.scrollWidth<=form.clientWidth+1 &&
                form.querySelector('.tc-col-choices').scrollWidth<=form.querySelector('.tc-col-choices').clientWidth+1));
            await tab.tap('#tc-adjust-widths');
            await tab.waitForSelector('.tc-size-bar',{visible:true});
            assert(await tab.evaluate(()=>document.documentElement.scrollWidth <= innerWidth+1));
            assert(!await tab.$('#tc-view-options:popover-open'),'The options must not cover the columns being sized');
            assert.equal(await tab.$eval('#tc-table-page',wrap=>wrap.scrollLeft),0);
            await tab.focus(grip('item'));
            await tab.keyboard.press('End');
            assert(await tab.$eval(grip('item'),n=>n.parentElement.getBoundingClientRect().width<=Math.max(165,innerWidth*.44)));
            assert.match(await tab.$eval('.tc-size-bar [role=status]',n=>n.textContent),/800 px .* px here/);
            assert(await tab.$$eval('.tc-size-grip',grips=>grips.every(grip=>{
                const link=grip.parentElement.querySelector('a');
                return !link || link.getBoundingClientRect().right<=grip.getBoundingClientRect().left;
            })),'The divider must leave the whole sort link tappable');
            assert(await tab.$eval('#tc-trades tbody tr',n=>n.getBoundingClientRect().bottom<innerHeight-60));
            await tab.screenshot({path:join(artifacts,'resize-'+width+'.png')});
            await tab.tap('.tc-size-bar .tc-view-button');
            assert(!await tab.$('.tc-size-grip'));
            await showTable(tab);
            await tab.click('#tc-dense');
        }
        // A landscape phone (or a software keyboard) can leave less
        // space than the title, search, width controls and footer need.
        await tab.setViewport({width:640,height:360,isMobile:true,hasTouch:true});
        await visit('/items?world='+world+'&metrics=price,hq');
        await open();
        for (const key of ['price','hq']) {
            await tab.focus('#tc-size-'+key);
            assert.ok(await tab.$eval('#tc-size-'+key,field=>{
                field.scrollIntoView({block:'center',behavior:'instant'});
                const b=field.getBoundingClientRect();
                return document.elementFromPoint(b.left+b.width/2,b.top+b.height/2) === field;
            }),'Width field must remain reachable in a short viewport');
        }
        await tab.keyboard.press('Escape');
    } finally { await tab.setViewport(viewport); }
    console.log('Column widths, keyboard, native forms and narrow pinned layouts passed');
};
