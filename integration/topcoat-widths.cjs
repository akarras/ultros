'use strict';

const assert = require('node:assert/strict');

// Imported layouts, native GET forms and the optional width editor must all
// agree about the key of a column even after moving it to a new position.
module.exports = async function columnWidths(tab, visit, world) {
    const apply = '#tc-columns button[type=submit]';
    const picker = '.tc-pick[popovertarget="tc-columns"]';
    const size = '#tc-size-toggle';
    const open = async () => {
        await tab.click(picker);
        await tab.waitForSelector(size, {visible:true});
        await tab.focus(size);
        await tab.keyboard.press('Space');
        await tab.waitForSelector('#tc-size-item', {visible:true});
    };
    const commit = async () => {
        const [response] = await Promise.all([
            tab.waitForNavigation({waitUntil:'domcontentloaded'}), tab.click(apply)
        ]);
        assert.equal(response.headers()['x-ultros-renderer'], 'server');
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
            await tab.keyboard.press('Escape');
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
