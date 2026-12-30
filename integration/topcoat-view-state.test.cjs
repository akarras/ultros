'use strict';
const {test} = require('node:test');
const assert = require('node:assert/strict');
const preferences = import('../ultros/static/workspace-view-state.js');

async function device(t, path) {
    const {track, write} = await preferences;
    const jar = new Map(), data = new Map(), probes = [], moves = [];
    const controller = new AbortController();
    const parent = {id:'tc-analysis', isConnected:true, querySelector:() => null};
    const doc = Object.defineProperty(new EventTarget(), 'cookie', {
        get:() => Array.from(jar, ([name,value]) => name + '=' + value).join('; '),
        set:text => {
            assert.ok(text.length <= 3500);
            assert.match(text, /; SameSite=Lax; Max-Age=\d+; Secure$/);
            const [name,value] = text.split(';')[0].split('=');
            assert.match(name, /^ultros_tc_(?:last|view)_/);
            assert.ok(text.includes('; Path=/' + location.pathname.split('/')[1] + ';'));
            if (text.includes('Max-Age=0')) jar.delete(name);
            else jar.set(name,value);
        }
    });
    const store = {
        getItem:key => data.get(key) ?? null,
        setItem(key,value) { assert.match(key,/^ultros\.topcoat\./); data.set(key,value); },
        removeItem(key) { assert.match(key,/^ultros\.topcoat\./); data.delete(key); }
    };
    const url = new URL(path,'https://ultros.invalid');
    url.replace = href => { url.href = href; moves.push(href); };
    const probe = async (dest, options) => {
        assert.equal(options.method,'HEAD');
        assert.equal(options.redirect,'error');
        assert.equal(options.cache,'no-store');
        assert.equal(dest.origin, url.origin);
        assert.equal(dest.pathname, url.pathname);
        probes.push(dest.href);
        return {ok:true, headers:new Headers({'x-ultros-renderer':'server'})};
    };
    for (const [name,value] of Object.entries({window:new EventTarget(),document:doc,location:url,localStorage:store,fetch:probe})) {
        const previous = Object.getOwnPropertyDescriptor(globalThis,name);
        Object.defineProperty(globalThis,name,{value, configurable:true, writable:true});
        t.after(() => previous ? Object.defineProperty(globalThis,name,previous) : delete globalThis[name]);
    }
    t.after(() => controller.abort());
    let invalidations = 0;
    const runtime = {invalidatePrefetches:() => invalidations++};
    return {
        jar, data, probes, moves, url, parent, runtime, controller,
        apply:() => track(parent,controller.signal,runtime),
        save:query => write(url.pathname.split('/')[1],query,runtime.invalidatePrefetches),
        last:() => new URLSearchParams(decodeURIComponent(jar.get('ultros_tc_last_' + url.pathname.split('/')[1]))),
        invalidations:() => invalidations
    };
}

test('cold entry stays untouched, explicit edits capture only the applied grid and reset is sticky', async t => {
    const d = await device(t,'/vendor-sell?world=Jenova&lang=ja');
    await d.apply();
    assert.equal(d.jar.size,0);
    d.url.search = '?profit=100&world=Jenova&q=%2520&page=4&lang=ja';
    await d.apply();
    assert.deepEqual(Object.fromEntries(d.last()),{profit:'100',q:'%20',page:'1'});
    assert.equal(d.invalidations(),1);
    d.url.search = '?full=1&profit=80';
    await d.apply();
    assert.equal(d.last().get('profit'),'100');
    d.url.search = '?page=1';
    await d.apply();
    assert.deepEqual(Object.fromEntries(d.last()),{page:'1'});
    assert.equal(d.probes.length,0);
});

test('a cookie-free empty Classic default opens the whole Flip Finder instead of the landing filters', async t => {
    const d = await device(t,'/flip-finder/Gilgamesh');
    const {setupTables} = await import('../ultros/static/workspace-tables.js');
    const key = 'ultros.flipfinder.default_view';
    d.data.set(key,'');
    const root = '#tc-analysis, #tc-explorer, #tc-exchange';
    setupTables({one:selector=>selector===root ? d.parent : null,
        signal:d.controller.signal, revision:'', state:async()=>d.runtime});
    await new Promise(resolve=>setImmediate(resolve));
    assert.deepEqual(d.moves,['https://ultros.invalid/flip-finder/Gilgamesh?v=1']);
    assert.equal(d.data.get(key),'');
    assert.equal(d.jar.size,0);
    d.url.search = '';
    d.data.set('ultros.last-view.flip-finder','?roi=500');
    await d.apply();
    assert.equal(d.url.search,'?v=1');
});

test('board publishes capture normalized sources and stop when the grid is replaced', async t => {
    const d = await device(t,'/flip-finder/Gilgamesh?world=Jenova');
    const {setupTables} = await import('../ultros/static/workspace-tables.js');
    const mode = {search:'?scan=all&source=Jenova&world=Gilgamesh'};
    d.parent.querySelector = selector => selector.includes('tc-flip-modes') ? mode : null;
    const nodes = {'#tc-analysis, #tc-explorer, #tc-exchange':d.parent, '.tc-title':{}, '.tc-saved-views':new EventTarget()};
    const settle = () => new Promise(resolve => setImmediate(resolve));
    setupTables({one:key => nodes[key], signal:d.controller.signal, revision:'', state:async () => d.runtime});
    await settle();
    assert.deepEqual(Object.fromEntries(d.last()),{scan:'all',source:'Jenova',page:'1'});
    mode.search = d.url.search = '?scan=all&rank=best';
    document.dispatchEvent(new Event('ultros:view'));
    await settle();
    assert.deepEqual(Object.fromEntries(d.last()),{scan:'all',rank:'best',page:'1'});
    d.controller.abort();
    mode.search = d.url.search = '?scan=all&source=Aether';
    document.dispatchEvent(new Event('ultros:view'));
    await settle();
    assert.equal(d.last().has('source'),false);
});

test('remember normalized shortcuts but leave contextual links out of grid preferences', async t => {
    const d = await device(t,'/vendor-sell/Gilgamesh?profit=10');
    d.parent.querySelector = selector => selector.includes('tc-section-tabs') ?
        {search:'?buy=region&profit=10'} : null;
    await d.apply();
    assert.deepEqual(Object.fromEntries(d.last()),{buy:'region',profit:'10',page:'1'});
    d.parent.id = 'tc-explorer';
    d.url.href = 'https://ultros.invalid/items/jobset/SAM?market=Aether&show-non-market=1&items-page=3';
    await d.apply();
    assert.equal(d.jar.has('ultros_tc_last_items'),false);
    d.url.searchParams.set('min-ilvl','120');
    await d.apply();
    assert.deepEqual(Object.fromEntries(d.last()),{'min-ilvl':'120',page:'1'});
    d.url.search = '?world=Cactuar&page=2&show-non-market=1';
    await d.apply();
    assert.equal(d.last().get('min-ilvl'),'120');
    d.url.search = '?world=Cactuar&items-page=1';
    await d.apply();
    assert.deepEqual(Object.fromEntries(d.last()),{page:'1'});
});

test('a native rule submission saves the applied grid rule, including after a market change', async t => {
    const d = await device(t,'/items?world=Jenova&field=market-listing&op=gte&bound=2k&upper=');
    const gf = '{"market-listing":{"op":"gte","value":"2000"}}';
    for (const [id,path] of [['tc-explorer','/items'],['tc-exchange','/currency-exchange/25']]) {
        d.parent.id = id;
        d.url.pathname = path;
        d.parent.querySelector = selector => selector.includes('name=gf') ? {defaultValue:gf} : null;
        await d.apply();
        assert.deepEqual(Object.fromEntries(d.last()),{gf,page:'1'});
        const {current} = await preferences;
        const applied = current({tool:path.split('/')[1],parent:d.parent,world:'Cactuar'});
        assert.deepEqual(Object.fromEntries(applied),{world:'Cactuar',gf});
    }
});

test('a Flip Finder world alone never lets local state replace an explicit market', async t => {
    const d = await device(t,'/flip-finder?world=Jenova&lang=fr');
    d.save('scan=all&source=Cactuar&profit=' + '0'.repeat(4000));
    await d.apply();
    assert.equal(d.moves.length,0);
    assert.equal(d.jar.has('ultros_tc_last_flip-finder'),false);
});

test('Classic expires its cookie for a large last view and keeps a read-only local copy', async t => {
    const d = await device(t,'/vendor-sell/Gilgamesh');
    const {setupTables} = await import('../ultros/static/workspace-tables.js');
    const key = 'ultros.last-view.vendor-sell';
    const profit = '0'.repeat(4000) + '35';
    const raw = '?v=1&profit=' + profit + '&lang=fr&world=Jenova';
    d.data.set(key,raw);
    const nodes = {'#tc-analysis, #tc-explorer, #tc-exchange':d.parent, '.tc-title':{}, '.tc-saved-views':new EventTarget()};
    setupTables({one:key => nodes[key], signal:d.controller.signal, revision:'', state:async () => d.runtime});
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(d.moves.length,1);
    assert.deepEqual(Object.fromEntries(d.url.searchParams),{v:'1',profit});
    await d.apply();
    assert.equal(d.moves.length,1);
    assert.equal(d.data.get(key),raw);
});

test('a rejected cookie does not shadow the next local marker on a bare server response', async t => {
    const d = await device(t,'/vendor-sell/Gilgamesh?lang=de');
    d.jar.set('ultros_default_vendor-sell',encodeURIComponent('?full=1&v=1'));
    d.jar.set('ultros_tc_last_vendor-sell','local-storage');
    d.data.set('ultros.topcoat.last.vendor-sell','profit=35&page=1');
    await d.apply();
    assert.deepEqual(Object.fromEntries(d.url.searchParams),{profit:'35',page:'1',lang:'de'});
    d.url.search = '';
    d.jar.delete('ultros_tc_last_vendor-sell');
    d.data.set('ultros.grid.vendor-sell-grid.default_view','?full=1&v=1');
    const profit = '0'.repeat(4000) + '42';
    d.data.set('ultros.last-view.vendor-sell','?profit=' + profit + '&v=1');
    await d.apply();
    assert.equal(d.url.searchParams.get('profit'),profit);
});

test('a blocked automatic capture expires the stale cookie and leaves the chosen default alone', async t => {
    const d = await device(t,'/vendor-sell/Gilgamesh?profit=45');
    d.save('profit=100');
    await d.apply();
    assert.equal(d.last().get('profit'),'45');
    localStorage.setItem = () => { throw Error('blocked'); };
    d.url.search = '?profit=' + '0'.repeat(4000);
    await d.apply();
    assert.equal(d.jar.has('ultros_tc_last_vendor-sell'),false);
    assert.equal(d.jar.get('ultros_tc_view_vendor-sell'),encodeURIComponent('profit=100&page=1'));
    d.url.search = '';
    d.jar.set('ultros_tc_view_vendor-sell','local-storage');
    localStorage.getItem = () => { throw Error('blocked'); };
    await d.apply();
    assert.equal(d.moves.length,0);
});

test('4 KB defaults and last views restore once on the current market and category', async t => {
    const d = await device(t,'/items/category/48?lang=ja&world=Jenova#tc-results');
    d.parent.id = 'tc-explorer';
    const wide = '0'.repeat(4096);
    assert.equal(d.save('min-ilvl=' + wide + '3&category=Metal&world=Goblin'),true);
    assert.equal(d.jar.get('ultros_tc_view_items'),'local-storage');
    d.url.search = '?min-ilvl=' + wide + '6';
    await d.apply();
    assert.equal(d.moves.length,0);
    assert.equal(d.jar.get('ultros_tc_last_items'),'local-storage');
    d.url.search = '?lang=ja&world=Jenova';
    await d.apply();
    assert.equal(d.moves.length,1);
    assert.equal(d.url.searchParams.get('min-ilvl'),wide + '3');
    assert.equal(d.url.searchParams.get('world'),'Jenova');
    assert.equal(d.url.searchParams.get('lang'),'ja');
    assert.equal(d.url.hash,'#tc-results');
    assert.equal(d.url.searchParams.has('category'),false);
    assert.equal(d.url.searchParams.get('page'),'1');
    assert.equal(d.save(null),true);
    assert.equal(d.data.has('ultros.topcoat.default.items'),false);
    d.url.search = '';
    await d.apply();
    await d.apply();
    assert.equal(d.url.searchParams.get('min-ilvl'),wide + '6');
    assert.equal(d.moves.length,2);
    assert.equal(d.probes.length,2);
});

test('the Classic local default outranks a recent view, with no Classic writes or stale fallback', async t => {
    const d = await device(t,'/currency-exchange/25?world=Gilgamesh');
    d.parent.id = 'tc-exchange';
    const classic = 'ultros.grid.currency-exchange-grid.default_view';
    const raw = '?v=1&show=all&world=Faerie&lang=en';
    d.jar.set('ultros_default_currency-exchange','local-storage');
    d.jar.set('ultros_tc_last_currency-exchange','local-storage');
    d.data.set('ultros.topcoat.last.currency-exchange','show=affordable&page=1');
    await d.apply();
    assert.equal(d.moves.length,0);
    d.data.set(classic,raw);
    await d.apply();
    assert.equal(d.url.searchParams.get('show'),'all');
    assert.equal(d.url.searchParams.get('world'),'Gilgamesh');
    assert.equal(d.url.searchParams.has('lang'),false);
    await d.apply();
    assert.equal(d.data.get(classic),raw);
    assert.equal(d.moves.length,1);
});

test('all 11 Classic local defaults restore once with the current market and locale', async t => {
    const d = await device(t,'/items');
    const tools = ['flip-finder','recipe-analyzer','leve-analyzer','venture-analyzer',
        'vendor-resale','vendor-sell','scrip-sources','fc-crafting-analyzer','trends','items','currency-exchange'];
    for (const tool of tools) {
        const catalog = tool === 'items' || tool === 'currency-exchange';
        const path = tool === 'items' ? '/items/category/48' :
            tool === 'currency-exchange' ? '/currency-exchange/25' : '/' + tool + '/Gilgamesh';
        d.parent.id = tool === 'items' ? 'tc-explorer' : catalog ? 'tc-exchange' : 'tc-analysis';
        d.url.pathname = path;
        d.url.search = '?lang=de' + (catalog ? '&world=Gilgamesh' : '');
        const key = (tool === 'flip-finder' ? 'ultros.flipfinder' : 'ultros.grid.' + tool + '-grid') + '.default_view';
        const raw = '?world=Jenova&window=30&lang=fr&v=1';
        d.data.set(key,raw);
        d.jar.set('ultros_default_' + tool,'local-storage');
        await d.apply();
        assert.equal(d.url.pathname,path);
        assert.equal(d.url.searchParams.get('window'),'30',tool);
        assert.equal(d.url.searchParams.get('lang'),'de',tool);
        assert.equal(d.url.searchParams.get('world'),tool === 'flip-finder' ? 'Jenova' : catalog ? 'Gilgamesh' : null,tool);
        assert.equal(d.url.searchParams.get('v'),'1',tool);
        await d.apply();
        d.url.search = '?page=1';
        await d.apply();
        assert.deepEqual(Object.fromEntries(d.last()),{page:'1'},tool);
        assert.equal(d.data.get(key),raw);
    }
    assert.equal(d.moves.length,tools.length);
    assert.equal(d.probes.length,tools.length);
});

test('storage failures, excessive queries, malformed records and an incompatible renderer never redirect', async t => {
    const d = await device(t,'/vendor-sell/Gilgamesh');
    const large = 'profit=' + '0'.repeat(4000);
    assert.equal(d.save('profit=' + '0'.repeat(16384)),false);
    const set = localStorage.setItem;
    localStorage.setItem = () => { throw Error('blocked'); };
    assert.throws(() => d.save(large),/blocked/);
    assert.equal(d.jar.size,0);
    assert.equal(d.save('profit=42'),true);
    localStorage.setItem = set;
    assert.equal(d.save(large),true);
    for (const raw of ['https://other.invalid', 'full=1&page=1','world=Bad&page=1','v=1','x'.repeat(16385)]) {
        d.data.set('ultros.topcoat.default.vendor-sell',raw);
        await d.apply();
    }
    assert.equal(d.probes.length,0);
    assert.equal(d.save(large),true);
    globalThis.fetch = async () => ({ok:true,headers:new Headers({'x-ultros-renderer':'leptos'})});
    await d.apply();
    assert.equal(d.moves.length,0);
    assert.equal(d.save('profit=50'),true);
    assert.equal(d.data.size,0);
});

test('a delayed local view check cannot replace a newer explicit edit or a different page', async t => {
    const d = await device(t,'/vendor-sell/Gilgamesh');
    d.save('profit=' + '0'.repeat(4000));
    const pending = d.apply();
    d.url.search = '?page=1';
    await pending;
    d.url.search = '';
    const leaving = d.apply();
    d.controller.abort();
    await leaving;
    assert.equal(d.probes.length,2);
    assert.equal(d.moves.length,0);
});

test('a delayed local restore respects drafts and a newly chosen higher-priority default', async t => {
    const d = await device(t,'/vendor-sell/Gilgamesh?world=Jenova');
    d.jar.set('ultros_tc_last_vendor-sell','local-storage');
    d.data.set('ultros.topcoat.last.vendor-sell','profit=35&page=1');
    const checking = d.apply();
    d.parent.querySelector = selector => selector.includes('data-dirty') ? {} : null;
    await checking;
    assert.equal(d.moves.length,0);
    d.parent.querySelector = () => null;
    const next = d.apply();
    d.save('profit=42');
    await next;
    assert.equal(d.moves.length,0);
    assert.equal(new URL(d.probes[0]).searchParams.has('world'),false);
});

// Keep the real dialog handlers and storage adapter, with a small stand-in
// for the reactive template's nodes and events.
async function openDialog(d) {
    const {openViews} = await import('../ultros/static/workspace-views.js');
    const dialog = Object.assign(new EventTarget(), {showModal(){}, remove(){}});
    const list = () => ({rows:[], append(row){this.rows.push(row);}, replaceChildren(){this.rows=[];}});
    const form = new EventTarget(), input = {focus(){}}, status = {}, views = list();
    const landing = {querySelectorAll:()=>[new EventTarget(),new EventTarget()],querySelector:()=>({})};
    const nodes = {form, input, select:{value:'follow'}, '[role=status]':status, '.tc-title button':new EventTarget(),
        '.tc-saved-views':views, '.tc-classic-views':{lastElementChild:list()}, '.tc-default-view':landing};
    const runtime = {...d.runtime, mount(){}, flush(){}, instantiate:(_,values)=>values,
        send(node,key,value){node[key]=value;}};
    document.importNode = () => dialog;
    d.parent.append = () => {};
    const [,tool,world] = d.url.pathname.split('/');
    openViews({parent:d.parent,tool,world,path:d.url.pathname}, {
        one:key=>nodes[key], el:()=>({}), runtime, prefs:await preferences, pageSignal:d.controller.signal
    });
    return {
        form, status, views, defaults:landing,
        save(name){input.value=name;form.dispatchEvent(new Event('submit'));},
        remove(row){views.onclick({target:{closest:()=>({closest:()=>row})}});},
        close(){dialog.dispatchEvent(new Event('close'));}
    };
}

test('an open default picker follows another tab and browser history until closed', async t => {
    const d = await device(t,'/vendor-sell/Gilgamesh?profit=30');
    const dialog = await openDialog(d);
    assert.equal(dialog.defaults.landing,'new');
    d.save('profit=42');
    window.dispatchEvent(new Event('focus'));
    assert.equal(dialog.defaults.landing,'saved');
    d.save(null);
    window.dispatchEvent(Object.assign(new Event('pageshow'),{persisted:true}));
    assert.equal(dialog.defaults.landing,'new');
    dialog.close();
    d.save('profit=87');
    window.dispatchEvent(new Event('focus'));
    assert.equal(dialog.defaults.landing,'new');
});

test('blocked storage keeps named views usable across dialog opens without touching disk', async t => {
    const d = await device(t,'/flip-finder/Gilgamesh?scan=all&source=Jenova');
    localStorage.getItem = () => {throw new DOMException('blocked','SecurityError');};
    const dialog = await openDialog(d);
    assert.equal(dialog.form.readable,true);
    dialog.save('Buy nearby');
    assert.match(dialog.status.message,/reload/);
    dialog.close();
    const reopened = await openDialog(d);
    const [row] = reopened.views.rows;
    assert.equal(row.title,'Buy nearby');
    assert.equal(new URL(row.url,d.url).searchParams.get('source'),'Jenova');
    reopened.save('BUY NEARBY');
    assert.match(reopened.status.message,/already in use/);
    reopened.remove(row);
    assert.equal(reopened.views.rows.length,0);
    assert.equal(d.data.size,0);
});

test('write denial keeps a temporary copy, but malformed records still block edits', async t => {
    const d = await device(t,'/trends/Gilgamesh?window=90');
    const key = 'ultros.topcoat.views.trends';
    const raw = '[{"name":"Week","query":"window=7"}]';
    d.data.set(key,raw);
    localStorage.setItem = () => {throw new DOMException('blocked','SecurityError');};
    const dialog = await openDialog(d);
    dialog.save('Quarter');
    assert.deepEqual(dialog.views.rows.map(row=>row.title),['Week','Quarter']);
    assert.match(dialog.status.message,/reload/);
    assert.equal(d.data.get(key),raw);
    dialog.close();
    d.url.pathname = '/leve-analyzer/Gilgamesh';
    d.data.set('ultros.topcoat.views.leve-analyzer','{}');
    const broken = await openDialog(d);
    assert.equal(broken.form.readable,false);
    assert.match(broken.status.message,/could not be read/);
    assert.equal(broken.views.rows.length,0);
});

test('losing storage mid-edit retains visible views and never overwrites another tab on recovery', async t => {
    const d = await device(t,'/recipe-analyzer/Gilgamesh?job=BSM');
    const key = 'ultros.topcoat.views.recipe-analyzer';
    d.data.set(key,'[{"name":"Wood","query":"job=CRP"}]');
    const dialog = await openDialog(d);
    const read = localStorage.getItem;
    localStorage.getItem = () => {throw new DOMException('blocked','SecurityError');};
    dialog.save('Metal');
    assert.deepEqual(dialog.views.rows.map(row=>row.title),['Wood','Metal']);
    const other = '[{"name":"Cloth","query":"job=WVR"}]';
    d.data.set(key,other);
    localStorage.getItem = read;
    dialog.remove(dialog.views.rows[0]);
    assert.deepEqual(dialog.views.rows.map(row=>row.title),['Metal']);
    assert.equal(d.data.get(key),other);
});
