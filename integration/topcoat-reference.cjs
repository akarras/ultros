const assert=require('node:assert/strict');
const {join}=require('node:path');

// Only public reads. No cookies or login are needed for the API.
module.exports=async function reference(browser,base,artifacts){
    assert.ok(['localhost','127.0.0.1','[::1]'].includes(base.hostname));
    const context=await browser.createBrowserContext();
    const page=await context.newPage();
    const requested=[],errors=[];
    page.on('request',r=>requested.push(new URL(r.url()).pathname));
    page.on('pageerror',e=>errors.push(e.message));
    page.setDefaultTimeout(15000);
    const visit=async path=>{
        const resp=await page.goto(new URL(path,base).href,{waitUntil:'domcontentloaded',timeout:60000});
        assert.equal(resp.status(),200,path);
        assert.equal(resp.headers()['x-ultros-renderer'],'server',path);
        await page.waitForSelector('#tc-reference');
    };
    const nav=async sel=>Promise.all([page.waitForNavigation({waitUntil:'domcontentloaded'}),page.click(sel)]);
    const snap=async name=>{
        assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1),name);
        await page.screenshot({path:join(artifacts,'reference-'+name+'.png')});
    };
    const run=async (method,path)=>{
        const resp=page.waitForResponse(r=>r.request().method()===method&&new URL(r.url()).pathname===path);
        await page.click('#tc-runner button[type=submit]');
        assert.equal((await resp).status(),200);
        await page.waitForFunction(()=>document.querySelector('#tc-result-status')?.textContent.startsWith('200'));
        assert.ok(await page.$eval('#tc-payload',node=>node.innerText.length>1));
    };
    try{
        await page.setCookie(...Object.entries({TOPCOAT:'1',theme_mode:'dark',theme_palette:'ishgard',HIDE_ADS:'true'})
            .map(([name,value])=>({name,value,url:base.href})));
        await page.setViewport({width:1440,height:900});
        const doc=await (await fetch(new URL('/openapi.json',base))).json();
        const count=Object.values(doc.paths).flatMap(row=>Object.keys(row)).length;
        await page.setJavaScriptEnabled(false);
        await visit('/api-docs');
        assert.equal(await page.$$eval('#tc-api-index a',a=>a.length),count);
        assert.match(await page.$eval('#tc-command',n=>n.innerText),/listings\/Gilgamesh\/46010/);
        await snap('index');
        await page.type('#tc-reference [name=q]','itemid');
        await nav('#tc-reference .tc-lookup button');
        const found=await page.$$eval('#tc-api-index a',a=>a.length);
        assert.ok(found>0&&found<count);
        await nav('#tc-reference a[href="?section=models"]');
        assert.equal(await page.$$eval('#tc-api-index a',a=>a.length),Object.keys(doc.components.schemas).length);
        await nav('#tc-api-index a[href*="model=ActiveListing#"]');
        assert.match(await page.$eval('#tc-reference-detail',n=>n.innerText),/price_per_unit/);
        await visit('/api-docs?lang=ja&q=itemid&op=getItemListings');
        const localeLinks = await page.$$eval(
            '#tc-reference .tc-tabs a, #tc-reference .tc-lookup a, #tc-operation .tc-schema a',
            links=>links.map(link=>new URL(link.href).searchParams.get('lang')));
        assert.ok(localeLinks.length>=4 && localeLinks.every(lang=>lang==='ja'));
        await page.setJavaScriptEnabled(true);
        await visit('/api-docs?model=ActiveListing');
        assert.ok(!requested.some(p=>p.endsWith('/workspace-reference.js')));
        await visit('/api-docs?op=connectRealtimeEvents');
        assert.match(await page.$eval('#tc-command',n=>n.innerText),/msg_type: "Listings"/);
        assert.equal(await page.$('#tc-runner button[type=submit]'),null);
        await visit('/api-docs?op=searchUltros');
        await page.waitForSelector('#tc-runner button[type=submit]',{visible:true});
        await page.$eval('#tc-runner [data-param=q]',input=>input.select());
        await page.type('#tc-runner [data-param=q]','   ');
        await page.click('#tc-runner button[type=submit]');
        assert.match(await page.$eval('#tc-result-status',n=>n.innerText),/valid q/);
        assert.ok(!requested.includes('/api/v1/search'));
        await visit('/api-docs?op=getItemListings');
        const item='[data-param=itemid]';
        await page.waitForSelector('#tc-runner button[type=submit]',{visible:true});
        await page.$eval(item,n=>n.select());
        await page.type(item,'5057');
        const path='/api/v1/listings/Gilgamesh/5057';
        assert.ok((await page.$eval('#tc-command',el=>el.innerText)).includes(path));
        assert.ok(!requested.includes(path));
        await run('GET',path);
        await snap('get');
        await page.setViewport({width:320,height:830});
        await visit('/api-docs?op=postSparklines#tc-reference-detail');
        await page.waitForSelector('#tc-runner button[type=submit]',{visible:true});
        await snap('mobile');
        await page.$eval('#tc-runner textarea',n=>n.select());
        await page.type('#tc-runner textarea','{');
        // On narrow displays the pinned navigation can cover the submit button.
        await page.$eval('#tc-runner button[type=submit]',n=>n.scrollIntoView({block:'center'}));
        await page.click('#tc-runner button[type=submit]');
        assert.match(await page.$eval('#tc-result-status',n=>n.innerText),/valid JSON/);
        const post='/api/v1/sparklines/Gilgamesh';
        assert.ok(!requested.includes(post));
        await page.type('#tc-runner textarea','"items":[[5057,false]]}');
        await run('POST',post);
        await snap('post');
        if(process.env.TEST_PRICING==='1') {
            for(const [id,resource] of [['postFloorHistoryBatch','floor_history'],['postResaleQuality','resale_quality']]){
                await visit('/api-docs?op='+id);
                await page.waitForSelector('#tc-runner button[type=submit]',{visible:true});
                await run('POST','/api/v1/'+resource+'/Gilgamesh');
            }
        }
        assert.deepEqual(requested.filter(p=>/\.wasm$|\.rkyv$/.test(p)||p==='/openapi.json'),[]);
        assert.deepEqual(errors,[]);
        console.log('Topcoat API catalogue, no-JS search, model links and public requests passed');
    }finally{await context.close();}
};
