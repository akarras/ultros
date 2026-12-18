'use strict';
const assert = require('node:assert/strict');

module.exports = async function search(tab,visit,world) {
    await visit('/item/' + world + '/5057');
    const find = '#tc-find', list = '#tc-suggestions';
    await tab.waitForSelector('#tc-runtime');
    await tab.focus(find);
    await tab.evaluate(() => {
        // Let responses finish out of order even if their request was aborted.
        const send = window.fetch;
        window.queries = new Map();
        window.fetch = (url,options) => {
            if (url !== '/market-beta/suggestions') return send(url,options);
            const [term] = JSON.parse(options.body).args;
            if (!term) return send(url,options);
            // Hold real Topcoat snapshots, not synthetic search JSON. Ignore
            // cancellation in this shim so a late response can still arrive.
            const response = send(url,{...options,signal:undefined});
            return new Promise(resolve => queries.set(term, {
                signal:options.signal, reply:()=>resolve(response),
            }));
        };
    });
    const input = (text,isComposing=false) => tab.$eval(find,(el,text,isComposing)=>{
        el.value=text;
        el.dispatchEvent(new InputEvent('input',{isComposing}));
    },text,isComposing);
    const wait = q => tab.waitForFunction(q=>queries.has(q),{},q);
    const requested = () => tab.evaluate(() => performance.getEntriesByType('resource')
        .filter(r=>/\/workspace-search\.js/.test(r.name))
        .map(r=>new URL(r.name).pathname).sort());
    await input('i');
    await input('iron',true);
    assert.deepEqual(await requested(),[],'One letter or ongoing composition should not load suggestions');
    await tab.$eval(find,el=>{
        el.dispatchEvent(new CompositionEvent('compositionend'));
        el.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape'}));
    });
    await tab.waitForSelector('#tc-find[aria-expanded=false]');
    assert.deepEqual(await requested(),['/static/workspace-search.js']);
    await input('iron ingot');
    await wait('iron ingot');
    assert.equal(await tab.evaluate(()=>queries.has('iron')),false,'Escape cancels a pending import');
    const [suggestions] = await Promise.all([
        tab.waitForResponse(r=>new URL(r.url()).pathname==='/market-beta/suggestions' && JSON.parse(r.request().postData()).args[0]==='steel'),
        input('steel'),
    ]);
    assert.equal(suggestions.status(),200);
    assert.match(suggestions.headers()['cache-control'],/no-store/);
    await wait('steel');
    assert.ok(await tab.evaluate(()=>queries.get('iron ingot').signal.aborted));
    await tab.evaluate(()=>queries.get('steel').reply());
    await tab.waitForSelector(list+' a',{visible:true});
    const hits=()=>tab.$$eval(list+' a',links=>links.map(a=>[a.pathname,a.textContent,a.dataset.query,a.origin===location.origin]));
    const shown=await hits();
    assert.ok(shown.length>1 && shown.length<=8);
    assert.ok(shown.every(([,text,query,local])=>text && query==='steel' && local));
    await tab.evaluate(async()=>{
        queries.get('iron ingot').reply();
        await new Promise(requestAnimationFrame);
    });
    assert.deepEqual(await hits(),shown);
    for(const [key,id] of [['ArrowUp','tc-hit-'+(shown.length-1)],['ArrowDown','tc-hit-0']]){
        await tab.keyboard.press(key);
        assert.equal(await tab.$eval(find,el=>el.getAttribute('aria-activedescendant')),id);
        assert.deepEqual(await tab.$$eval(list+' [aria-selected=true]',nodes=>nodes.map(n=>n.id)),[id]);
    }
    await input('plates');
    await wait('plates');
    await tab.evaluate(()=>document.body.dispatchEvent(new PointerEvent('pointerdown',{bubbles:true})));
    await tab.evaluate(async()=>{
        queries.get('plates').reply();
        await new Promise(requestAnimationFrame);
    });
    assert.deepEqual(await tab.$eval(find,el=>[el.getAttribute('aria-expanded'),el.hasAttribute('aria-activedescendant')]),['false',false]);
    await tab.waitForFunction(()=>!document.querySelector('#tc-suggestions a'));
    assert.ok(await tab.$eval(list,box=>box.hidden));
    assert.ok(await tab.evaluate(()=>queries.get('plates').signal.aborted));
};
