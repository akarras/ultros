// Simulate an unavailable origin, including service-worker requests. Chromium's
// page-only offline emulation can leave worker fetches connected.
const http = require('node:http');
const {join}=require('node:path');
const assert = require('node:assert/strict');

module.exports = async (browser,base,world,artifacts) => {
    assert.ok(['127.0.0.1','localhost','[::1]'].includes(base.hostname));
    const context=await browser.createBrowserContext();
    const tab=await context.newPage();
    let disconnected=false,loseOnce=false;
    const lookups=[],requests=[],errors=[];
    const proxy=http.createServer((req,res)=>{
        if(disconnected || !/^\/(?!\/)/.test(req.url)) return req.socket.destroy();
        const upstream=http.request({
            hostname:base.hostname.replace(/^\[|\]$/g,''), port:base.port,
            path:req.url, method:req.method, headers:{...req.headers,host:base.host},
        },reply=>{
            if(loseOnce&&req.url==='/api/v1/list/online'&&reply.statusCode===200){
                loseOnce=false;
                reply.resume();
                res.writeHead(200,{'Content-Type':'application/json'});
                res.end('{}');
                return;
            }
            res.writeHead(reply.statusCode,reply.headers);
            reply.pipe(res);
        });
        upstream.on('error',()=>res.destroy());
        res.on('close',()=>upstream.destroy());
        req.pipe(upstream);
    });
    try {
        await new Promise((resolve,reject)=>proxy.once('error',reject).listen(0,'127.0.0.1',resolve));
        const origin='http://127.0.0.1:'+proxy.address().port;
        tab.setDefaultTimeout(15000);
        tab.on('pageerror',e=>errors.push(e.message));
        tab.on('dialog',dialog=>{errors.push('Unexpected dialog '+dialog.type());void dialog.accept();});
        tab.on('request',req=>{
            const url=new URL(req.url());
            if(url.origin!==origin)return;
            requests.push(url.pathname);
            if(url.pathname==='/market-beta/device-items')lookups.push(JSON.parse(req.postData()));
        });
        await tab.setViewport({width:390,height:844});
        await tab.setCookie(...Object.entries({TOPCOAT:'1',HOME_WORLD:world,HIDE_ADS:'true',
            theme_mode:'dark',theme_palette:'ishgard'}).map(([name,value])=>({url:origin,name,value})));
        const visit=async path=>{
            const response=await tab.goto(origin+path,{waitUntil:'domcontentloaded',timeout:60000});
            assert.equal(response.status(),200,path);
            return response;
        };
        const shot=async name=>{
            assert.ok(await tab.evaluate(()=>document.documentElement.scrollWidth<=document.documentElement.clientWidth+1),
                'Device list overflows: '+name);
            if(artifacts)await tab.screenshot({path:join(artifacts,name+'.png')});
        };
        const progress=expected=>tab.waitForFunction(value=>
            document.querySelector('#dl-progress')?.textContent===value,{},expected);
        const visible=selector=>tab.waitForSelector(selector,{visible:true});
        const plus='.dl-quantity button:last-child';
        const title='Aether supplies <Metal> 42';
        await visit('/item/'+world+'/5057?quality=hq');
        await visible('#overview .tc-add-link[aria-haspopup=dialog]');
        assert.equal(requests.filter(p=>p==='/static/workspace-runtime.js').length,1);
        assert.deepEqual(requests.filter(p=>/\.wasm$|\.rkyv$|picker\.js|list-store|\/device\/|workspace-controls/.test(p)),[]);
        await tab.click('#overview .tc-add-link');
        await visible('#tc-add-form button:enabled');
        assert.deepEqual(requests.filter(p=>/\.wasm$|\.rkyv$|\/device\//.test(p)),[]);
        await tab.select('#tc-add-form [name=destination]','new-device');
        assert.ok(await tab.$eval('#tc-add-form [name=local-name]',n=>n.required && !n.disabled && !n.parentElement.hidden));
        await tab.type('#tc-add-form [name=local-name]',title);
        const quantity='#tc-add-form [name=quantity]';
        await tab.$eval(quantity,input=>input.select());
        await tab.type(quantity,'21');
        await tab.click('#tc-add-form button');
        await visible('#tc-add-status a');
        const path=await tab.$eval('#tc-add-status a',a=>a.pathname);
        assert.match(path,/^\/list\/device\/device%3A/i);
        const id=decodeURIComponent(path.split('/').pop());
        await visit(path);
        await progress('0 / 21');
        assert.equal(await tab.$eval('#tc-device h1',h=>h.textContent),title);
        assert.equal(await tab.$('#tc-device h1 metal'),null);
        await shot('device-mobile');
        const tools=async()=>{if(await tab.$('#dl-tools:not([open])')) await tab.click('#dl-tools summary');};
        await tools();
        await visible('#dl-price button:enabled');
        await visible('#dl-price .tc-place');
        await tab.click('#dl-price .tc-place');
        await visible('#tc-place-dialog .wp-grid [aria-current=true]');
        assert.equal(await tab.$eval('#tc-place-dialog .wp-grid [aria-current=true]',el=>el.textContent),world);
        await tab.click('#tc-place-dialog .wp-grid [aria-current=true]');
        await tab.waitForSelector('#tc-place-dialog',{hidden:true});
        await tab.click('#dl-price button');
        await tab.waitForFunction(()=>document.querySelector('#dl-price-note').textContent.includes('Lowest unit prices'));
        assert.deepEqual(lookups.filter(row=>row.market),[{market:world,ids:[5057]}]);
        await tab.click(plus);
        await progress('1 / 21');
        await tab.click('#dl-undo');
        await progress('0 / 21');
        await tab.click('#dl-redo');
        await progress('1 / 21');
        await tab.waitForFunction(()=>document.querySelector('#tc-offline-state').textContent==='Available offline' &&
            !!navigator.serviceWorker.controller);
        assert.ok(requests.some(p=>p.endsWith('/device_lists_bg.wasm')));
        assert.deepEqual(requests.filter(p=>/\.rkyv$|\/ultros\.wasm$/.test(p)),[]);
        disconnected=true;
        proxy.closeIdleConnections();
        const offline=await visit(path);
        assert.ok(offline.fromServiceWorker(),'Offline navigation must be served by the worker');
        await visible('#tc-device[data-offline-editor] .dl-quantity');
        await progress('1 / 21');
        await shot('device-offline');
        assert.equal(await tab.$('#tc-device img, .tc-tools, #dl-price:not([hidden])'),null);
        await tab.click(plus);
        await progress('2 / 21');
        await tab.click('a[href="/list"]');
        await visible('.tc-char-list a');
        await tab.click('.tc-char-list a');
        await progress('2 / 21');
        disconnected=false;
        await visit(path);
        await progress('2 / 21');
        await tools();
        await tab.type('#dl-search input','Iron Ore');
        await tab.click('#dl-search button');
        const result='#dl-results [aria-label="Add Iron Ore"]';
        await visible(result);
        await tab.click(result);
        await visible('#dl-dialog[open]');
        await shot('device-item');
        await tab.click('#dl-change button[type=submit]');
        await progress('2 / 22');
        assert.equal(await tab.$$eval('#dl-table tbody tr',rows=>rows.length),2);
        await tab.type('#dl-filter','Iron Ore');
        assert.equal(await tab.$$eval('#dl-table tbody tr',rows=>rows.length),1);
        await tab.click('#dl-done');
        await progress('3 / 22');
        await tab.click('.dl-actions button:last-child');
        await visible('#dl-dialog[open]');
        await tab.type('#dl-change [name=target_price]','1007');
        await tab.click('#dl-change button[type=submit]');
        await tab.waitForFunction(()=>document.querySelector('#dl-table .tc-gil')?.textContent==='1,007');
        const history = new URL(await tab.$eval('#dl-table .tc-target-chart',a=>a.href));
        const item = new URL(await tab.$eval('#dl-table tbody th a',a=>a.href));
        assert.equal(history.pathname,'/item/'+world+'/'+item.pathname.split('/').at(-1));
        assert.deepEqual(Object.fromEntries(history.searchParams),{
            view:'overlay',goal:'1007',...Object.fromEntries(item.searchParams)
        });
        assert.equal(history.hash,'#market-history');
        await tab.setViewport({width:1440,height:900});
        await shot('device-priced');
        const backup=await tab.evaluate(async id=>{
            const store=await import('/static/guest-list-store.mjs');
            return store.encodeGuestListBackup(await store.guestLoad(id));
        },id);
        await visit('/list');
        const restore='#tc-create-device input[type=file]';
        await visible(restore);
        await tab.$eval(restore,(input,contents)=>{
            const data=new DataTransfer();
            data.items.add(new File([contents],'copy.json',{type:'application/json'}));
            input.files=data.files;
            input.dispatchEvent(new Event('change',{bubbles:true}));
        },backup);
        await progress('3 / 22');
        assert.notEqual(new URL(tab.url()).pathname,path,'Restore creates a separate document');
        assert.equal(await tab.$eval('#tc-device h1',h=>h.textContent),title);
        await tab.click('.dl-options > summary');
        await tab.click('#dl-trash > summary');
        await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click('#dl-delete')]);
        await visible('#tc-devices a[href*="device%3A"]');
        assert.deepEqual(await tab.$$eval('#tc-devices a',nodes=>nodes.map(n=>n.pathname)),[path]);

        // Simulate a second tab saving after this one opened, and a concurrent
        // account continuation that does not advance the revision.
        await visit(path);
        await progress('3 / 22');
        const revise=async bind=>tab.evaluate(async(id,bind)=>{
            const store=await import('/static/guest-list-store.mjs');
            let row=await store.guestLoad(id);
            if(bind)row=await store.guestConnect(id,'42',JSON.stringify({World:63}));
            else row=await store.guestSave(id,row.revision,row.name,row.snapshot);
            return row.revision;
        },id,bind);
        for(const bind of [false,true]){
            const revision=await revise(bind);
            await tab.click('.dl-quantity button:last-child:enabled');
            await visible('#dl-status [aria-label="Back up this unsaved edit"]');
            assert.match(await tab.$eval('#dl-status',n=>n.textContent),/Another tab/);
            assert.equal(await tab.evaluate(async id=>{
                const store=await import('/static/guest-list-store.mjs');
                return (await store.guestLoad(id)).revision;
            },id),revision);
            if(!bind){
                await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),
                    tab.click('#dl-status [aria-label="Reload latest saved copy"]')]);
                await progress('3 / 22');
            }
        }
        const disconnect=value=>{
            disconnected=value;
            if(disconnected)proxy.closeIdleConnections();
        };
        await require('./topcoat-device-project.cjs')({
            tab,world,visit,visible,progress,tools,shot,origin,requests,disconnect
        });
        if(process.env.TEST_AUTH==='1')await require('./topcoat-device-online.cjs')({
            tab,visit,origin,progress,visible,loseReceipt(){loseOnce=true;}
        });
        if(process.env.TEST_AUTH==='1')await require('./topcoat-device-copy.cjs')({
            tab,world,visit,visible,progress,shot,requests,disconnect
        });
        assert.deepEqual(errors,[]);
    } catch(error){
        const context=await tab.evaluate(()=>[location.pathname,document.querySelector('#dl-status,#tc-add-status')?.textContent,
            document.querySelector('#tc-device')?.innerText?.slice(0,480)]).catch(()=>null);
        console.error('Device list',context,errors);
        throw error;
    } finally {
        await context.close();
        proxy.closeAllConnections();
        proxy.close();
    }
};
