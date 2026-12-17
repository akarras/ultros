'use strict';
const assert = require('node:assert/strict');

module.exports = async function search(tab,visit,world) {
    await visit('/item/' + world + '/5057');
    const find = '#tc-find', list = '#tc-suggestions';
    await tab.waitForSelector('#tc-page[data-navigate=item]');
    await tab.focus(find);
    await tab.evaluate(() => {
        // Let responses finish out of order even if their request was aborted.
        const send = window.fetch;
        window.queries = new Map();
        window.fetch = (url,options) => {
            if (!String(url).startsWith('/api/v1/search?')) return send(url,options);
            return new Promise(resolve => queries.set(new URL(url,location.href).searchParams.get('q'), {
                signal:options.signal, reply:rows => resolve(Response.json(rows)),
            }));
        };
    });
    const input = (text,isComposing=false) => tab.$eval(find,(el,text,isComposing)=>{
        el.value=text;
        el.dispatchEvent(new InputEvent('input',{isComposing}));
    },text,isComposing);
    const wait = q => tab.waitForFunction(q=>queries.has(q),{},q);
    const requested = () => tab.evaluate(() => performance.getEntriesByType('resource')
        .filter(r=>/\/workspace-(search|state|signals)\.js/.test(r.name))
        .map(r=>new URL(r.name).pathname).sort());
    await input('i');
    await input('iron',true);
    assert.deepEqual(await requested(),[],'One letter or ongoing composition should not load suggestions');
    await tab.$eval(find,el=>{
        el.dispatchEvent(new CompositionEvent('compositionend'));
        el.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape'}));
    });
    await tab.waitForSelector('#tc-find[aria-expanded=false]');
    assert.deepEqual(await requested(),['/static/workspace-search.js','/static/workspace-state.js']);
    await input('iron ingot');
    await wait('iron ingot');
    assert.equal(await tab.evaluate(()=>queries.has('iron')),false,'Escape cancels a pending import');
    await input('steel');
    await wait('steel');
    assert.ok(await tab.evaluate(()=>queries.get('iron ingot').signal.aborted));
    await tab.evaluate(()=>{
        queries.get('steel').reply([
            {url:'https://example.org',title:'External'},
            {url:'http://[',title:'Broken'},
            {url:'/item/1',title:'Steel <strong>Ingot</strong>',category:'Materials'},
            {url:'/item/2',title:'Steel plate',result_type:'Item'}
        ]);
    });
    await tab.waitForSelector(list+' a',{visible:true});
    await tab.evaluate(async()=>{
        queries.get('iron ingot').reply([{url:'/item/3',title:'Stale'}]);
        await new Promise(requestAnimationFrame);
    });
    assert.deepEqual(await tab.$$eval(list+' a',links=>links.map(a=>[a.pathname,a.firstElementChild.textContent])),
        [['/item/1','Steel <strong>Ingot</strong>'],['/item/2','Steel plate']]);
    assert.equal(await tab.$(list+' strong'),null);
    for(const [key,id] of [['ArrowUp','tc-hit-1'],['ArrowDown','tc-hit-0']]){
        await tab.keyboard.press(key);
        assert.equal(await tab.$eval(find,el=>el.getAttribute('aria-activedescendant')),id);
        assert.deepEqual(await tab.$$eval(list+' [aria-selected=true]',nodes=>nodes.map(n=>n.id)),[id]);
    }
    await input('plates');
    await wait('plates');
    await tab.evaluate(()=>document.body.dispatchEvent(new PointerEvent('pointerdown',{bubbles:true})));
    await tab.evaluate(async()=>{
        queries.get('plates').reply([{url:'/item/3',title:'Hidden'}]);
        await new Promise(requestAnimationFrame);
    });
    assert.deepEqual(await tab.$eval(find,el=>[el.getAttribute('aria-expanded'),el.hasAttribute('aria-activedescendant')]),['false',false]);
    assert.ok(await tab.$eval(list,box=>box.hidden && !box.childElementCount));
};
