// Local HTML probe. Does not load assets or execute browser JS.
// Default: sequential beta requests. --compare: both renderers in cookie mode.
'use strict';
const http = require('node:http');
const {performance} = require('node:perf_hooks');
const {gzipSync,createGunzip,createBrotliDecompress,createZstdDecompress} = require('node:zlib');
const assert = require('node:assert/strict');
const hasClassicStartup = require('./topcoat-startup.cjs');

const origin = new URL(process.env.BASE_URL || 'http://127.0.0.1:8080');
assert.ok(origin.protocol === 'http:' && ['127.0.0.1','localhost','[::1]'].includes(origin.hostname));
const paths = ['/', '/item/Gilgamesh/5057', '/item/North-America/5057',
    '/item/Gilgamesh/5057?period=7', '/scrip-sources/Gilgamesh', '/items',
    '/items?search=Iron+Ingot', '/items/category/10', '/list'];
const count = 7;
const compare = process.argv.includes('--compare');
const concurrency = compare ? 4 : 1;
const agent = new http.Agent({keepAlive:true, maxSockets:concurrency});
function probe(path, beta=true) {
    const start = performance.now();
    return new Promise((resolve,reject) => {
        const req = http.get(new URL(path, origin), {agent, headers:{
            Cookie:`TOPCOAT=${beta ? 1 : 0}; HOME_WORLD=Gilgamesh; PRICE_ZONE=Gilgamesh; HIDE_ADS=true; theme_mode=dark`,
            'Accept-Language':'en-US','Accept-Encoding':'identity'
        }}, response => {
            let first, heading, summary, listings, history, html='';
            response.setEncoding('utf8');
            response.on('data', chunk => {
                first ??= performance.now()-start;
                html += chunk;
                if (compare) return;
                if (heading === undefined && html.includes('</h1>')) heading = performance.now()-start;
                if (summary === undefined && html.includes('class="tc-stats"')) summary = performance.now()-start;
                if (listings === undefined && html.includes('id="listings"')) listings = performance.now()-start;
                if (history === undefined && html.includes('id="market-history"')) history = performance.now()-start;
            });
            response.on('error',reject);
            response.on('end',()=>{
                const total=performance.now()-start;
                if (compare) {
                    // Synchronous gzip or repeated HTML scans here would hold up
                    // the other sockets and skew the comparison.
                    const expected = beta ? 'server' : 'leptos';
                    const marker = beta ? 'id="tc-page"' : '__ULTROS_BOOTSTRAP__';
                    if (response.statusCode !== 200 || response.headers['x-ultros-renderer'] !== expected ||
                        !html.includes(marker) || !html.includes('</html>')) {
                        reject(new Error('Expected a complete '+expected+' document at '+path));
                    } else {
                        resolve({first,total});
                    }
                    return;
                }
                if (response.statusCode !== 200 || !html.includes('id="tc-page"') ||
                    !heading || hasClassicStartup(html)) {
                    reject(new Error('Expected a server-rendered document at '+path));
                    return;
                }
                resolve({first,heading,summary,listings,history,total,htmlBytes:Buffer.byteLength(html),gzipBytes:gzipSync(html).length});
            });
        });
        req.on('error', reject);
        req.setTimeout(30000,()=>req.destroy(new Error('Timeout at '+path)));
    });
}
// Measure when the reader can decode the controls, not just the HTTP
// headers or the first bytes of a compressed frame. A fast cached result
// can legitimately arrive in the same event as the controls.
async function streamProbe(path, encoding, early, late) {
    const start = performance.now();
    const response = await new Promise((resolve,reject)=>{
        const req = http.get(new URL(path,origin), {agent,headers:{
            Cookie:'TOPCOAT=1; HOME_WORLD=Gilgamesh; PRICE_ZONE=Gilgamesh; HIDE_ADS=true; theme_mode=dark',
            'Accept-Language':'en-US','Accept-Encoding':encoding
        }},resolve);
        req.on('error',reject);
        req.setTimeout(30000,()=>req.destroy(new Error('Timeout at '+path)));
    });
    assert.equal(response.statusCode,200,path);
    assert.equal(response.headers['x-ultros-renderer'],'server',path);
    assert.equal(response.headers['content-encoding'] || 'identity',encoding,path);
    // A small decoder output buffer can split one input packet into
    // multiple reads. Keep the buffer larger than these test documents.
    const decoder = {gzip:createGunzip,br:createBrotliDecompress,zstd:createZstdDecompress}[encoding]?.({chunkSize:1024*1024});
    if (decoder) response.on('error',err=>decoder.destroy(err));
    const stream=decoder ? response.pipe(decoder) : response;
    stream.setEncoding('utf8');
    let html='',events=0,first,second;
    for await(const chunk of stream) {
        html+=chunk;
        events++;
        if(!first && html.includes(early)) first={events,ms:performance.now()-start};
        if(!second && html.includes(late)) second={events,ms:performance.now()-start};
    }
    assert.ok(Buffer.byteLength(html)<1024*1024,'Test document exceeds decoder buffer');
    assert.ok(first && second && html.indexOf(early)<html.indexOf(late) && html.includes('</html>'),
        'Missing or out-of-order server sections on '+path);
    return {start:first.ms,result:second.ms,separate:first.events<second.events};
}

async function streamedRoutes() {
    for(const [path,early,late] of [
        ['/scrip-sources/Gilgamesh','id="tc-analysis"','id="tc-results"'],
        ['/items?world=Gilgamesh&research=1&sort=market-floor-min&metrics=market-floor-min,market-sale-median-90,market-sale-median-30,market-trend-7,market-floor-30','id="tc-add-rule"','class="tc-deferred"'],
        ['/item/Gilgamesh/5057?period=7','id="listings"','id="market-history"']
    ]) {
        for(const encoding of ['identity','gzip','br',...(createZstdDecompress?['zstd']:[])]) {
            await streamProbe(path,encoding,early,late);
            const samples=[];
            for(let i=0;i<count;i++) samples.push(await streamProbe(path,encoding,early,late));
            const median=f=>+samples.map(f).sort((a,b)=>a-b)[Math.floor(count/2)].toFixed(2);
            console.log(JSON.stringify({path,encoding,count,separate:samples.filter(r=>r.separate).length,
                earlyMs:median(r=>r.start),resultMs:median(r=>r.result),leadMs:median(r=>r.result-r.start)}));
        }
    }
}

async function compareRenderers(path) {
    const samples = {leptos:[],topcoat:[]};
    // One warm-up batch per renderer. Alternate order to distribute cache effects.
    for (let round=-1; round<20; round++) {
        for (const beta of (round%2 ? [false,true] : [true,false])) {
            const batch = await Promise.all(Array.from({length:concurrency},()=>probe(path,beta)));
            if (round>=0) samples[beta?'topcoat':'leptos'].push(...batch);
        }
    }
    for (const [renderer,rows] of Object.entries(samples)) {
        const percentile = (key,p) => {
            const ordered = rows.map(row=>row[key]).sort((a,b)=>a-b);
            return +ordered[Math.ceil(ordered.length*p)-1].toFixed(2);
        };
        console.log(JSON.stringify({path,renderer,concurrency,count:rows.length,
            firstBodyP50Ms:percentile('first',.5),firstBodyP95Ms:percentile('first',.95),
            completeP50Ms:percentile('total',.5),completeP95Ms:percentile('total',.95)}));
    }
}
(async()=>{
    if(process.argv.includes('--stream'))return streamedRoutes();
    if (compare) {
        for (const path of ['/item/Gilgamesh/5057','/scrip-sources/Gilgamesh','/items']) {
            await compareRenderers(path);
        }
        return;
    }
    for(const path of paths){
        await probe(path);
        const samples = [];
        for(let i=0;i<count;i++) samples.push(await probe(path));
        const median = key => +samples.map(r=>r[key]).sort((a,b)=>a-b)[Math.floor(count/2)].toFixed(1);
        const item = path.startsWith('/item/');
        if (item) assert.ok(samples.every(s=>s.summary && s.listings && s.history), 'Incomplete item at '+path);
        console.log(JSON.stringify({path,count,firstBodyMs:median('first'),headingMs:median('heading'),
            ...(item ? {pricesMs:median('summary'),listingsMs:median('listings'),historyMs:median('history')} : {}),
            completeMs:median('total'),htmlBytes:median('htmlBytes'),estimatedGzipBytes:median('gzipBytes')}));
    }
})().catch(error=>{console.error(error.message);process.exitCode=1;}).finally(()=>agent.destroy());
