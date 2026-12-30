const assert = require('node:assert/strict');

// Even with JavaScript off, opening an item location shows a real map
// with the same pin as the NPC page.
module.exports = async function checkMaps(tab, visit, world) {
    const path = '/item/'+world+'/5057?view=sources#tc-vendors';
    const panel = '.tc-map-panel:popover-open';
    const trigger = '.tc-vendors .tc-map-link';
    const opened = async () => {
        await tab.click(trigger);
        await tab.waitForFunction(selector=>document.querySelector(selector+' img')?.naturalWidth>0,{},panel);
    };
    const marker = async (container=panel, expected=1) => {
        const [count,aligned,inside,scale] = await tab.$eval(container+' figure',frame=>{
            const image=frame.querySelector('img').getBoundingClientRect();
            const box=frame.getBoundingClientRect();
            const pins=Array.from(frame.querySelectorAll('.tc-pin'));
            const aligned=pins.every(node=>{
                const pin=node.getBoundingClientRect();
                return Math.abs(pin.x+pin.width/2 - image.x - image.width*Number(node.dataset.x)/100)<1 &&
                    Math.abs(pin.y+pin.height/2 - image.y - image.height*Number(node.dataset.y)/100)<1;
            });
            return [pins.length,aligned,box.left>=0 && box.right<=innerWidth,image.width/box.width];
        });
        assert.equal(count,expected);
        assert.ok(aligned,'every pin stayed on its location');
        assert.equal(inside,true);
        return Math.round(scale*100);
    };
    await visit(path);
    assert.equal(await tab.$eval("#tc-vendors .tc-price.tc-gil",node=>node.textContent),"68");
    assert.equal(await tab.evaluate(()=>performance.getEntriesByType('resource')
        .some(r=>/\/static\/(?:map\/|workspace-map\.js)/.test(r.name))),false,'maps load on demand');
    await opened();
    const frame=panel+' figure';
    await tab.waitForSelector(panel+' .tc-map-bar');
    assert.equal(await marker(),250);
    await tab.focus(frame);
    await tab.keyboard.press('ArrowLeft');
    await tab.keyboard.press('=');
    assert.equal(await marker(),375);
    await tab.keyboard.press('0');
    assert.equal(await marker(),100);
    const rect=await tab.$eval(frame,n=>{const r=n.getBoundingClientRect();return [r.x+r.width/2,r.y+r.height/2]});
    await tab.mouse.click(...rect);
    assert.equal(await marker(),250);
    const origin = await tab.$eval(frame+' img',img=>img.getBoundingClientRect().x);
    await tab.mouse.move(...rect);
    await tab.mouse.down();
    await tab.mouse.move(rect[0]+32, rect[1]+20,{steps:4});
    await tab.mouse.up();
    const moved=await tab.$eval(frame+' img',img=>img.getBoundingClientRect().x);
    assert.ok(Math.abs(moved-origin-32)<2);
    assert.equal(await marker(),250);
    await tab.click(panel+' .tc-map-bar button:last-child');
    assert.equal(await marker(),250);
    await tab.keyboard.press('Escape');
    await tab.waitForSelector(panel,{hidden:true});
    const group = '#tc-locations .tc-map';
    await visit('/npc/1005159?lang=ja');
    assert.equal(await tab.$$eval(group,els=>els.length),1);
    await tab.click(group+' summary');
    await tab.waitForSelector(group+' .tc-map-bar');
    const ja = require('../ultros-frontend/ultros-i18n/locales/ja.json');
    assert.equal(await tab.$eval(group+' .tc-map-bar button:last-child',b=>b.textContent),ja.npc_map_reset);
    assert.equal(await marker(group,2),250);
    await tab.focus(group+' figure');
    await tab.keyboard.press('ArrowLeft');
    await tab.keyboard.press('=');
    assert.equal(await marker(group,2),375);
    await tab.setJavaScriptEnabled(false);
    try {
        await visit('/npc/1005159');
        await tab.click(group+' summary');
        assert.equal(await marker(group,2),100);
        await visit(path.replace('#tc-vendors','&vendor-page=1&lang=ja#tc-vendors'));
        await opened();
        assert.equal(await marker(),100);
        assert.equal(await tab.$(panel+' .tc-map-bar'),null);
        assert.ok(await tab.$(panel+' a[href^="/npc/"][href$="lang=ja"]'));
        await tab.click(panel+' [popovertargetaction=hide]');
        assert.equal(await tab.$(panel),null);

        // The appraiser has a distinct analyzer filter for each reward.
        const scripLinks = '#tc-page .tc-group a[href^="/scrip-sources"]';
        await visit('/npc/1001616');
        const links = await tab.$$eval(scripLinks, anchors => anchors.map(a => ({
            reward: a.closest('details').querySelector('summary').textContent,
            href: a.getAttribute('href'),
        })));
        assert.equal(links.length, 4);
        for (const reward of ['Purple Crafters', 'Purple Gatherers', 'Orange Crafters', 'Orange Gatherers']) {
            const link = links.find(a => a.reward.startsWith(reward));
            assert.equal(link?.href, '/scrip-sources?scrip=' + reward.replace(' ', ''), reward);
        }
        await visit('/npc/1027566');
        assert.ok(await tab.$('#tc-page .tc-group .tc-material'), 'Limbeth still accepts materials');
        assert.equal(await tab.$(scripLinks), null);

        // Location links from item pages also target NPCs without a map pin.
        for (const lang of ['ja', 'en']) {
            await visit('/npc/1016176?lang=' + lang + '#tc-locations');
            const locale = require('../ultros-frontend/ultros-i18n/locales/' + lang + '.json');
            assert.equal(await tab.$eval('#tc-locations:target p', p => p.textContent), locale.npc_location_none_long);
            assert.equal(await tab.$('#tc-locations .tc-map'), null);
        }
    } finally {
        await tab.setJavaScriptEnabled(true);
    }
}
