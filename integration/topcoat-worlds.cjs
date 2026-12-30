'use strict';
const assert = require('node:assert/strict');
const shard = require('./topcoat-shard.cjs');

// Exercise the actual trigger rather than setting the hidden form control.
// These examples only need the world's directory, not a live market feed.
module.exports = async function worlds(tab,visit,world) {
    const original = tab.viewport();
    const root = '#tc-place-dialog';
    const picker = root+'[open]';
    const input = picker+' input';
    const analyzer = '.tc-place:has(select[name=world])';
    const market = '.tc-market-bar .tc-place';
    const visible = selector=>tab.waitForSelector(selector,{visible:true,timeout:6000});
    const closed = ()=>tab.waitForSelector(root,{hidden:true,timeout:3000});
    const value = field=>tab.$eval(field+' select',n=>n.value);
    const open = async (field,touch=false)=>{
        await visible(field);
        if (touch) await tab.tap(field);
        else await tab.click(field);
        await visible(picker);
        assert.equal(await tab.$eval(field,n=>n.getAttribute('aria-expanded')),'true');
    };
    const directories = ()=>tab.evaluate(()=>performance.getEntriesByType('resource')
        .filter(e=>new URL(e.name).pathname==='/api/v1/world_data').length);
    const pickerFiles = ()=>tab.evaluate(()=>performance.getEntriesByType('resource')
        .map(e=>new URL(e.name).pathname)
        .filter(name=>name.endsWith('/workspace-controls/worlds.html')).sort());
    const mobile = async width=>{
        await tab.goto('about:blank');
        await tab.setViewport({width,height:width===320?592:820,hasTouch:true,isMobile:true});
        await visit('/fc-crafting-analyzer/'+world+'?q=Iron');
        await tab.waitForSelector(analyzer);
        await tab.$eval(analyzer,n=>{n.closest('details')?.setAttribute('open','');});
        await visible(analyzer);
        assert.equal(await directories(),0,'The initial analyzer does not fetch a world directory');
        assert.deepEqual(await pickerFiles(),[],'The closed picker should not need its dialog template');
        assert.equal(await tab.$('link[href*="workspace-worlds.css"]'),null);
        await tab.addScriptTag({path:require.resolve('axe-core/axe.min.js')});
        const labels = ()=>tab.evaluate(async()=>{
            const results=await axe.run(document,{runOnly:['label-content-name-mismatch','nested-interactive','button-name']});
            return results.violations.flatMap(v=>v.nodes.map(n=>[v.id,n.target]));
        });
        assert.deepEqual(await labels(),[],'The trigger must announce the displayed choice');
        const from = tab.url();
        await tab.waitForSelector('#tc-filters[data-live]');
        const shell = await tab.$('#ultros-workspace');
        // The picker's own select and the page's heading both name the world.
        const arrived = (name,message) => tab.waitForFunction((field,name)=>
            document.querySelector('#tc-analysis h1 span')?.textContent===name &&
            document.querySelector(field+' select')?.value===name,{timeout:20000},analyzer,name)
            .catch(()=>assert.fail(message+': '+tab.url()));
        await open(analyzer,true);
        assert.ok(await tab.$eval(picker,d=>{
            const r=d.getBoundingClientRect();
            return document.activeElement!==d.querySelector('input') &&
                r.left>=-1 && r.right<=innerWidth+1 && Math.abs(r.bottom-innerHeight)<2 &&
                d.scrollWidth<=d.clientWidth+1 &&
                [...d.querySelectorAll('button')].every(b=>!b.getClientRects().length ||
                    (b.getBoundingClientRect().height>=43 && b.scrollWidth<=b.clientWidth+1));
        }),'The sheet and its touch controls should fit without opening the keyboard');
        assert.equal(await tab.$eval(picker+' .wp-grid [aria-current]',b=>b.textContent),world);
        assert.equal(await tab.$(picker+' .wp-scope'),null);
        assert.deepEqual(await labels(),[],'Only the relevant, named choices are interactive');
        const region = picker+' .wp-tab:first-child';
        const tapEntry = async level=>{
            const selector = picker+' [data-level="'+level+'"][data-shown] button'+
                (level===2?':not([aria-current])':':not([aria-pressed=true])');
            await visible(selector);
            const label=await tab.$eval(selector,n=>[...n.childNodes].find(child=>child.nodeType===Node.TEXT_NODE).textContent);
            await tab.tap(selector);
            return label;
        };
        await tab.tap(region);
        const area = await tapEntry(0);
        assert.equal(await tab.$eval(region+' strong',n=>n.textContent),area);
        const dc = picker+' [data-level="1"][data-shown] button';
        await visible(dc);
        const center=await tab.$eval(dc,n=>[...n.childNodes].find(child=>child.nodeType===Node.TEXT_NODE).textContent);
        await tab.tap(dc);
        assert.equal(await tab.$eval(picker+' .wp-tab:last-child strong',n=>n.textContent),center);
        const next = await tapEntry(2);
        await closed();
        await arrived(next,'Choosing a world applies it');
        assert.notEqual(tab.url(),from);
        assert.ok(await shell.evaluate(n=>n.isConnected),'The document stays while the world changes');
        await shell.dispose();
        await tab.waitForFunction(selector=>document.activeElement===document.querySelector(selector),{},analyzer);
        await open(analyzer,true);
        assert.deepEqual(await tab.$$eval(picker+' .wp-current > :not(:first-child)',nodes=>nodes.map(n=>n.textContent)),
            [area,center,next]);
        assert.equal(await directories(),1,'Reopening the sheet reuses the directory');
        assert.deepEqual(await pickerFiles(),['/static/workspace-controls/worlds.html']);
        const y = await tab.$eval(input,n=>n.getBoundingClientRect().top);
        await tab.type(input,'no-match-777');
        assert.match(await tab.$eval(picker+' [role=status]',n=>n.innerText),/No matches/);
        assert.equal(await tab.$eval(input,n=>n.getBoundingClientRect().top),y);
        await tab.tap(picker+' [aria-label="Clear search"]');
        // Some mobile browsers resize the visual viewport alone when
        // the keyboard appears. Simulate that without a real IME.
        await tab.evaluate(()=>{
            Object.defineProperty(visualViewport,'height',{configurable:true,value:285});
            visualViewport.dispatchEvent(new Event('resize'));
        });
        await tab.type(input,world);
        await visible(picker+' .wp-list button');
        assert.ok(await tab.$eval(picker,d=>{
            const top=d.querySelector('input').getBoundingClientRect().top;
            const bottom=d.querySelector('.wp-list button').getBoundingClientRect().bottom;
            return top>=0 && bottom<=visualViewport.height+1;
        }),'Search and its first result must fit above the on-screen keyboard');
        await tab.evaluate(()=>{
            delete visualViewport.height;
            visualViewport.dispatchEvent(new Event('resize'));
        });
        await tab.tap(picker+' .wp-list button');
        await closed();
        await arrived(world,'A searched world applies too');
        assert.equal(await tab.$eval('#tc-analysis input[name=q]',n=>n.value),'Iron');
        await tab.waitForSelector('#tc-runtime');
        await open(analyzer,true);
        await tab.type(input,next);
        await tab.tap(picker+' .wp-list button');
        await closed();
        await arrived(next,'Another world applies');
        await visible(analyzer);
        assert.ok(await tab.$$eval('#tc-analysis .tc-section-tabs a:not([aria-current=true])',
            (links,expected)=>links.length>0 && links.every(a=>decodeURIComponent(a.pathname).endsWith('/'+expected)),next));
        assert.equal(await tab.$eval('#tc-stock-scan',n=>new URL(n.dataset.endpoint,location.href).searchParams.get('world')),next);
        await tab.waitForSelector('#tc-analysis .tc-title button[aria-haspopup=dialog]',{visible:true});
        await tab.click('#tc-analysis .tc-title button[aria-haspopup=dialog]');
        await visible('#tc-views [name=view-market]');
        assert.equal(await tab.$eval('#tc-views [name=view-market] option[value=pin]',o=>o.label),'Always '+next);
        await tab.keyboard.press('Escape');
        await tab.goBack();
        await tab.waitForFunction((sel,world)=>document.querySelector(sel+' select')?.value===world,{},analyzer,world);
    };
    try {
        await mobile(320);
        await mobile(390);
        await tab.goto('about:blank');
        await tab.setViewport({width:1366,height:860});
        await visit('/item/'+world+'/5057?quality=hq');
        await tab.waitForSelector('#tc-runtime');
        await visible(market);
        const groups=await tab.$$eval(market+' optgroup',g=>g.length);
        await tab.focus(market);
        await tab.keyboard.press('Enter');
        await visible(picker);
        assert.equal(await tab.$$eval(picker+' .wp-column',cols=>cols.filter(n=>n.getClientRects().length).length),3);
        // A touch-capable desktop may initially focus Close to avoid opening the keyboard.
        await tab.focus(input);
        await tab.keyboard.press('ArrowDown');
        assert.ok(await tab.$eval(picker+' .wp-grid [aria-current]',n=>document.activeElement===n));
        await tab.keyboard.press('ArrowLeft');
        assert.ok(await tab.$eval(picker+' [data-level="1"] [aria-pressed=true]',n=>document.activeElement===n));
        await tab.keyboard.press('Escape');
        await closed();
        // A cached import can resolve before the browser has delivered
        // the previous close event. Reopening must keep every keystroke.
        await tab.keyboard.type(world);
        await visible(picker+' .wp-list button');
        assert.equal(await tab.$eval(input,n=>n.value),world);
        await tab.keyboard.press('Enter');
        await closed();
        assert.equal(await value(market),world);
        await open(market);
        const oldPicker=await tab.$(picker);
        await oldPicker.evaluate((dialog,world)=>{
            dialog.close();
            const trigger=document.activeElement;
            for (const key of world) trigger.dispatchEvent(new KeyboardEvent('keydown',{key,bubbles:true}));
        },world);
        await visible(picker+' .wp-list button');
        assert.equal(await tab.$eval(input,n=>n.value),world);
        assert.equal(await tab.$eval(picker+' [role=status]',n=>n.innerText),'1 match');
        assert.ok(await oldPicker.evaluate(async dialog=>{
            const search=dialog.querySelector('input');
            search.value='a';
            search.dispatchEvent(new Event('input'));
            await Promise.resolve();
            return !dialog.isConnected && dialog.querySelector('.wp-results').hidden;
        }),'Closed dialogs should drop their signal listeners');
        await oldPicker.dispose();
        await tab.click(picker+' [aria-label="Clear search"]');
        const center=await tab.$eval(picker+' [data-level="1"] [aria-pressed=true]',n=>n.textContent);
        const [doc]=await Promise.all([tab.waitForNavigation(),tab.click(picker+' .wp-scope:last-child')]);
        assert.equal(doc,null,'Changing item market should keep the document');
        await visible(market);
        assert.equal(await value(market),center);
        assert.equal(await tab.$$eval(market+' optgroup',g=>g.length),groups);
        assert.equal(new URL(tab.url()).searchParams.get('quality'),'hq');
        await open(market);
        assert.equal(await tab.$eval(picker+' .wp-scope[aria-current]',n=>n.textContent),'All of '+center);
        await tab.click(picker+' .wp-head .wp-close');
        await closed();
        await tab.goBack();
        await tab.waitForFunction((sel,world)=>document.querySelector(sel+' select')?.value===world,{},market,world);
        await tab.click('.tc-world');
        const home='#tc-world-form .tc-place:has([name=home])';
        await open(home);
        const defaults=()=>tab.$$eval('#tc-world-form select',fields=>fields.map(f=>f.value));
        const saved=await defaults();
        await tab.keyboard.press('Escape');
        await closed();
        assert.ok(await tab.$eval(home,n=>document.activeElement===n && !!n.closest('dialog[open]')));
        await open(home);
        await tab.type(input,world);
        await tab.keyboard.press('Enter');
        await closed();
        assert.ok(await tab.$eval(home,n=>document.activeElement===n && !!n.closest('dialog[open]')));
        await open('#tc-world-form .tc-place:has([name=zone])');
        await tab.click(picker+' .wp-reset');
        await closed();
        assert.equal(await tab.$eval('#tc-world-form [name=zone]',n=>n.value),'');
        assert.equal(await directories(),1,'Market defaults and item prices share a directory');
        await tab.keyboard.press('Escape');
        await tab.waitForSelector('#tc-worlds',{hidden:true});
        await Promise.all([
            tab.waitForResponse(r=>shard.args(r.request(),'market-defaults')?.[0]===true,{timeout:6000}),
            tab.click('.tc-world'),
        ]);
        await visible(home);
        assert.deepEqual(await defaults(),saved,'Closing Market defaults discards unsaved picks');
        const trigger=await tab.$('.tc-world');
        await tab.click('#tc-world-form button');
        await tab.waitForFunction(()=>!document.querySelector('#tc-worlds'),{timeout:6000});
        assert.ok(await trigger.evaluate(n=>n.isConnected),'Saving unchanged defaults should keep the current page');
        await trigger.dispose();
        await visit('/flip-finder/'+world+'?scan=all');
        const source='.tc-place:has([name=source])';
        await tab.waitForSelector(source);
        await tab.$eval(source,n=>{for(let p=n;p;p=p.parentElement) if(p.matches('details')) p.open=true;});
        await open(source);
        await tab.type(input,world);
        assert.equal(await tab.$$eval(picker+' .wp-list strong',(nodes,world)=>nodes.some(n=>n.textContent===world),world),false);
        await tab.click(picker+' .wp-reset');
        await closed();
        assert.equal(await value(source),'');
        // Cancel while the directory is still on the wire. A late
        // response must not steal focus or open a dialog on another form.
        await visit('/item/'+world+'/5057');
        await visible(market);
        await tab.evaluate(()=>{
            const original = window.fetch;
            window.fetch=(url,...args)=>{
                if(url!=='/api/v1/world_data')return original(url,...args);
                return new Promise(resolve=>{ window.resumeDirectory=()=>resolve(original(url,...args)); });
            };
        });
        await tab.focus(market);
        await tab.keyboard.press('Enter');
        await tab.waitForFunction(()=>!!window.resumeDirectory);
        await tab.keyboard.press('Escape');
        assert.ok(await tab.$eval(market,n=>document.activeElement===n && !n.hasAttribute('aria-busy')));
        await Promise.all([tab.waitForResponse(r=>r.url().endsWith('/api/v1/world_data')),
            tab.evaluate(()=>window.resumeDirectory())]);
        assert.equal(await tab.$(picker),null);
        await open(market);
        await tab.keyboard.press('Escape');
        await closed();

        // If the catalogue fails, the same labeled field must be usable.
        await visit('/item/'+world+'/5057');
        await visible(market);
        await tab.evaluate(()=>{
            const original = window.fetch;
            window.fetch=(url,...args)=>url==='/api/v1/world_data' ? Promise.resolve(new Response('',{status:503})) : original(url,...args);
        });
        await tab.click(market);
        await tab.waitForSelector('.tc-market-bar select[data-place]:not([inert])',{visible:true});
        assert.equal(await tab.$(market),null);
        await visible('.tc-market-bar button');

        // With scripting off, the form itself carries both parent names.
        await tab.goto('about:blank');
        await tab.setViewport({width:390,height:844,hasTouch:true,isMobile:true});
        await tab.setJavaScriptEnabled(false);
        await visit('/fc-crafting-analyzer/'+world+'?q=Iron');
        const native='#tc-analysis select[name=world]';
        await visible(native);
        assert.equal(await tab.$(analyzer),null);
        const next=await tab.$eval(native,select=>{
            const group=select.selectedOptions[0].closest('optgroup');
            if (!group || !/^.+ · .+$/.test(group.label)) return null;
            return [...select.options].find(o=>o.parentElement!==group)?.value;
        });
        assert.ok(next,'Fallback groups should show region and data center');
        await tab.select(native,next);
        const [response]=await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),
            tab.tap('#tc-filters .tc-bar-go')]);
        assert.equal(response.status(),200);
        assert.equal(await tab.$eval('#tc-analysis h1 span',n=>n.textContent),next);
        assert.equal(await tab.$eval('#tc-analysis input[name=q]',n=>n.value),'Iron');
    } finally {
        await tab.setJavaScriptEnabled(true);
        await tab.goto('about:blank');
        await tab.setViewport(original);
    }
};
