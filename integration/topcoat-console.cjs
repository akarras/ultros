'use strict';
// Local, in-memory HTTP fixtures only, even when the caller has set BASE_URL.
// All commands must remain intercepted and must never reach a real operator.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const puppeteer = require('puppeteer');
const folder = path.join(__dirname,'../ultros/src/topcoat/rollout');
const files = new Map([['/topcoat','dashboard.html'],['/topcoat/dashboard.js','dashboard.js'],['/topcoat/dashboard.css','dashboard.css']]);
const out = path.join(__dirname,'artifacts','topcoat-confidence');
const origin = 'https://operator.invalid';
const token = 'local-dashboard-fixture-not-a-credential';
const names = ['Item pages','Item Explorer','Lists','Home','Retainers','Flip Finder','Vendor Resale','Recipes','Leves','Ventures','Scrips','Trends','Vendor Sell','FC Crafting'];
const tools = ['item','explorer','lists','home','retainers','flip-finder','vendor-resale','recipe-analyzer','leve-analyzer','venture-analyzer','scrip-sources','trends','vendor-sell','fc-crafting-analyzer'];
const snapshot = {
    release:null, can_start:false, host:'cookie',now:1782000000,local_revision:null,
    plan:{revision:0,rules:[]},tools:tools.map((tool,i)=>({tool,name:names[i],active:false})),
    gaps:['Pages in languages other than English.','Some advanced analyzer filters, saved views and grid controls.','Trips with over 1,024 distinct items or very large markets, and conflicting offline list edits.'],
    counts:[['item','classic','complete',7750],['item','candidate','complete',7000],['item','labs','complete',121],
        ['item','labs','full',8],['item','labs','fallback',5],['item','labs','locale',2],['item','classic','dropped',2],
        ['item','classic','error',3],['lists','labs','complete',48],['labs','preference','join',20],['labs','preference','leave',2]]
        .map(([tool,source,outcome,events])=>({tool,source,outcome,events,bytes:events*(source==='labs'?39000:72000),elapsed_us:events*13500})),
    arms:[]
};

// Exercise the real IntersectionObserver and streamed/replaced markup without
// ever mounting a study endpoint on the application.
async function checkMeasurement(browser) {
    const page=await browser.newPage();
    const script=fs.readFileSync(path.join(__dirname,'../ultros-frontend/ultros-app/src/item-ready.js'),'utf8');
    const wire=[];
    let markup;
    await page.setRequestInterception(true);
    page.on('request',req=>{
        if(req.isNavigationRequest() && req.url()===origin+'/item/Gilgamesh/5057') {
            return req.respond({contentType:'text/html',body:'<!doctype html><script>'+script+'</script>'+markup});
        }
        if(req.url()===origin+'/market-beta/item-ready') {
            wire.push({url:req.url(),method:req.method(),referrer:req.headers().referer,body:JSON.parse(req.postData())});
            return req.respond({status:204});
        }
        return req.abort();
    });
    try {
        for(const result of ['price','empty']) {
            markup='<div id="placeholder"><span data-ultros-result="price" hidden>123</span></div>';
            await page.goto(origin+'/item/Gilgamesh/5057');
            const report=page.waitForResponse(r=>r.url()===origin+'/market-beta/item-ready',{timeout:8000});
            await page.evaluate(type=>{
                const replacement=document.createElement('div');
                const marker=document.createElement('span');
                marker.dataset.ultrosResult=type;
                marker.textContent=type==='price'?'999 gil':'No listings';
                replacement.append(marker);
                document.querySelector('#placeholder').replaceWith(replacement);
            },result);
            await report;
            assert.equal(wire.length,1);
            const event=wire.pop();
            assert.equal(event.method,'POST');
            assert.ok(!event.referrer, 'No referring URL may reach the measurement endpoint');
            assert.deepEqual(Object.keys(event.body).sort(),['ms','result']);
            assert.equal(event.body.result,result);
            assert.ok(Number.isInteger(event.body.ms)&&event.body.ms>=0);
        }
    } finally { await page.close(); }
}

async function run() {
    const browser=await puppeteer.launch({headless:true,executablePath:process.env.PUPPETEER_EXECUTABLE_PATH || undefined,
        args:['--host-resolver-rules=MAP * ~NOTFOUND','--disable-background-networking']});
    try {
        const page=await browser.newPage(), errors=[], writes=[];
        const screenshot=name=>page.screenshot({path:path.join(out,name+'.png'),fullPage:true});
        const fits=async()=>assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),
            'The console must not cause horizontal scrolling');
        const visible=selector=>page.waitForSelector(selector,{visible:true,timeout:5000});
        const disabled=selector=>page.$eval(selector,el=>el.disabled);
        const text=selector=>page.$eval(selector,el=>el.textContent);
        page.on('pageerror',e=>errors.push(e.message));
        await page.setRequestInterception(true);
        page.on('request',req=>{
            const url=new URL(req.url());
            if(url.origin!==origin) {errors.push('external request');return req.abort();}
            if(files.has(url.pathname)){
                const file=files.get(url.pathname);
                const contentType={html:'text/html; charset=utf-8',css:'text/css',js:'text/javascript'}[file.split('.')[1]];
                return req.respond({contentType,body:fs.readFileSync(path.join(folder,file)),
                    headers:{'content-security-policy':"default-src 'none'; connect-src 'self'; style-src 'self'; script-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'"}});
            }
            if (url.search) errors.push('credential or query in URL');
            if(req.headers().authorization!=='Bearer '+token) return req.respond({status:401});
            if(url.pathname==='/topcoat/api/state') return req.respond({contentType:'application/json',body:JSON.stringify(snapshot)});
            if(url.pathname==='/topcoat/api/change') {
                writes.push(JSON.parse(req.postData()));
                return req.respond({status:409,body:'Another operator changed this plan.'});
            }
            return req.respond({status:404});
        });
        fs.mkdirSync(out,{recursive:true});
        await page.setViewport({width:1366,height:930});
        await page.goto(origin+'/topcoat');
        await page.type('#token',token);
        await page.keyboard.press('Enter');
        await visible('#console');
        assert.match(await text('#lock-title'),/locked/);
        assert.match(await text('#details'),/5Other fallback/);
        assert.ok(await disabled('#apply'));
        assert.ok(await disabled('#stop-all'));
        assert.deepEqual(await page.$$eval('#legend span:not([hidden])',els=>els.map(el=>el.textContent)),['1% Topcoat','99% Classic']);
        await page.select('#mode','ab');
        await page.$eval('#percent',el=>{el.value='10';el.dispatchEvent(new Event('input',{bubbles:true}));});
        assert.match(await text('#legend'),/5% Topcoat5% Classic control90% Outside test/);
        assert.match(await text('#target'),/906 per group.*18,120 eligible browsers/);
        assert.match(await text('#activity'),/Classic14,750/);
        assert.match(await text('#volume'),/7,000 qualifying Classic page loads.*Repeat visits count/);
        await page.$eval('#config',form=>form.requestSubmit());
        assert.equal(writes.length,0);
        assert.equal(await page.evaluate(()=>[...Object.values(localStorage),...Object.values(sessionStorage)].length),0);
        await screenshot('console-locked-desktop');
        await page.click('[data-tool="lists"]');
        assert.equal(await text('#heading'),'Lists');
        assert.match(await text('#activity'),/48/);
        await page.click('summary');await fits();
        await page.click('summary');
        for(const width of [320,390,670,740,915,970,1366]) {
            await page.setViewport({width,height:850});
            await fits();
            if(width===390) {
                await page.select('#switch','item');
                await screenshot('console-locked-phone');
            }
        }
        snapshot.can_start=true;snapshot.release='fixture';snapshot.local_revision=snapshot.plan.revision=5;
        snapshot.tools[0].active=true;
        snapshot.plan.rules.push({tool:'item',mode:'ab',percent:20,start:snapshot.now-86400,end:snapshot.now+86400,study:'fixture',
            sizing:{baseline_tenths:800,gain_tenths:70}});
        snapshot.arms=['control','variant'].map((arm,i)=>({study:'fixture',arm,assigned:600+i,reported:590,ready:480+20*i,hidden:3,timeout:6,median_ms:1829-i*200,
            observed:599,delivered:594,failed:2,fallbacks:3,median_origin_ms:13.3+i}));
        await page.click('#refresh');await visible('#experiment');
        assert.ok(await disabled('#percent'));
        assert.ok(await disabled('#gain'));
        assert.ok(await disabled('#apply'));
        assert.match(await text('#results'),/80\.0%/);
        assert.ok(!(await text('#results')).includes('95% interval'));
        await fits();await screenshot('console-experiment-fixture');
        await page.setViewport({width:320,height:850});await fits();
        await page.setViewport({width:1366,height:930});
        await page.click('#stop');await visible('#confirm');
        await page.keyboard.press('Escape');
        assert.equal(writes.length,0);
        await page.click('#stop-all');await page.click('#commit');
        await visible('#error');
        assert.deepEqual(writes,[{revision:5,edit:{action:'stop_all'}}]);
        snapshot.tools[0].active=false;
        snapshot.now+=86401;
        const refreshResults=async expected=>{
            await page.click('#refresh');
            await page.waitForFunction(s=>document.querySelector('#results').textContent.includes(s),{timeout:5000},expected);
            if(expected!=='95% interval') assert.ok(!(await text('#results')).includes('95% interval'));
        };
        await refreshResults('95% interval');
        // 480/600 vs 500/601, checked independently by inverting the score tests.
        assert.match(await text('#results'),/B minus A was 3\.19 percentage points.*-1\.19 to 7\.57 points/);
        const study=snapshot.plan.rules[0], original=snapshot.arms[1];
        snapshot.arms[1]={...original,assigned:900,reported:885,ready:750,observed:899,delivered:894};
        await refreshResults('differs substantially from 50/50');
        snapshot.arms[1]=original;
        study.stopped=true;
        await refreshResults('Ended manually');
        study.stopped=false;
        const end=snapshot.now;
        snapshot.now=study.start+35*86400;
        await refreshResults('outside the retention period');
        snapshot.now=end;
        const sizing=study.sizing;
        study.mode='aa';delete study.sizing;
        await refreshResults('Both groups use Classic');
        assert.match(await text('#results'),/B · Classic/);
        study.mode='ab';study.sizing=sizing;
        snapshot.arms[1].unconfirmed=1;
        await refreshResults('neither a delivery');
        snapshot.arms[1].unconfirmed=0;
        snapshot.plan.rules[0].sizing.gain_tenths=50;
        await refreshResults('below its planned sample');
        assert.match(await text('#results'),/Target 906 browsers/);
        snapshot.plan.rules[0].sizing.gain_tenths=70;
        snapshot.arms[1].reported=300;
        await refreshResults('Report coverage differs');
        // A fresh study needs two explicit actions and freezes the inputs
        // from the preview. The mock always rejects the attempted write.
        await page.select('#mode','ab');
        await page.$eval('#percent',el=>{el.value='10';el.dispatchEvent(new Event('input',{bubbles:true}));});
        await page.click('#apply');await visible('#confirm');
        assert.match(await text('#change-note'),/906 browsers per group/);
        assert.equal(writes.length,1);
        await page.click('#commit');await visible('#error');
        assert.deepEqual(writes.at(-1),{revision:5,edit:{action:'start',tool:'item',mode:'ab',percent:10,days:14,
            sizing:{baseline_tenths:800,gain_tenths:50}}});
        // A rolling rollback can leave a plan running on the other web
        // replica. Even a locked console must still offer a manual stop.
        snapshot.can_start=false;snapshot.release=null;snapshot.local_revision=null;
        snapshot.now-=86401;
        await page.click('#refresh');
        await page.waitForFunction(()=>document.querySelector('#mode-status').textContent==='Inactive here',{timeout:5000});
        assert.match(await text('#lock-note'),/another replica/);
        assert.ok(await disabled('#apply'));
        assert.ok(!await disabled('#stop-all'));
        await page.click('#stop');await visible('#confirm');
        await page.click('#commit');await visible('#error');
        assert.deepEqual(writes.at(-1),{revision:5,edit:{action:'stop',tool:'item'}});
        await page.click('#signout');await visible('#auth');
        assert.equal(await page.$eval('#token',el=>el.value),'');
        for(const id of ['sync','activity','window','volume','target','results','change-note','message']) {
            assert.equal(await text('#'+id),'',id+' must be cleared on lock');
        }
        assert.equal(await page.$eval('#percent',el=>el.value),'1');
        assert.deepEqual(errors,[]);
        await checkMeasurement(browser);
        console.log('Private console passed lock, preview, navigation, fixed split, incomplete samples, stale edit, sign-out and 7 widths. Browser measurement passed replacement and empty states.');
    } finally {await browser.close();}
}
run().catch(e=>{console.error(e);process.exitCode=1;});
