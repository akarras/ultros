const assert=require('node:assert/strict');
const {join}=require('node:path');

// No outbound deliveries. All created rules point at the test account's
// built-in inbox. A synthetic guest listing avoids changing a live feed.
module.exports=async (browser,base,world,artifacts)=>{
    assert.ok(['localhost','127.0.0.1','[::1]'].includes(base.hostname));
    const context=await browser.createBrowserContext(),tab=await context.newPage();
    const errors=[],resources=[],seed=Date.now(),user=String(810000000000000000n+BigInt(seed));
    let listId;
    tab.setDefaultTimeout(16000);
    tab.on('pageerror',e=>errors.push(e.message));
    tab.on('request',req=>resources.push(new URL(req.url()).pathname));
    const visit=async path=>{
        const response=await tab.goto(new URL(path,base).href,{waitUntil:'domcontentloaded',timeout:60000});
        assert.equal(response.status(),200,path);
        assert.equal(response.headers()['x-ultros-renderer'],'server',path);
        return response;
    };
    const nav=async selector=>{
        await tab.waitForSelector(selector,{visible:true});
        const [response]=await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click(selector)]);
        assert.equal(response.status(),200,selector);
        assert.equal(response.headers()['x-ultros-renderer'],'server',selector);
        assert.notEqual(new URL(tab.url()).searchParams.get('status'),'failed',selector);
    };
    const snap=async name=>{
        assert.ok(await tab.evaluate(()=>document.documentElement.scrollWidth<=document.documentElement.clientWidth+1),name+' overflow');
        if(artifacts)await tab.screenshot({path:join(artifacts,'alert-'+name+'.png')});
    };
    const visible=selector=>tab.waitForSelector(selector,{visible:true});
    const api=async(path,method='GET',data)=>{
        const {status,body}=await tab.evaluate(async(path,method,data)=>{
            const response=await fetch('/api/v1/'+path,{method,body:JSON.stringify(data),headers:data?{'Content-Type':'application/json'}:{}});
            return {status:response.status,body:await response.text()};
        },path,method,data);
        assert.equal(status,200,path);
        return body?JSON.parse(body):null;
    };
    try{
        await tab.setViewport({width:390,height:860});
        await tab.setCookie(...Object.entries({TOPCOAT:'1',HOME_WORLD:world,HIDE_ADS:'true',
            theme_mode:'dark',theme_palette:'ishgard'}).map(([name,value])=>({url:base.href,name,value})));
        const script=await tab.evaluateOnNewDocument(()=>{
            const WS=WebSocket;
            window.WebSocket=class extends EventTarget{
                constructor(url){super();this.url=url;this.readyState=WS.OPEN;setTimeout(()=>this.onopen?.());}
                send(data){
                    const msg=JSON.parse(data);
                    if(msg.AddSubscribe?.msg_type==='Listings' && msg.AddSubscribe.filter?.Items){
                        window.guestSubscription=msg.AddSubscribe;
                        this.onmessage?.({data:JSON.stringify({Subscribed:{subscription_id:1}})});
                        window.sendOffer=offer=>this.onmessage?.({data:JSON.stringify({SubscriptionEvent:{
                            subscription_id:1,event:{Listings:{Updated:{item_id:5057,world_id:offer.world_id,listings:[[offer,{}]]}}}
                        }})});
                    }
                }
                close(){this.readyState=WS.CLOSED;}
            };
        });
        await visit('/item/'+world+'/5057?quality=hq');
        assert.deepEqual(resources.filter(p=>p.endsWith('/workspace-inbox.js')),[]);
        await nav('#overview a[href^="/alerts?"]');
        const rule='#tc-new-rule';
        await visible(rule+' button:enabled');
        assert.equal(await tab.$eval(rule+' [name=market]',el=>el.value),world);
        assert.equal(await tab.$eval(rule+' [name=hq]',el=>el.checked),true);
        const scope=await tab.$eval(rule+' [name=market]',el=>Number(el.selectedOptions[0].dataset.scope.split(':')[1]));
        await tab.type(rule+' [name=price]','1250');
        await snap('guest-new');
        await nav(rule+' button');
        await tab.waitForFunction(()=>window.sendOffer&&document.querySelector('#tc-local-rules')?.innerText.includes('Iron Ingot'));
        const guest=await tab.evaluate(()=>JSON.parse(localStorage.getItem('ultros.guest_alerts.v1'))[0]);
        assert.equal(guest.price_threshold,1250);
        assert.equal(guest.world_selector.World,scope);
        await snap('guest-rules');
        await visit('/items');
        await tab.waitForFunction(()=>!!window.sendOffer);
        assert.deepEqual(await tab.evaluate(()=>window.guestSubscription.filter),{Items:[5057]});
        await tab.evaluate(id=>{
            const base={id:720,item_id:5057,price_per_unit:1200,world_id:id,hq:true};
            window.sendOffer({...base,hq:false});
            window.sendOffer({...base,world_id:0});
            window.sendOffer({...base,price_per_unit:1300});
            window.sendOffer(base);
            window.sendOffer({...base,id:721});
        },scope);
        await visible('#tc-toast');
        const history=()=>tab.evaluate(()=>JSON.parse(localStorage.getItem('ultros.inbox.local.v1')));
        await visit('/alerts?tab=inbox');
        await visible('#tc-local-history li');
        const hits=await history();
        assert.equal(hits.length,1);
        assert.equal(hits[0].source_key,guest.id+':720');
        await tab.click('#tc-local-history li button');
        await tab.waitForFunction(()=>JSON.parse(localStorage.getItem('ultros.inbox.local.v1'))[0].read);
        assert.ok(!tab.url().includes('full=1'));
        await tab.removeScriptToEvaluateOnNewDocument(script.identifier);
        if(process.env.TEST_AUTH!=='1')return;
        await tab.setViewport({width:1440,height:900});
        await visit('/test/login?'+new URLSearchParams({user_id:user,username:'Alert'+seed,redirect:'/alerts?tab=rules'}));
        await visible('#tc-adopt button');
        await nav('#tc-adopt button');
        const saved=await api('alerts');
        assert.equal(saved.length,1);
        assert.equal(saved[0].trigger.hq_only,true);
        assert.equal(saved[0].trigger.price_threshold,1250);
        assert.ok(await tab.evaluate(([owner,id])=>JSON.parse(localStorage.getItem('ultros:guest-alert-adoption:v1:'+owner+':'+id)).alert_id,[user,guest.id]));
        await tab.evaluate(guest=>localStorage.setItem('ultros.guest_alerts.v1',JSON.stringify([guest])),guest);
        await visit('/alerts?tab=rules');
        await nav('#tc-adopt button');
        assert.equal((await api('alerts')).length,1,'Receipt prevents duplicate adoption');
        await nav('#tc-rules button[value=pause]');
        assert.equal((await api('alerts'))[0].enabled,false);
        await nav('#tc-rules button[value=resume]');
        await nav('#tc-rules a[href*="edit="]');
        await tab.$eval('#tc-rules input[name=price]',el=>el.select());
        await tab.type('#tc-rules input[name=price]','1440');
        await nav('#tc-rules button[value=update]');
        assert.equal((await api('alerts'))[0].trigger.price_threshold,1440);
        const name='Price alerts '+seed;
        await api('list/create','POST',{name,wdr_filter:{World:scope}});
        listId=(await api('list')).find(row=>row.list.name===name).list.id;
        const kinds=['stock','median','list','update','undercut','sale'];
        for(const kind of kinds){
            await visit('/alerts?tab=new&kind='+kind+'&item=5057&market='+world+'&list='+listId);
            if(kind==='median')await snap('median');
            assert.equal(await tab.$eval(rule+' [name=kind]',el=>el.value),kind);
            await nav(rule+' button[value=create]');
        }
        await snap('account');
        assert.deepEqual((await api('alerts')).map(row=>row.trigger.type).sort(),[
            'back_in_stock','below_median','below_threshold','list_item_threshold','list_update','retainer_sold','retainer_undercut'
        ]);
        await tab.setViewport({width:320,height:820});
        await visit('/alerts?tab=rules');
        await snap('account-mobile');
        await visit('/alerts?tab=destinations');
        await snap('destinations-mobile');
        assert.equal(await tab.$('[data-destination] button[value=remove]'),null);
        await nav('#tc-new-destination [value=dm]');
        const dm=(await api('endpoints')).find(row=>row.method==='DiscordDm');
        assert.ok(dm);
        await tab.click('[data-destination="'+dm.id+'"] details:last-child summary');
        await nav('[data-destination="'+dm.id+'"] [value=remove]');
        assert.ok(!(await api('endpoints')).some(row=>row.id===dm.id));
        const stale=await tab.evaluate(async id=>(await fetch('/market-beta/alerts',{method:'POST',
            body:new URLSearchParams({viewer:'101',id,action:'delete'})})).url,String(saved[0].id));
        assert.match(stale,/status=changed/);
        assert.equal((await api('alerts')).length,7);
        assert.deepEqual(resources.filter(p=>/\.wasm$|\.rkyv$/.test(p)),[]);
        assert.deepEqual(errors,[]);
        console.log('Topcoat local alerts, adoption, all account rule types and delivery passed');
    }catch(error){
        console.error('Alert step',new URL(tab.url()).search,await tab.$eval('#tc-page',el=>el.innerText.slice(0,360)).catch(()=>''),errors);
        throw error;
    }finally{
        if(await tab.$eval('.tc-tools',n=>n.dataset.viewer).catch(()=>null)===user){
            for(const row of await api('alerts').catch(()=>[]))await api('alerts/'+row.id,'DELETE').catch(()=>{});
            if(listId)await api('list/'+listId+'/delete','DELETE').catch(()=>{});
        }
        await context.close();
    }
};
