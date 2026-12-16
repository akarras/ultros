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
    const marker = async () => {
        const [dx,dy,inside,scale] = await tab.$eval(panel+' figure',frame=>{
            const image=frame.querySelector('img').getBoundingClientRect();
            const pin=frame.querySelector('.tc-pin').getBoundingClientRect();
            const box=frame.getBoundingClientRect();
            return [pin.x+pin.width/2 - image.x - image.width*Number(frame.dataset.x)/100,
                pin.y+pin.height/2 - image.y - image.height*Number(frame.dataset.y)/100,
                box.left>=0 && box.right<=innerWidth, image.width/box.width];
        });
        assert.ok(Math.abs(dx)<1 && Math.abs(dy)<1, 'pin stayed on the location');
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
    await tab.setJavaScriptEnabled(false);
    try {
        await visit(path.replace('#tc-vendors','&vendor-page=1#tc-vendors'));
        await opened();
        assert.equal(await marker(),100);
        assert.equal(await tab.$(panel+' .tc-map-bar'),null);
        assert.ok(await tab.$(panel+' a[href^="/npc/"]'));
        await tab.click(panel+' [popovertargetaction=hide]');
        assert.equal(await tab.$(panel),null);
    } finally {
        await tab.setJavaScriptEnabled(true);
    }
}
