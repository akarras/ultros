'use strict';
// Exercise a fresh local web replica using its actual private listener.
// No operator writes, external requests, saved cookies or account login.
const assert = require('node:assert/strict');
const puppeteer = require('puppeteer');
const fs = require('node:fs');
const path = require('node:path');
const token = process.env.ULTROS_TOPCOAT_OPERATOR_TOKEN;
const item = '/item/Gilgamesh/5057';
const local = value => {
    const u = new URL(value);
    assert.equal(u.hostname, '127.0.0.1');
    assert.ok(u.protocol === 'http:' && u.port && u.href === u.origin + '/');
    return u.origin;
};
const get = (url, headers={}) => fetch(url, {headers, redirect:'error', signal:AbortSignal.timeout(15000)});

async function run() {
    const web = local(process.argv[2]), metrics = local(process.argv[3]);
    assert.notEqual(web, metrics);
    assert.ok(token && token.length >= 32, 'Set a local-only ULTROS_TOPCOAT_OPERATOR_TOKEN');
    assert.ok((await (await get(web+'/healthz')).json()).roles.includes('web'));
    const statePath = '/topcoat/api/state';
    const publicResponse = await get(web+statePath);
    assert.ok(!publicResponse.headers.get('content-type')?.includes('json'));
    assert.ok(!(await publicResponse.text()).includes('local_revision'));
    assert.equal((await get(metrics+statePath)).status, 401);
    // Do not type a local test token into a page served by a different build.
    for (const [endpoint, name] of [
        ['/topcoat','dashboard.html'], ['/topcoat/dashboard.css','dashboard.css'], ['/topcoat/dashboard.js','dashboard.js']
    ]) {
        const text = await (await get(metrics+endpoint)).text();
        assert.equal(text.replaceAll('\r',''), fs.readFileSync(path.join(__dirname,'../ultros/src/topcoat/rollout',name),'utf8').replaceAll('\r',''));
    }
    async function state() {
        const response = await get(metrics+statePath,{Authorization:'Bearer '+token});
        assert.equal(response.status, 200);
        assert.match(response.headers.get('cache-control'),/no-store/);
        const data=await response.json();
        assert.equal(data.can_start,false);
        assert.equal(data.release,null);
        assert.equal(data.host,'cookie');
        assert.deepEqual(data.plan.rules,[]);
        assert.deepEqual(data.arms,[]);
        assert.ok(data.tools.length && data.tools.every(t=>!t.active));
        return data;
    }
    const count = (data,source) => data.counts.find(r=>r.tool==='item' && r.source===source && r.outcome==='complete')?.events || 0;
    const before = await state();
    const browser = await puppeteer.launch({headless:true, executablePath:process.env.PUPPETEER_EXECUTABLE_PATH || undefined,
        args:['--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1','--disable-background-networking']});
    try {
        const page = await browser.newPage(), errors = [];
        page.on('pageerror',e=>errors.push(e.message));
        await page.setRequestInterception(true);
        page.on('request',req=>{
            const url=new URL(req.url());
            if(req.method()==='GET' && url.origin===metrics && url.pathname.startsWith('/topcoat')) return req.continue();
            if(req.method()==='GET' && url.origin===web && url.pathname===item && req.isNavigationRequest()) return req.continue();
            if(url.pathname.includes('item-ready') || req.method()!=='GET') errors.push('Unexpected measurement or write');
            return req.abort();
        });
        // Full browser Fetch Metadata, while skipping hydration and third parties.
        await page.setUserAgent('Mozilla/5.0 Chrome/135.0 Safari/537.36');
        await page.setJavaScriptEnabled(false);
        for(const preference of ['', '1', '0']) {
            if(preference) await page.setCookie({url:web,name:'TOPCOAT',value:preference});
            const response = await page.goto(web+item, {waitUntil:'domcontentloaded',timeout:60000});
            assert.equal(response.status(),200);
            assert.equal(response.headers()['x-ultros-renderer'],preference==='1'?'server':'leptos');
            const html=await response.text();
            assert.doesNotMatch(html,/\/market-beta\/item-ready/);
            assert.ok(!(await page.cookies()).some(c=>c.name.startsWith('__Host-ultros-study-')));
        }
        await page.setJavaScriptEnabled(true);
        await page.goto(metrics+'/topcoat');
        await page.type('#token',token);
        await page.keyboard.press('Enter');
        await page.waitForSelector('#console',{visible:true,timeout:8000});
        assert.equal(await page.$eval('#apply',el=>el.disabled),true);
        assert.match(await page.$eval('#lock-title',el=>el.textContent),/locked/);
        await page.click('#signout');
        await page.waitForSelector('#auth',{visible:true});
        assert.deepEqual(errors,[]);
        // The collector flushes once per 15s. The application is never told to start a study.
        const deadline=Date.now()+35000;
        for (;;) {
            const after=await state();
            if (['candidate','classic','labs'].every(source=>count(after,source)>count(before,source))) break;
            assert.ok(Date.now()<deadline,'Missing completed Classic, candidate or Labs measurements');
            await new Promise(resolve=>setTimeout(resolve,1000));
        }
        console.log('Locked console, private access, cookie overrides and aggregate delivery verified. No study assignments.');
    } finally { await browser.close(); }
}
run().catch(e=>{console.error(e.message);process.exitCode=1;});
