const assert=require('node:assert/strict');
const {join}=require('node:path');

module.exports=async function inventory(browser,base,world,artifacts){
    const context=await browser.createBrowserContext();
    const page=await context.newPage();
    const errors=[],requests=[];
    const key='ultros.craft.on_hand.v1';
    const editor='.tc-stock-dialog';
    const visible=async sel=>page.waitForSelector(sel,{visible:true});
    const click=async sel=>{
        await visible(sel);
        await page.$eval(sel,n=>n.scrollIntoView({block:'center'}));
        await page.click(sel);
    };
    const visit=async path=>{
        const response=await page.goto(new URL(path,base).href,{waitUntil:'domcontentloaded',timeout:60000});
        assert.equal(response.status(),200);
        assert.equal(response.headers()['x-ultros-renderer'],'server',path);
    };
    const snap=async name=>{
        assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1),name);
        await page.screenshot({path:join(artifacts,'inventory-'+name+'.png')});
    };
    const stored=()=>page.evaluate(k=>JSON.parse(localStorage[k]||'{}'),key);
    const item='/item/'+world+'/5057?view=verdicts';
    const start='#tc-stock-craft [data-stock-start]';
    const cost=()=>page.$eval('#tc-craft-quote dd',d=>Number(d.innerText.replace(/[^0-9]/g,'')));
    page.on('pageerror',e=>errors.push(e.message));
    page.on('request',r=>requests.push({url:new URL(r.url()),body:r.postData()}));
    const scans=()=>requests.filter(r=>r.url.pathname==='/market-beta/pricing');
    page.setDefaultTimeout(30000);
    try{
        await page.setCookie(...Object.entries({TOPCOAT:'1',theme_mode:'dark',theme_palette:'ishgard',HIDE_ADS:'true',HOME_WORLD:world})
            .map(([name,value])=>({name,value,url:base.href})));
        await page.setViewport({width:320,height:820});
        await visit('/item/'+world+'/5111');
        await visible('#overview [data-stock-open]');
        assert.ok(!requests.some(r=>r.url.pathname.endsWith('workspace-inventory.js')));
        // Without saved stock even a pricing tool skips the editor. A
        // genuine storage event from another tab must still enable it.
        const other=await context.newPage();
        try {
            await other.goto(new URL('/recipe-analyzer/'+world,base).href,{waitUntil:'domcontentloaded',timeout:90000});
            await other.waitForSelector('#tc-stock-scan [data-stock-open]',{visible:true});
            assert.ok(!await other.evaluate(()=>performance.getEntriesByType('resource')
                .some(entry=>entry.name.includes('/workspace-inventory.js'))));
            await page.evaluate(k=>localStorage.setItem(k,'{"5111":1}'),key);
            await other.waitForSelector('#tc-stock-scan [data-stock-start]',{visible:true});
            assert.equal(await other.$eval('#tc-stock-scan [data-stock-open]',n=>n.textContent),'On hand · 1');
        } finally {
            await other.close();
            await page.evaluate(k=>localStorage.removeItem(k),key);
            await page.bringToFront();
        }
        await click('#overview [data-stock-open]');
        const ore=editor+' [data-item="5111"]';
        await visible(ore);
        await page.type(ore,'2');
        assert.equal(await page.$eval(editor+' [role=status]',s=>s.textContent),'1 unsaved change');
        await snap('ore');
        await click(editor+' button[type=submit]');
        assert.deepEqual(await stored(),{5111:2});
        await visit(item);
        await visible(start);
        const before=await cost();
        await click(start);
        await visible(editor+' .tc-controls button');
        assert.equal(scans().length,0,'No private calculation until opt-in');
        assert.match(await page.$eval(editor,n=>n.innerText),/1 saved material quantity/);
        assert.ok(await page.$eval(editor+' form',n=>n.hidden));
        await click(editor+' .tc-controls button');
        await visible('#tc-craft-quote[data-included=true]');
        const craftUrl=await page.$eval('#tc-craft-quote a',a=>a.href);
        assert.equal(new URL(craftUrl).searchParams.get('stock'),'1');
        assert.ok(!craftUrl.includes('5111'),'The recipe link must never expose inventory');
        const after=await cost();
        assert.ok(after<before,'Using two of three Iron Ore should reduce crafting cost');
        const [address,stock]=JSON.parse(scans()[0].body).args;
        assert.match(address,/^\/market-beta\/inventory\/craft\?/);
        assert.deepEqual(JSON.parse(stock),{5111:2});
        assert.ok(!address.includes('5111'));
        assert.ok(!scans()[0].url.search.includes('5111'));
        assert.deepEqual(await stored(),{5111:2});
        await snap('verdict');
        await click(start);
        assert.equal(await cost(),before);
        await page.setViewport({width:1440,height:910});
        const scan='/recipe-analyzer/'+world+'?q=Iron+Ingot&suspicious=1';
        await visit(scan);
        const row='#tc-trades tr:has(a[href^="/recipe/43?"])';
        const plan=()=>page.$eval(row+' td:last-child a',a=>Object.fromEntries(new URL(a.href).searchParams));
        const readCost=()=>page.$eval(row,r=>Number(r.cells[1].innerText.replace(/[^0-9]/g,'')));
        const priced=process.env.TEST_PRICING==='1'&&await page.$(row);
        const full=priced?await readCost():null;
        if(priced){
            const options=await plan();
            assert.equal(options.world,world);
            assert.equal(options['buy-scope'],'datacenter');
            assert.equal(options.stock,undefined);
        }
        await Promise.all([page.waitForNavigation({waitUntil:'domcontentloaded'}), click('#tc-stock-scan [data-stock-start]')]);
        await visible('#tc-stock-results #tc-results');
        assert.equal(new URL(page.url()).searchParams.get('on-hand'),'1');
        if(priced){
            const partial=await readCost();
            assert.ok(partial<full);
            const options=await plan();
            assert.equal(options.stock,'1');
            assert.equal(options.owned,undefined,'Inventory quantities stay in the browser');
            const csv=await page.evaluate(async key=>{
                const target=new URL(document.querySelector('#tc-stock-scan').dataset.endpoint,location.origin);
                target.pathname+='.csv';
                const res=await fetch(target,{method:'POST',headers:{'Content-Type':'application/json'},body:localStorage[key]});
                return [res.status,res.headers.get('cache-control'),await res.text()];
            },key);
            assert.equal(csv[0],200);
            assert.match(csv[1],/no-store/);
            const line=csv[2].split('\n').find(line=>line.includes('/5057'));
            assert.ok(line?.includes(','+partial+','),line);
            assert.equal(await page.evaluate(async()=> (await fetch(document.querySelector('#tc-results .tc-export-all').href)).status),400);
            await visible('#tc-results .tc-csv');
            await click('#tc-results [popovertarget="tc-columns"]');
            await visible('#tc-columns');
            await page.keyboard.press('Escape');
            console.log('On-hand calculation matched CSV, Iron Ingot',full,'=>',partial);
        }
        await snap('analyzer');
        await visit('/fc-crafting-analyzer/'+world+'?on-hand=1');
        await visible('#tc-stock-results #tc-results');
        await click('#tc-stock-scan [data-stock-open]');
        await visible(ore);
        await page.$eval(ore,el=>el.select());
        await page.type(ore,'7');
        await page.evaluate(k=>localStorage[k]='{"5111":5}',key);
        await click(editor+' button[type=submit]');
        assert.match(await page.$eval(editor+' [role=status]',e=>e.innerText),/Another tab/);
        assert.deepEqual(await stored(),{5111:5});
        assert.deepEqual(errors,[]);
        assert.deepEqual(requests.filter(r=>/\.wasm$|\.rkyv$/.test(r.url.pathname)),[]);
        console.log('Topcoat on-hand edits, shared stock, craft savings and conflict checks passed');
    }catch(error){
        console.error('Stock step',new URL(page.url()).pathname,await page.$eval('#tc-stock-note',n=>n.textContent).catch(()=>''),errors);
        throw error;
    }finally{await context.close();}
};
