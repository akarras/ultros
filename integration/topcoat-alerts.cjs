const assert=require('node:assert/strict');
const {join}=require('node:path');
const reveal=require('./topcoat-reveal.cjs');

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
        await require('./topcoat-follow.cjs').landed(tab,()=>tab.click(selector),selector);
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
        await tab.setViewport({width:390,height:844,isMobile:true,hasTouch:true});
        await tab.setCookie(...Object.entries({TOPCOAT:'1',HOME_WORLD:world,HIDE_ADS:'true',
            theme_mode:'dark',theme_palette:'ishgard'}).map(([name,value])=>({url:base.href,name,value})));
        const script=await tab.evaluateOnNewDocument(()=>{
            const WS=WebSocket;
            window.WebSocket=class extends EventTarget{
                constructor(url){
                    super();this.url=url;this.readyState=WS.OPEN;
                    (window.alertSockets??=[]).push(this);
                    setTimeout(()=>this.onopen?.());
                }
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
        const href=selector=>tab.$eval(selector,a=>a.getAttribute('href'));
        const loginDraft=async()=>new URL(new URL(await href('#tc-alert-login'),base).searchParams.get('next'),base);
        const inView=selector=>tab.$eval(selector,n=>n.getBoundingClientRect().bottom<=innerHeight-58);
        const hqPath='/item/'+world+'/5057?quality=hq';
        assert.equal(await href('#tc-alert-item'),hqPath);
        assert.equal(await tab.$('#tc-alert-search'),null);
        assert.ok(await inView(rule+' button'),'The save action fits above phone navigation');
        assert.equal(await tab.$eval(rule+' [name=market]',el=>el.value),world);
        assert.equal(await tab.$eval(rule+' [name=hq]',el=>el.checked),true);
        const scope=await tab.$eval(rule+' [name=market]',el=>Number(el.selectedOptions[0].dataset.scope.split(':')[1]));
        await tab.type(rule+' [name=price]','1250');
        await tab.select(rule+' [name=cooldown]','900');
        const next=await loginDraft();
        assert.equal(next.pathname,'/alerts');
        for(const [k,v] of Object.entries({tab:'new',item:'5057',market:world,price:'1250',hq:'1',cooldown:'900'})){
            assert.equal(next.searchParams.get(k),v,'Guest sign-in keeps '+k);
        }
        const change=new URL(await href('#tc-alert-change'),base);
        assert.equal(change.searchParams.has('price'),false,'Do not apply one item’s target to another');
        assert.equal(change.searchParams.get('hq'),'1');
        assert.equal(change.searchParams.get('market'),world);
        await snap('guest-new');
        await nav(rule+' button');
        await tab.waitForFunction(()=>window.sendOffer&&document.querySelector('#tc-local-rules')?.innerText.includes('Iron Ingot'));
        const guest=await tab.evaluate(()=>JSON.parse(localStorage.getItem('ultros.guest_alerts.v1'))[0]);
        assert.equal(guest.price_threshold,1250);
        assert.equal(guest.cooldown_seconds,900);
        assert.equal(guest.world_selector.World,scope);
        assert.equal(await href('#tc-local-rules li a'),hqPath);
        await snap('guest-rules');
        await visit('/items');
        await tab.waitForFunction(()=>!!window.sendOffer);
        assert.deepEqual(await tab.evaluate(()=>window.guestSubscription.filter),{Items:[5057]});
        // A freeze alone and a cached navigation can deliver different
        // combinations of events. Each round trip must restore one listener.
        for (const navigation of [false,true]) {
            const count=await tab.evaluate(navigation=>{
                const n=window.alertSockets.length;
                window.sendOffer=null;
                if(navigation)window.dispatchEvent(new PageTransitionEvent('pagehide',{persisted:true}));
                document.dispatchEvent(new Event('freeze'));
                if(window.alertSockets.at(-1).readyState!==3)throw Error('Guest socket not retired');
                document.dispatchEvent(new Event('resume'));
                if(navigation)window.dispatchEvent(new PageTransitionEvent('pageshow',{persisted:true}));
                return n;
            },navigation);
            await tab.waitForFunction(()=>!!window.sendOffer);
            assert.equal(await tab.evaluate(()=>window.alertSockets.length),count+1);
        }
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
        assert.equal(await href('#tc-local-history li a'),hqPath);
        await tab.click('#tc-local-history li button');
        await tab.waitForFunction(()=>JSON.parse(localStorage.getItem('ultros.inbox.local.v1'))[0].read);
        assert.ok(!tab.url().includes('full=1'));
        await tab.removeScriptToEvaluateOnNewDocument(script.identifier);
        await visit('/alerts?tab=new&kind=stock&item=5057&market='+world);
        assert.equal(await tab.$(rule),null,'Account-only rules must not become browser price alerts');
        assert.equal((await loginDraft()).searchParams.get('kind'),'stock');
        await tab.setJavaScriptEnabled(false);
        await visit(next.pathname+next.search);
        assert.equal((await loginDraft()).searchParams.get('price'),'1250');
        assert.equal(await href('#tc-alert-item'),hqPath);
        await nav('#tc-alert-change');
        await tab.type('#tc-alert-search [name=find]','Iron Ingot');
        await nav('#tc-alert-search button');
        await nav('#tc-create-alert .tc-access-tags a[href*="item=5057"]');
        assert.equal(await tab.$eval(rule+' [name=price]',el=>el.value),'');
        assert.equal(await tab.$eval(rule+' [name=hq]',el=>el.checked),true);
        assert.equal(await tab.$eval(rule+' [name=market]',el=>el.value),world);
        await tab.setJavaScriptEnabled(true);
        if(process.env.TEST_AUTH!=='1')return;
        await tab.evaluate(guest=>localStorage.setItem('ultros.guest_alerts.v1',JSON.stringify([
            guest,{...guest,id:crypto.randomUUID(),price_threshold:1300,enabled:false}
        ])),guest);
        await visit('/test/login?'+new URLSearchParams({user_id:user,username:'Alert'+seed,redirect:next.pathname+next.search}));
        await visible('#tc-adopt button');
        assert.equal(await tab.$eval(rule+' [name=price]',el=>el.value),'1250');
        assert.equal(await tab.$eval(rule+' [name=cooldown]',el=>el.value),'900');
        assert.equal(await tab.$eval(rule+' [name=hq]',el=>el.checked),true);
        assert.equal(await tab.$$eval('.tc-alert-kinds a',nodes=>nodes.length),3);
        assert.ok(await inView(rule+' button'),'The account action fits above phone navigation');
        await snap('account-new');
        await tab.click(rule+' [name=hq]');
        await tab.select(rule+' [name=market]','Aether');
        await nav('.tc-alert-kinds a[href*="kind=stock"]');
        assert.equal(await tab.$eval(rule+' [name=hq]',el=>el.checked),false);
        assert.equal(await tab.$eval(rule+' [name=market]',el=>el.value),'Aether');
        await nav('.tc-alert-kinds a[href*="kind=price"]');
        assert.equal(await tab.$eval(rule+' [name=price]',el=>el.value),'1250');
        await nav('.tc-alert-all');
        assert.equal(await tab.$$eval('.tc-alert-kinds a',nodes=>nodes.length),7);
        await tab.setViewport({width:1440,height:900});
        await visit('/alerts?tab=rules');
        await visible('#tc-adopt button');
        assert.ok(await tab.$('#tc-adopt input:not(:checked)'));
        await nav('#tc-adopt button');
        const saved=await api('alerts');
        assert.equal(saved.length,1);
        assert.equal(await href('#tc-rules [data-rule] a'),hqPath);
        assert.deepEqual(await tab.evaluate(()=>JSON.parse(localStorage.getItem('ultros.guest_alerts.v1')).map(r=>r.enabled)),[false],
            'Paused rules stay local until explicitly enabled');
        assert.equal(saved[0].trigger.hq_only,true);
        assert.equal(saved[0].trigger.price_threshold,1250);
        assert.ok(await tab.evaluate(([owner,id])=>JSON.parse(localStorage.getItem('ultros:guest-alert-adoption:v1:'+owner+':'+id)).alert_id,[user,guest.id]));
        await visible('#tc-adopt input');
        assert.ok(await tab.$('#tc-adopt button:disabled'));
        await tab.click('#tc-adopt input');
        await nav('#tc-adopt button');
        const resumed=(await api('alerts')).find(r=>r.trigger.price_threshold===1300);
        assert.ok(resumed?.enabled,'Only an explicit choice activates a previously paused rule');
        assert.equal(await tab.evaluate(()=>JSON.parse(localStorage.getItem('ultros.guest_alerts.v1')).length),0);
        await api('alerts/'+resumed.id,'DELETE');
        await tab.evaluate(guest=>localStorage.setItem('ultros.guest_alerts.v1',JSON.stringify([guest])),guest);
        await visit('/alerts?tab=rules');
        await nav('#tc-adopt button');
        assert.equal((await api('alerts')).length,1,'Receipt prevents duplicate adoption');
        await nav('#tc-rules button[value=pause]');
        assert.equal((await api('alerts'))[0].enabled,false);
        await nav('#tc-rules button[value=resume]');
        await reveal(tab,'#tc-rules a[href*="edit="]');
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
            if(kind==='median'){
                await tab.waitForFunction(()=>/NQ|unavailable/.test(document.querySelector('#tc-alert-median')?.textContent));
                if(await tab.$('#tc-alert-median [data-hq]')){
                    const requests=()=>resources.filter(path=>path.startsWith('/market-beta/median')).length;
                    const initial=requests();
                    await tab.click(rule+' [name=hq]');
                    assert.doesNotMatch(await tab.$eval('#tc-alert-median',el=>el.innerText),/NQ/);
                    await tab.click(rule+' [name=hq]');
                    assert.match(await tab.$eval('#tc-alert-median',el=>el.innerText),/NQ/);
                    const percent=async value=>{
                        await tab.$eval(rule+' [name=percent]',el=>el.select());
                        await tab.type(rule+' [name=percent]',value);
                    };
                    await percent('50');
                    for(const values of await tab.$$eval('#tc-alert-median [data-hq]',rows=>rows.map(row=>
                        [...row.querySelectorAll('.tc-gil')].map(n=>Number(n.textContent.replaceAll(',','')))))){
                        if(values.length===2)assert.equal(values[1],Math.floor(values[0]/2));
                    }
                    await percent('20');
                    assert.equal(requests(),initial,'One request provides all percentages and both qualities');
                }
                await snap('median');
                // Complete two markets out of order while the player edits
                // quality and discount. The older result must never win.
                const race=await tab.$eval(rule,async form=>{
                    const {market,percent,hq}=form.elements;
                    const output=form.querySelector('#tc-alert-median');
                    const original=market.value;
                    const calls=[],send=window.fetch;
                    window.fetch=(url,options)=>{
                        if(!String(url).startsWith('/market-beta/median'))return send(url,options);
                        return new Promise(resolve=>calls.push({signal:options.signal,finish:median=>{
                            const html=[false,true].map(hq=>`<span data-hq="${hq}">${hq?'HQ':'NQ'} · Median <span class="tc-gil" data-median="${median}">${median}</span><span data-cap><span></span><span class="tc-gil"></span></span></span>`).join('');
                            resolve(new Response(JSON.stringify({t:'snapshot',html})+'\n',{headers:{'Content-Type':'application/x-ndjson'}}));
                        }}));
                    };
                    const frame=()=>new Promise(requestAnimationFrame);
                    const change=async value=>{
                        market.value=value;
                        market.dispatchEvent(new Event('change',{bubbles:true}));
                        await frame();
                    };
                    try{
                        await change('Aether');
                        await change(original);
                        if(calls.length!==2)return {calls:calls.length};
                        percent.value='50';
                        percent.dispatchEvent(new Event('input'));
                        hq.checked=true;
                        hq.dispatchEvent(new Event('change'));
                        calls[1].finish(802);
                        await frame();
                        calls[0].finish(100);
                        await frame();
                        const result={count:calls.length,aborted:calls[0].signal.aborted,prices:output.innerText};
                        form.reset();
                        await frame();
                        return {...result,reset:output.innerText};
                    }finally{window.fetch=send;}
                });
                assert.equal(race.count,2);
                assert.ok(race.aborted);
                assert.match(race.prices,/HQ .*802.*401/);
                assert.doesNotMatch(race.prices,/NQ/);
                assert.match(race.reset,/NQ .*802.*641/);
            }
            assert.equal(await tab.$eval(rule+' [name=kind]',el=>el.value),kind);
            const action=kind==='list'||kind==='update'?'subscribe':'create';
            await nav(rule+' button[value='+action+']');
        }
        await snap('account');
        assert.deepEqual((await api('alerts')).map(row=>row.trigger.type).sort(),[
            'back_in_stock','below_median','below_threshold','list_item_threshold','list_update','retainer_sold','retainer_undercut'
        ]);
        await tab.setViewport({width:320,height:820,isMobile:true,hasTouch:true});
        await visit('/alerts?tab=rules');
        await snap('account-mobile');
        await visible('.tc-rule-filter input');
        await tab.type('.tc-rule-filter input','no matching rule');
        assert.equal(await tab.$$eval('[data-rule]:not([hidden])',rows=>rows.length),0);
        assert.match(await tab.$eval('.tc-filtered',n=>n.textContent),/^0 of 7/);
        await tab.keyboard.press('Escape');
        await tab.waitForFunction(()=>document.querySelectorAll('[data-rule]:not([hidden])').length===7);
        await visit('/alerts?tab=destinations');
        await snap('destinations-mobile');
        assert.equal(await tab.$('[data-destination] button[value=remove]'),null);
        await nav('#tc-new-destination [value=dm]');
        const dm=(await api('endpoints')).find(row=>row.method==='DiscordDm');
        assert.ok(dm);
        for(const [kind,type] of [['list','list_item_threshold'],['update','list_update']]){
            const original=(await api('alerts')).find(row=>row.trigger.type===type);
            const [inbox]=original.endpoint_ids;
            // Only the paused rule points at the DM. Restore inbox delivery before resuming.
            await api('alerts/'+original.id,'PATCH',{enabled:false,endpoint_ids:[dm.id],cooldown_seconds:5400});
            if(kind==='update'){
                await visit('/alerts?tab=new&kind=update');
                await tab.select(rule+' select[name=list]',String(listId));
                await nav(rule+' button[value=create]');
                assert.equal(new URL(tab.url()).searchParams.get('list'),String(listId));
                const pending=(await api('alerts')).find(row=>row.id===original.id);
                assert.equal(pending.enabled,false,'General creation must ask before resuming an existing subscription');
                assert.deepEqual(pending.endpoint_ids,[dm.id]);
                assert.equal(pending.cooldown_seconds,5400);
            }else{
                await visit('/alerts?tab=new&kind=list&list='+listId);
            }
            assert.equal(await tab.$eval(rule+' [name=id]',el=>Number(el.value)),original.id);
            assert.deepEqual(await tab.$$eval(rule+' [name=endpoint]:checked',els=>els.map(el=>Number(el.value))),[dm.id]);
            assert.match(await tab.$eval(rule+' button[value=subscribe]',el=>el.textContent),/resume/i);
            const subscriptions=async()=>(await api('alerts'))
                .filter(row=>row.trigger.type.startsWith('list_'))
                .map(({id,enabled,endpoint_ids,cooldown_seconds})=>({id,enabled,endpoint_ids,cooldown_seconds}))
                .sort((a,b)=>a.id-b.id);
            const beforeMismatch=await subscriptions();
            const mismatched=await tab.$eval(rule,async form=>{
                const body=new URLSearchParams(new FormData(form,form.querySelector('button[value=subscribe]')));
                body.set('kind',body.get('kind')==='list'?'update':'list');
                const action=form.getAttribute('action');
                return {action,url:(await fetch(action,{method:'POST',body})).url};
            });
            assert.equal(new URL(mismatched.action,base).pathname,'/market-beta/alerts');
            assert.match(mismatched.url,/status=failed/,'A rule ID from the other trigger cannot be reused');
            assert.deepEqual(await subscriptions(),beforeMismatch,'A mismatched rule ID must leave both subscriptions untouched');
            await tab.click(rule+' [name=endpoint][value="'+inbox+'"]');
            await tab.click(rule+' [name=endpoint][value="'+dm.id+'"]');
            await nav(rule+' button[value=subscribe]');
            const rows=await api('alerts');
            assert.equal(rows.length,7,'The list shortcut must not add a duplicate');
            const edited=rows.find(row=>row.id===original.id);
            assert.ok(edited.enabled);
            assert.equal(edited.cooldown_seconds,5400);
            assert.deepEqual(edited.endpoint_ids,[inbox]);
        }
        await visit('/alerts?tab=new&kind=list&list=-1');
        assert.equal(await tab.$(rule),null,'An unavailable list cannot silently select another list');
        await visit('/alerts?tab=new&kind=list');
        await tab.select(rule+' select[name=list]',String(listId));
        await nav(rule+' button[value=create]');
        const extra=(await api('alerts')).filter(row=>row.trigger.type==='list_item_threshold');
        assert.equal(extra.length,2,'The general new-rule flow still creates a separate rule');
        await api('alerts/'+extra.find(row=>row.cooldown_seconds===3600).id,'DELETE');
        await visit('/alerts?tab=destinations');
        const remove='[data-destination="'+dm.id+'"] [value=remove]';
        await reveal(tab,remove);
        await nav(remove);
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
