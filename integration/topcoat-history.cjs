const assert = require('node:assert/strict');

// Both sparse and empty local markets are valid. With overlapping history,
// every interactive reading must come from the server's accessible list.
module.exports = async function compareHistory(tab, world, scripting) {
    const other = world === 'Cactuar' ? 'Gilgamesh' : 'Cactuar';
    const navigate = selector => require('./topcoat-follow.cjs')(tab,selector,scripting);
    const query = () => new URL(tab.url()).searchParams;
    const period = query().get('period') || '30';
    const quality = query().get('quality');
    assert.deepEqual(await tab.select('#tc-against',other), [other]);
    await navigate('.tc-compare button');
    assert.equal(query().get('against'), other);
    assert.equal(query().get('period'), period);
    assert.equal(query().get('quality'), quality);
    assert.equal(new URL(tab.url()).hash, '#market-history');
    assert.ok(await tab.evaluate(()=>document.documentElement.scrollWidth <= innerWidth+1));
    assert.equal(await tab.$eval('#tc-against',el=>el.value), other);
    if (await tab.$('.tc-peer')) {
        assert.equal(await tab.$eval('.tc-key .tc-alt',el=>el.textContent),other);
        if (scripting) await tab.waitForSelector('.tc-plot[role=slider]');
        const labels = await tab.$$eval('.tc-chart-table li',list=>list.map(li=>li.textContent));
        assert.ok(labels.length > 0);
        assert.ok(labels.every(row=>row.includes(world+' ') && row.includes(other+' ')));
        assert.equal(await tab.$('.tc-band'), null);
        if (scripting) {
            const slider = await tab.waitForSelector('.tc-plot[role=slider]');
            await slider.evaluate(n=>n.scrollIntoView({block:'center'}));
            const {x,y,width,height} = await slider.boundingBox();
            const read = async () => {
                const [index, text] = await slider.evaluate(n=>[
                    +n.getAttribute('aria-valuenow')-1, n.getAttribute('aria-valuetext')
                ]);
                assert.equal(text, labels[index]);
                assert.equal(await tab.$eval('#tc-point',el=>el.textContent),text);
                return index;
            };
            const target = [x+width*0.35,y+height/2];
            if (await tab.evaluate(()=>navigator.maxTouchPoints>0)) await tab.touchscreen.tap(...target);
            else await tab.mouse.move(...target);
            const middle = await read();
            if (labels.length > 1) assert.ok(middle < labels.length - 1);
            await slider.evaluate(svg=>svg.focus());
            await tab.keyboard.press('Home');
            assert.equal(await read(),0);
            await tab.keyboard.press('End');
            assert.equal(await read(),labels.length-1);
            const matching = labels.findIndex(row=>!row.includes('no sales'));
            if (matching !== -1) {
                assert.match(await tab.$eval('.tc-spread',el=>el.textContent), /Last shared interval/);
                assert.equal(await tab.$$eval('.tc-plot circle',nodes=>nodes.length),2);
            }
        } else {
            await tab.click('.tc-chart-table summary');
            assert.ok(await tab.$eval('.tc-chart-table li',el=>el.checkVisibility()));
        }
    } else {
        assert.ok(await tab.$('#market-history .tc-note, .tc-chart-hint'));
    }
    await navigate('[aria-label="Swap compared markets"]');
    assert.equal(query().get('market'),other);
    assert.equal(query().get('against'),world);
    assert.equal(query().get('quality'),quality);
    assert.equal(await tab.$eval('#tc-against',n=>n.value),world);
    await navigate('.tc-compare a:last-child');
    assert.equal(query().get('against'),null);
    assert.equal(query().get('market'),other);
    assert.equal(await tab.$('.tc-peer'),null);
};
