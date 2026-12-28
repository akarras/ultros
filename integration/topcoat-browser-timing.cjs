// Cold and repeat document loads in an isolated, signed-out Chrome profile.
// Use the same optimized binary and local fixture for both renderers.
// TOPCOAT_ONLY=1 samples one build. TOPCOAT_BASELINE_URL alternates two builds.
'use strict';
const assert = require('node:assert/strict');
const puppeteer = require('puppeteer');
const { trackPageResources } = require('./topcoat-page-idle.cjs');

function localServer(url) {
    const server = new URL(url);
    assert.ok(['127.0.0.1', 'localhost', '[::1]'].includes(server.hostname), 'Local server required');
    return server;
}
const base = localServer(process.env.BASE_URL || 'http://127.0.0.1:8080');
const variants = [{renderer:'topcoat', server:base, beta:true}];
if (process.env.TOPCOAT_BASELINE_URL) {
    variants.unshift({renderer:'baseline', server:localServer(process.env.TOPCOAT_BASELINE_URL), beta:true});
} else if (process.env.TOPCOAT_ONLY !== '1') {
    variants.unshift({renderer:'leptos', server:base, beta:false});
}
const journey = process.argv[2]==='--journey';
const recipe = process.argv[2]==='--recipe';
// By default the first page settles. Set a delay to exercise an early click
// while scripts, stylesheets and speculative requests can still be in flight.
const clickDelayMs = process.env.TOPCOAT_CLICK_DELAY_MS === undefined
    ? undefined : Number(process.env.TOPCOAT_CLICK_DELAY_MS);
assert.ok(clickDelayMs === undefined || (journey && Number.isInteger(clickDelayMs) && clickDelayMs >= 0),
    'TOPCOAT_CLICK_DELAY_MS needs --journey and a nonnegative integer');
const paths = recipe ? ['/recipe-analyzer/Gilgamesh?v=1&job=BSM&profit=1&revenue=listing-min&cost-basis=listing-min&cols=profit,roi,cost,price'] : journey ? ['/items/category/48?world=Gilgamesh&q=Iron+Ingot'] : process.argv.slice(2);
if (!paths.length) paths.push('/item/Gilgamesh/5057', '/scrip-sources/Gilgamesh', '/items');
const runs = Number(process.env.RUNS || 5);
assert.ok(Number.isInteger(runs) && runs >= 1 && runs <= 15 && runs % 2 === 1, 'Use an odd number of runs between 1 and 15');
const network = process.env.TOPCOAT_NETWORK || 'local';
assert.ok(['local','10mbps','1.6mbps'].includes(network),'TOPCOAT_NETWORK must be local, 10mbps or 1.6mbps');
const viewport = process.env.TOPCOAT_VIEWPORT || 'desktop';
assert.ok(['desktop','phone'].includes(viewport),'TOPCOAT_VIEWPORT must be desktop or phone');
const cpuSlowdown = Number(process.env.TOPCOAT_CPU_SLOWDOWN ?? 1);
assert.ok(Number.isFinite(cpuSlowdown) && cpuSlowdown >= 1, 'TOPCOAT_CPU_SLOWDOWN must be at least 1');
const median = values => values.sort((a,b)=>a-b)[Math.floor(values.length/2)];
// A return via about:blank can lose renderer-local caches (notably shaped
// glyphs) even when transferred bytes match a normal same-tab reload.
// A tiny same-origin document avoids priming another application view.
const returnVia = process.env.TOPCOAT_RETURN_VIA || 'blank';
assert.ok(['site','blank'].includes(returnVia),'TOPCOAT_RETURN_VIA must be site or blank');
const visits = journey ? ['result-click'] : ['cold','repeat','reload'];

// Compare a warm in-app transition with the same activation in the beta.
// Each side starts at a settled category page. Relative timestamps from
// two documents are not comparable without their performance.timeOrigin.
async function checkJourney(page, settle, reads, beta) {
    // Back updates location before the response arrives. The item page
    // also links to itself, so only its row in the results counts.
    const link=(beta ? '#tc-explorer tbody th[scope=row] ' : '')+'a[href^="/item/Gilgamesh/5057"]';
    const source=new URL(page.url());
    await page.waitForSelector(link,{visible:true,timeout:30000});
    const beforeClick = reads.length;
    const start=await page.$eval(link,a=>{
        const href=a.href.split('#')[0];
        const click=performance.timeOrigin+performance.now();
        a.click();
        return {click,origin:performance.timeOrigin,href};
    });
    await page.waitForFunction(()=>location.pathname==='/item/Gilgamesh/5057' &&
        document.querySelector('tbody tr a[href^="/retainers/listings/"]'),{timeout:30000});
    await settle();
    const price=await page.evaluate(start=>({
        documentLoads:Number(performance.timeOrigin!==start.origin),
        clickAtMs:start.click-start.origin,
        clickToOfferMs:window.firstOfferAt ? performance.timeOrigin+window.firstOfferAt-start.click : null,
        clickToSummaryMs:window.summaryAt ? performance.timeOrigin+window.summaryAt-start.click : null,
        summaryGil:window.summaryGil, offerGil:window.firstOfferGil
    }),start);
    price.readsBeforeClick = beforeClick;
    // Neighboring tabs start preparing as soon as the item opens. Those
    // have the same pathname but a different query than the clicked link.
    price.itemReadsOnClick = reads.slice(beforeClick).filter(url=>url===start.href).length;
    assert.ok(price.offerGil>0,'Use a fixture with an active Iron Ingot offer');
    assert.ok(price.clickToOfferMs===null || price.clickToOfferMs>0);
    assert.ok(price.summaryGil>0 && price.clickToSummaryMs>0,
        'Expected the visible NQ summary on the Iron Ingot journey');
    const atBack = reads.length;
    const beforeBack = await page.evaluate(()=>performance.timeOrigin + performance.now());
    await page.goBack({waitUntil:'domcontentloaded',timeout:90000});
    if (!beta) await page.waitForSelector('[data-testid="listings-summary"]',{hidden:true});
    await page.waitForSelector(link,{visible:true,timeout:30000});
    price.backToResultMs = await page.evaluate(async before=>{
        await new Promise(requestAnimationFrame);
        return performance.timeOrigin + performance.now() - before;
    },beforeBack);
    price.resultReadsOnBack = reads.slice(atBack).filter(url=>url===source.href).length;
    const back=new URL(page.url());
    assert.equal(back.pathname,source.pathname);
    for(const key of ['q','world'])assert.equal(back.searchParams.get(key),source.searchParams.get(key));
    return price;
}

async function trace(browser, path, {server:base, beta}) {
    const url = new URL(path,base);
    assert.equal(url.origin,base.origin);
    const context = await browser.createBrowserContext();
    try {
        const page = await context.newPage();
        const settle = trackPageResources(page, base.origin);
        await page.bringToFront();
        const errors = [];
        page.on('pageerror',err=>errors.push(err.message));
        await page.setViewport(viewport==='phone'
            ? {width:390,height:844,deviceScaleFactor:1,isMobile:true,hasTouch:true}
            : {width:1440,height:960,deviceScaleFactor:1});
        if (cpuSlowdown > 1) await page.emulateCPUThrottling(cpuSlowdown);
        if (network !== 'local') {
            // Throughput is specified in bytes/s.
            await page.emulateNetworkConditions(network === '10mbps'
                ? {download:1_250_000,upload:250_000,latency:75}
                : {download:200_000,upload:250_000,latency:150});
        }
        await page.setExtraHTTPHeaders({'Accept-Language':'en-US'});
        await page.setCookie(...Object.entries({
            TOPCOAT:beta ? '1' : '0', HOME_WORLD:'Gilgamesh', PRICE_ZONE:'Gilgamesh',
            HIDE_ADS:'true', theme_mode:'dark', theme_palette:'ultros'
        }).map(([name,value])=>({name,value,url:base.href})));
        const reads = [];
        await page.setRequestInterception(true);
        page.on('request',request=>{
            const target = new URL(request.url());
            if (request.headers()['x-topcoat-runtime'] === 'true') reads.push(target.href);
            if (target.origin === base.origin || ['data:','blob:'].includes(target.protocol)) return request.continue();
            return request.respond({status:200,headers:{'access-control-allow-origin':'*'},contentType:'application/javascript',body:''});
        });
        await page.evaluateOnNewDocument((isBeta,journey,recipe,phone)=>{
            performance.setResourceTimingBufferSize(4000);
            // Measure work until this page settles, including parse and
            // hydration. This is not Lighthouse's TBT or a field INP score.
            const tasks=[];
            const shifts=[];
            const paints=[];
            const watch=(type,entries)=>{
                const observer=new PerformanceObserver(list=>entries.push(...list.getEntries()));
                observer.observe({type,buffered:true});
                return observer;
            };
            const long=watch('longtask',tasks);
            const layout=watch('layout-shift',shifts);
            const largest=watch('largest-contentful-paint',paints);
            window.interactionSample=()=>{
                tasks.push(...long.takeRecords());
                shifts.push(...layout.takeRecords());
                paints.push(...largest.takeRecords());
                let start=-Infinity,last=-Infinity,score=0,peak=0;
                for(const change of shifts){
                    if(change.hadRecentInput)continue;
                    if(change.startTime-last>=1000 || change.startTime-start>=5000){
                        score=0;
                        start=change.startTime;
                    }
                    last=change.startTime;
                    score+=change.value;
                    peak=Math.max(peak,score);
                }
                return {
                    lcpMs:paints.at(-1)?.startTime,
                    blockingMs:tasks.reduce((sum,t)=>sum+Math.max(0,t.duration-50),0),
                    longestTaskMs:tasks.reduce((max,t)=>Math.max(max,t.duration),0),
                    layoutShift:peak
                };
            };
            // Observe painted text without forcing layout or scrolling it into view.
            // A price in a hidden desktop grid does not count on the phone.
            function priceText(cell) {
                return document.createTreeWalker(cell, NodeFilter.SHOW_TEXT, {
                    acceptNode:node=>/\d/.test(node.data) ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_SKIP
                }).nextNode();
            }
            function watchPrice(text, record, id='market-price', target=text.parentElement) {
                target.setAttribute('elementtiming',id);
                const visible = new PerformanceObserver(list=>{
                    // A gil icon can paint in a different frame from the digits.
                    const first = list.getEntries().find(e=>e.identifier===id && !e.url && e.renderTime>0 &&
                        e.intersectionRect.width>0 && e.intersectionRect.height>0);
                    if (first) {
                        record(first.renderTime);
                        visible.disconnect();
                    }
                });
                visible.observe({type:'element',buffered:true});
            }
            if (journey || location.pathname.startsWith('/item/')) {
                const ready = new MutationObserver(()=>{
                    if (!location.pathname.startsWith('/item/')) return;
                    const link = document.querySelector('tbody tr a[href^="/retainers/listings/"]');
                    if (!link) return;
                    const row = link.closest('tr');
                    const text = priceText(row.querySelector('.tc-price') ?? row.cells[0]);
                    if (!text) return;
                    window.firstOfferGil = Number(text.data.replace(/\D/g,''));
                    ready.disconnect();
                    watchPrice(text, time=>{window.firstOfferAt = time;});
                });
                ready.observe(document,{childList:true,subtree:true});
                // At phone widths the amount in the summary can be readable
                // even when the first complete listing is below the viewport.
                // Measure the same normal-quality number on both renderers.
                const summary = new MutationObserver(()=>{
                    if (!location.pathname.startsWith('/item/')) return;
                    const amount = isBeta
                        ? document.querySelector('.tc-stats > div:first-child dd.tc-gil')
                        : [...document.querySelectorAll('[data-testid="listings-summary"] > div')]
                            .find(block=>block.firstElementChild?.textContent.trim()==='NQ')
                            ?.querySelector('img[alt="gil"] + div');
                    const text = amount && priceText(amount);
                    if (!text) return;
                    window.summaryGil = Number(text.data.replace(/\D/g,''));
                    summary.disconnect();
                    // Chrome attributes text inside the inline history link
                    // to its containing amount block, not to the link.
                    watchPrice(text, time=>{window.summaryAt=time;}, 'market-nq', amount);
                });
                summary.observe(document,{childList:true,subtree:true});
            }
            if (recipe) {
                const quote = cards => {
                    const row = document.querySelector(isBeta ? '#tc-trades tbody tr' :
                        cards ? '.mobile-grid-cards article' : '[role=row][aria-rowindex="2"]');
                    if (!row) return;
                    const cell = isBeta ? row.querySelector('[data-field="profit"]') :
                        cards ? [...row.querySelectorAll('.mobile-grid-field')]
                            .find(n=>n.firstElementChild?.textContent.trim()==='Profit')?.lastElementChild :
                            row.querySelector('[data-column="profit"]');
                    const text = cell && priceText(cell);
                    const icon = row.querySelector('img[src^="/static/itemicon/"]');
                    const item = Number(icon?.getAttribute('src')?.match(/itemicon\/(\d+)/)?.[1]);
                    if (text && item) return {text, item, profit:Number(text.data.replace(/,/g,'').trim())};
                };
                // Classic can paint its desktop row on a phone before hydration
                // replaces it with a card. Observe each representation independently.
                // Count the earliest visible value for the same ranked result.
                function watchRow(cards) {
                    const ready = new MutationObserver(()=>{
                        const first = quote(cards);
                        if (!first || !(first.profit>0)) return;
                        ready.disconnect();
                        watchPrice(first.text, time=>{
                            if (cards) window.profitCardAt = time;
                            if (time < (window.firstProfitAt ?? Infinity)) {
                                window.firstProfitAt = time;
                                window.measuredProfit = {item:first.item,profit:first.profit};
                            }
                        },cards?'card-profit':'row-profit');
                    });
                    ready.observe(document,{childList:true,subtree:true,characterData:true});
                }
                watchRow(false);
                if (phone && !isBeta) watchRow(true);
                window.finalProfit = () => {
                    const current = quote(phone && !isBeta);
                    return current && {item:current.item,profit:current.profit};
                };
            }
            // Track a renderer-specific milestone independently from paint.
            // Neither event implies that every widget or price has loaded.
            if (isBeta) {
                const observer = new MutationObserver(changes=>{
                    for (const {target} of changes) {
                        if (target.hidden) continue;
                        if (target.id === 'tc-appearance') window.enhancedAt ??= performance.now();
                        if (target.id === 'tc-watch') window.itemControlsAt ??= performance.now();
                        if (target.id === 'tc-results' && target.dataset.live) window.rankingAt ??= performance.now();
                    }
                });
                observer.observe(document,{subtree:true,attributeFilter:['hidden','data-live']});
            } else {
                window.addEventListener('ultros:hydrated',()=>{window.enhancedAt = performance.now();},{once:true});
            }
        },beta,journey,recipe,viewport==='phone');
        const results = [];
        for (const visit of visits) {
            if (visit === 'repeat') {
                if (returnVia === 'site') {
                    const stop = await page.goto(new URL('/robots.txt',base).href);
                    assert.equal(stop?.status(),200,'Missing same-origin text fixture');
                    assert.match(stop.headers()['content-type'] ?? '',/^text\/plain\b/i);
                    await settle();
                } else {
                    await page.goto('about:blank');
                }
            }
            const options = {waitUntil:'domcontentloaded',timeout:90000};
            reads.length = 0;
            const response = visit === 'reload' ? await page.reload(options) : await page.goto(url.href,options);
            assert.equal(response.status(),200,path);
            assert.equal(response.headers()['x-ultros-renderer'],beta?'server':'leptos',path);
            if (beta) {
                await page.waitForSelector('#tc-page h1');
                await page.waitForSelector('#tc-appearance:not([hidden])');
            }
            await page.waitForFunction(()=>window.enhancedAt>0,{timeout:90000});
            await page.waitForFunction(()=>performance.getEntriesByName('first-contentful-paint').length>0);
            if (clickDelayMs === undefined) {
                await page.evaluate(()=>document.fonts.ready);
                await settle();
            } else if (clickDelayMs) {
                await new Promise(resolve=>setTimeout(resolve,clickDelayMs));
            }
            if(journey){
                results.push(await checkJourney(page, settle, reads, beta));
                assert.deepEqual(errors,[],path);
                continue;
            }
            if (recipe) {
                await page.waitForFunction(()=>window.firstProfitAt>0,{timeout:15000});
                const [measured, final] = await page.evaluate(()=>[window.measuredProfit, window.finalProfit()]);
                assert.deepEqual(measured,final,'The first painted recipe changed as the grid settled');
            }
            const sample = await page.evaluate(reads=>{
                const nav = performance.getEntriesByType('navigation')[0];
                const entries = performance.getEntriesByType('resource').filter(r=>new URL(r.name).origin === location.origin);
                const wasm = entries.filter(r=>/\.wasm$/.test(new URL(r.name).pathname));
                const packs = entries.filter(r=>/\.rkyv$/.test(new URL(r.name).pathname));
                const scripts = entries.filter(r=>/\.m?js$/.test(new URL(r.name).pathname));
                // Runtime page reads use the same URL as a document. Count
                // them separately AND in the total, including unused reads.
                const pages = entries.filter(r=>r.initiatorType==='fetch' && reads.includes(r.name));
                const bytes = list => list.reduce((total,r)=>total+r.transferSize,0);
                return {
                    navigationType:nav.type,
                    ...window.interactionSample(),
                    fcpMs:performance.getEntriesByName('first-contentful-paint')[0]?.startTime,
                    summaryMs:window.summaryAt ?? null, summaryGil:window.summaryGil,
                    firstOfferMs:window.firstOfferAt ?? null, offerGil:window.firstOfferGil,
                    firstProfitMs:window.firstProfitAt ?? null,
                    mobileCardMs:window.profitCardAt ?? null,
                    itemId:window.measuredProfit?.item, profitGil:window.measuredProfit?.profit,
                    ttfbMs:nav.responseStart, enhancedMs:window.enhancedAt,
                    loadMs:nav.loadEventEnd, htmlBytes:nav.encodedBodySize,
                    lastScriptMs:Math.max(0,...scripts.map(r=>r.responseEnd)),
                    itemControlsMs:window.itemControlsAt, rankingMs:window.rankingAt,
                    pageReads:reads.length, pageReadBytes:bytes(pages),
                    transferBytes:bytes([nav,...entries]), jsBytes:bytes(scripts),
                    jsDecodedBytes:scripts.reduce((sum,r)=>sum+r.decodedBodySize,0),
                    wasmBytes:bytes(wasm), packBytes:bytes(packs), dataRequests:wasm.length+packs.length
                };
            },reads);
            assert.equal(sample.navigationType,visit === 'reload' ? 'reload' : 'navigate',path);
            assert.ok(sample.fcpMs>0, 'Missing paint timing on '+path);
            if (url.pathname === '/item/Gilgamesh/5057' && sample.summaryGil>0) {
                assert.ok(sample.summaryMs>0, 'Missing visible NQ summary timing on '+path);
            }
            if (beta) assert.equal(sample.dataRequests,0,'Unexpected data bootstrap on '+path);
            else if (visit === 'cold') assert.ok(sample.wasmBytes>0 && sample.packBytes>0,'Missing classic startup data on '+path);
            assert.deepEqual(errors,[],path);
            results.push(sample);
        }
        return results;
    } finally {
        await context.close();
    }
}

(async()=>{
    const browser = await puppeteer.launch({headless:true,args:[
        '--disable-background-networking','--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost, EXCLUDE 127.0.0.1'
    ]});
    try {
        for (const path of paths) {
            const data = Object.fromEntries(variants.map(({renderer})=>[renderer,[]]));
            // Prime each server before sampling, then alternate which runs first.
            for (let i=-1;i<runs;i++) {
                for (const variant of (i%2 ? [...variants].reverse() : variants)) {
                    const series = await trace(browser,path,variant);
                    if (i>=0) data[variant.renderer].push(series);
                }
            }
            const summaries=Object.values(data).flat(2).map(s=>s.summaryGil);
            assert.equal(new Set(summaries).size,1,'Compare the same NQ summary across visits');
            if(journey){
                const prices=Object.values(data).flatMap(series=>series.map(run=>run[0].offerGil));
                assert.equal(new Set(prices).size,1,'Compare the same offer on both renderers');
            }
            if(recipe){
                const quotes=Object.values(data).flat(2).map(s=>[s.itemId,s.profitGil].join('/'));
                assert.equal(new Set(quotes).size,1,'Compare the same first recipe and profit in both clients');
            }
            for (const [renderer,series] of Object.entries(data)) {
                for (const [index,cache] of visits.entries()) {
                    // Omit a milestone if any run lacked a visible offer
                    // (e.g. an empty book or a different initial viewport).
                    const samples = series.map(run=>run[index]);
                    const medians = Object.fromEntries(Object.keys(samples[0])
                        .filter(key=>samples.every(sample=>Number.isFinite(sample[key])))
                        .map(key=>[key,Number(median(samples.map(sample=>sample[key])).toFixed(key==='layoutShift'?4:1))]));
                    const via = cache === 'repeat' ? returnVia : undefined;
                    console.log(JSON.stringify({path,renderer,cache,via,network,viewport,cpuSlowdown,runs,clickDelayMs,...medians}));
                }
            }
        }
    } finally {
        await browser.close();
    }
})().catch(err=>{console.error(err);process.exitCode=1;});
