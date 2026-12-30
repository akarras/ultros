const {test}=require('node:test');
const assert=require('node:assert/strict');
const {readFileSync}=require('node:fs');
const source=readFileSync(require.resolve('../ultros/static/workspace-guest-alerts.js'),'utf8');
const guest=import('data:text/javascript;base64,'+Buffer.from(source).toString('base64'));
const locks={request:(_,action)=>Promise.resolve().then(action)};

// A version upgrade waits for every connection on the old version to close.
// Same-version opens succeed immediately and do not get an upgrade event.
function transferDB(){
    const requests=[];
    let current=0,connections=0;
    function drain(){
        while(requests.length){
            const {version,request}=requests[0];
            const next=version??(current||1);
            if(next>current&&connections)return;
            requests.shift();
            if(next<current){
                request.error={name:'VersionError'};
                request.onerror();
                continue;
            }
            connections++;
            request.result={version:next,close(){connections--;queueMicrotask(drain);}};
            if(next!==current){
                current=next;
                request.onupgradeneeded();
            }
            request.onsuccess();
        }
    }
    return {
        open(_,version){
            const request={};
            requests.push({request,version});
            queueMicrotask(drain);
            return request;
        },
        get connections(){return connections;},
    };
}

function mockGlobals(t,overrides){
    for(const [name,value] of Object.entries(overrides)){
        const previous=Object.getOwnPropertyDescriptor(globalThis,name);
        Object.defineProperty(globalThis,name,{value,configurable:true});
        t.after(()=>previous?Object.defineProperty(globalThis,name,previous):delete globalThis[name]);
    }
}

const worldData=[
    {id:1,name:'North-America',datacenters:[{id:4,name:'Aether',worlds:[{id:63,name:'Gilgamesh'},{id:79,name:'Cactuar'}]},
        {id:5,name:'Primal',worlds:[{id:64,name:'Leviathan'}]}]},
    {id:2,name:'Europe',datacenters:[{id:6,name:'Chaos',worlds:[{id:21,name:'Moogle'}]}]}
];
const base={enabled:true,item_id:5057,hq_only:false,world_selector:{World:63},price_threshold:1200,cooldown_seconds:60};
const offer=(id,price,world_id=63,hq=false)=>[{id,item_id:5057,world_id,hq,price_per_unit:price},{}];
const event={item_id:5057,listings:[offer(1,1100),offer(2,1200,63,true),offer(3,600,79),offer(4,500,64),offer(5,400,21)]};
test('guest matching uses the cheapest listing in the selected scope, including exact thresholds',async()=>{
    const {marketIndex,bestMatch}=await guest;
    const {worlds}=marketIndex(worldData);
    for(const [scope,expect] of [[{World:63},1],[{Datacenter:4},3],[{Region:1},4],[{Region:2},5],[{World:100},undefined]]){
        assert.equal(bestMatch({...base,world_selector:scope},event,worlds,0)?.id,expect);
    }
    assert.equal(bestMatch({...base,hq_only:true},event,worlds,0).id,2);
    assert.equal(bestMatch({...base,hq_only:true,price_threshold:1199},event,worlds,0),undefined);
});
test('guest matching fails closed on unknown scopes, wrong items, disabled rules and cooldown',async()=>{
    const {marketIndex,bestMatch}=await guest;
    const {worlds}=marketIndex(worldData);
    const recent={...base,last_fired_at:new Date(0).toISOString()};
    for(const patch of [{enabled:false},{item_id:42},{world_selector:{}},{world_selector:{World:null}},{world_selector:{Bad:1}},recent]){
        assert.equal(bestMatch({...base,...patch},event,worlds,59999),undefined);
    }
    assert.equal(bestMatch(recent,event,worlds,60000).id,1);
    assert.equal(bestMatch(base,{...event,listings:[offer(3,100,999)]},worlds,0),undefined);
});

test('local discounts round the inclusive alert cap down',async()=>{
    const js=readFileSync(require.resolve('../ultros/static/workspace-alerts.js'),'utf8');
    const {priceCap}=await import('data:text/javascript;base64,'+Buffer.from(js).toString('base64'));
    assert.equal(priceCap(101,30),70);
    assert.equal(priceCap(500,30),350);
    assert.equal(priceCap(1,90),0);
    assert.equal(priceCap(4294967295,5),4080218930);
});

test('the first guest transfer starts live inbox delivery without a reload, even on partial success',async t=>{
    const {notifications}=await import('../ultros/static/workspace-inbox.js');
    const events=new EventTarget(),doc=new EventTarget(),page=new AbortController();
    const key='ultros.guest_alerts.v1';
    const storage=new Map([[key,JSON.stringify(['one','two','three'].map(id=>({...base,id})))]]);
    const read=k=>JSON.parse(storage.get(k)??'null');
    const sent=[];
    let socket;
    class Socket {
        constructor(){socket=this;queueMicrotask(()=>this.onopen());}
        send(data){
            sent.push(JSON.parse(data));
            this.onmessage({data:JSON.stringify({Subscribed:{subscription_id:1}})});
        }
        close(){}
    }
    mockGlobals(t,{
        document:doc,window:events,addEventListener:events.addEventListener.bind(events),
        location:new URL('https://ultros.invalid/alerts'),navigator:{onLine:true,locks},WebSocket:Socket,
        localStorage:{getItem:k=>storage.get(k)??null,setItem:(k,v)=>storage.set(k,v)}
    });
    t.after(()=>{events.dispatchEvent(new Event('pagehide'));page.abort();});
    const button={},panel={},rendered=Promise.withResolvers();
    const message={replaceChildren(...children){this.children=children;}};
    const badge={
        hasAttribute(name){return name in this;},
        getAttribute(name){return this[name];},
        setAttribute(name,value){this[name]=value;},
        removeAttribute(name){delete this[name];},
    };
    let transfers=0,checks=0,visits=0,unread='0';
    const panels=[];
    const runtime={
        notificationCount:async()=>{checks++;return [unread,transfers>0];},
        transferAlert:async()=>++transfers===2?0:transfers,
        instantiate:(_,fields)=>{panels.push(fields);return panel;},
    };
    const nodes={
        '#tc-alerts':{dataset:{unread:'0'}},'#tc-alert-message':message,
        '#tc-adopt':{append:()=>rendered.resolve()},button,input:{checked:false},
    };
    notifications({
        viewer:'42',one:selector=>nodes[selector],all:selector=>selector==='[data-badge]'?[badge]:[],
        link:(href,textContent)=>({href,textContent}),read,revision:'',signal:page.signal,
        state:async()=>runtime,visit:()=>visits++,
    });
    await rendered.promise;
    assert.equal(checks,1);
    assert.deepEqual(sent,[]);
    await button.onclick();
    assert.equal(checks,2,'check eligibility once per batch');
    assert.deepEqual(sent,[{SubscribeNotifications:{subscription_id:1,expected_user_id:'42'}}]);
    assert.equal(transfers,3,'a rejected rule must not block later rules');
    assert.deepEqual(read(key).map(rule=>rule.id),['two']);
    assert.deepEqual(panels,[{count:3,paused:0,total:3},{count:1,paused:0,total:1}]);
    assert.equal(visits,0,'partial transfer keeps the current page');
    assert.match(message.textContent,/transfer all alerts/);
    assert.equal(badge.textContent,'');
    t.mock.timers.enable({apis:['setTimeout']});
    // The account can have other unread mail in addition to this event.
    unread='2';
    const notification={title:'Iron Ore price alert',body:'100 gil each'};
    socket.onmessage({data:JSON.stringify({SubscriptionEvent:{subscription_id:1,event:{Notification:notification}}})});
    assert.deepEqual(message.children,[notification.title+' ',{href:'/alerts?tab=inbox',textContent:'View inbox'}]);
    t.mock.timers.tick(350);
    await new Promise(resolve=>setImmediate(resolve));
    assert.equal(checks,3,'refresh the count after delivery');
    assert.equal(badge.textContent,'2');
    assert.equal(badge.getAttribute('aria-label'),'2 unread notifications');
    assert.equal(sent.length,1,'keep the live subscription');
    assert.equal(visits,0);
    await button.onclick();
    assert.equal(transfers,4,'retry only the unsaved rule');
    assert.deepEqual(read(key),[]);
    assert.equal(visits,1);
    assert.equal(checks,3,'keep the subscription when retrying');
});

test('a live notification retries the unread count without reconnecting the socket',async t=>{
    const {notifications}=await import('../ultros/static/workspace-inbox.js?retry');
    const events=new EventTarget(),doc=new EventTarget();
    const page={'#tc-alerts':{dataset:{unread:'0'}},'#tc-alert-message':{replaceChildren(){}}};
    const badge={
        getAttribute(key){return this[key];},setAttribute(key,value){this[key]=value;},
        hasAttribute(key){return key in this;},
    };
    let socket,connections=0,closed=0,checks=0;
    class Socket{
        constructor(){socket=this;connections++;queueMicrotask(()=>this.onopen());}
        send(){this.onmessage({data:JSON.stringify({Subscribed:{subscription_id:1}})});}
        close(){closed++;}
    }
    mockGlobals(t,{
        document:doc,window:events,addEventListener:events.addEventListener.bind(events),
        location:new URL('https://ultros.invalid/alerts'),navigator:{onLine:true},WebSocket:Socket,
    });
    t.mock.timers.enable({apis:['setTimeout']});
    const advance=async ms=>{
        t.mock.timers.tick(ms);
        await new Promise(resolve=>setImmediate(resolve));
    };
    const responses=[['0',true],['retry',false],new Error('offline'),['2',true],['retry',false]];
    const runtime={notificationCount:async()=>{
        const result=responses[checks++];
        if(result instanceof Error)throw result;
        return result;
    }};
    notifications({
        viewer:'42',one:s=>page[s],all:s=>s==='[data-badge]'?[badge]:[],read:()=>[],link:()=>({}),
        state:async()=>runtime,signal:new AbortController().signal,
    });
    await advance(0);
    const notify=()=>socket.onmessage({data:JSON.stringify({SubscriptionEvent:{
        subscription_id:1,event:{Notification:{title:'New alert'}},
    }})});
    notify();
    await advance(350);
    assert.equal(checks,2);
    await advance(1000);
    assert.equal(checks,3);
    await advance(1999);
    assert.equal(checks,3,'a second failure must back off');
    await advance(1);
    assert.equal(badge.textContent,'2');
    assert.equal(connections,1);
    assert.equal(closed,0);
    notify();
    await advance(350);
    events.dispatchEvent(new Event('pagehide'));
    await advance(60000);
    assert.equal(checks,5,'teardown cancels the pending count retry');
});

test('a reconnected guest adoption prompt cannot duplicate a pending transfer without Web Locks',async t=>{
    const {enable}=await guest;
    const guestKey='ultros.guest_alerts.v1';
    const storage=new Map([[guestKey,JSON.stringify([{...base,id:'one'}])]]);
    let online,attempts=0,visits=0;
    mockGlobals(t,{
        addEventListener(type,handler){if(type==='online')online=handler;},navigator:{},indexedDB:transferDB(),
        localStorage:{getItem:k=>storage.get(k)??null,setItem:(k,v)=>storage.set(k,v)},
    });
    const buttons=[],reply=Promise.withResolvers();
    const runtime={
        instantiate(){const button={};buttons.push(button);return {button};},
        transferAlert:async()=>{attempts++;return reply.promise;},
    };
    const nodes={'#tc-adopt':{append(){}},input:{checked:false}};
    await enable({page:{},viewer:'42',one:(selector,node)=>node?.[selector]??nodes[selector],guestKey,
        state:async()=>runtime,refreshInbox(){},visit:()=>visits++});
    const first=buttons[0].onclick();
    await online();
    const second=buttons[1].onclick();
    reply.resolve(7);
    await Promise.all([first,second]);
    assert.equal(attempts,1);
    assert.equal(visits,1);
    assert.deepEqual(JSON.parse(storage.get(guestKey)),[]);
});

test('two tabs without Web Locks wait for one guest transfer and share its receipt',async t=>{
    const guestKey='ultros.guest_alerts.v1';
    const storage=new Map([[guestKey,JSON.stringify([{...base,id:'one'}])]]);
    const reply=Promise.withResolvers();
    let attempts=0;
    mockGlobals(t,{
        addEventListener(){},navigator:{},indexedDB:transferDB(),
        localStorage:{getItem:k=>storage.get(k)??null,setItem:(k,v)=>storage.set(k,v)},
    });
    async function tab(tag){
        const {enable}=await import('../ultros/static/workspace-guest-alerts.js?tab='+tag);
        const button={},nodes={'#tc-adopt':{append(){}},button,input:{checked:false}};
        const runtime={instantiate:()=>({}),transferAlert:async()=>{attempts++;return reply.promise;}};
        await enable({page:{},viewer:'42',one:s=>nodes[s],guestKey,state:async()=>runtime,refreshInbox(){},visit(){}});
        return button;
    }
    const tabs=await Promise.all([tab('a'),tab('b')]);
    const pending=tabs.map(button=>button.onclick());
    await new Promise(resolve=>setImmediate(resolve));
    assert.equal(attempts,1);
    assert.equal(indexedDB.connections,1);
    reply.resolve(17);
    await Promise.all(pending);
    assert.equal(attempts,1,'the waiting tab must re-read the rules under the lock');
    assert.equal(indexedDB.connections,0);
    assert.deepEqual(JSON.parse(storage.get(guestKey)),[]);
    assert.deepEqual(JSON.parse(storage.get('ultros:guest-alert-adoption:v1:42:one')),{alert_id:17});
});

test('blocked IndexedDB keeps the guest rule available for a locked retry',async t=>{
    const {enable}=await guest;
    const guestKey='ultros.guest_alerts.v1';
    const storage=new Map([[guestKey,JSON.stringify([{...base,id:'one'}])]]);
    mockGlobals(t,{
        addEventListener(){},navigator:{},indexedDB:{open(){
            const request={error:{name:'SecurityError'}};
            queueMicrotask(()=>request.onerror());
            return request;
        }},
        localStorage:{getItem:k=>storage.get(k)??null,setItem:(k,v)=>storage.set(k,v)},
    });
    let attempts=0;
    const button={},message={},nodes={'#tc-adopt':{append(){}},'#tc-alert-message':message,button,input:{checked:false}};
    const runtime={instantiate:()=>({}),transferAlert:async()=>++attempts};
    await enable({page:{},viewer:'42',one:s=>nodes[s],guestKey,state:async()=>runtime,refreshInbox(){},visit(){}});
    await button.onclick();
    assert.equal(attempts,0);
    assert.match(message.textContent,/storage/);
    assert.equal(JSON.parse(storage.get(guestKey)).length,1);
    navigator.locks=locks;
    await button.onclick();
    assert.equal(attempts,1);
    assert.deepEqual(JSON.parse(storage.get(guestKey)),[]);
});

test('a changed account stops adoption before later rules or their receipts are touched',async t=>{
    const {enable}=await guest;
    const guestKey='ultros.guest_alerts.v1';
    const storage=new Map([[guestKey,JSON.stringify(['one','two','three'].map(id=>({...base,id})))]]);
    mockGlobals(t,{
        addEventListener(){},navigator:{locks},
        localStorage:{getItem:k=>storage.get(k)??null,setItem:(k,v)=>storage.set(k,v)},
    });
    const button={},message={},panels=[];
    const nodes={'#tc-adopt':{append(){}},'#tc-alert-message':message,button,input:{checked:false}};
    let attempts=0,visits=0;
    const runtime={
        instantiate:(_,fields)=>{panels.push(fields);return {};},
        transferAlert:async()=>++attempts===2?Number('changed'):attempts,
    };
    await enable({page:{},viewer:'42',one:selector=>nodes[selector],guestKey,
        state:async()=>runtime,refreshInbox(){},visit:()=>visits++});
    await button.onclick();
    assert.equal(attempts,2);
    assert.deepEqual(JSON.parse(storage.get(guestKey)).map(row=>row.id),['two','three']);
    assert.deepEqual([...storage.keys()],[guestKey,'ultros:guest-alert-adoption:v1:42:one']);
    assert.deepEqual(panels.at(-1),{count:2,paused:0,total:2});
    assert.equal(visits,0);
    assert.ok(message.textContent);
});

test('only a valid adoption receipt can remove a guest rule without a successful transfer',async t=>{
    const {enable}=await guest;
    const guestKey='ultros.guest_alerts.v1',prefix='ultros:guest-alert-adoption:v1:42:';
    const ids=['invalid','confirmed','wrong-type','outside-i32','new'];
    const storage=new Map([
        [guestKey,JSON.stringify(ids.map((id,item_id)=>({...base,id,item_id})))],
        [prefix+'invalid','{'],[prefix+'confirmed','{"alert_id":17}'],
        [prefix+'wrong-type','{"alert_id":"17"}'],[prefix+'outside-i32','{"alert_id":2147483648}'],
    ]);
    mockGlobals(t,{
        addEventListener(){},navigator:{locks},
        localStorage:{getItem:k=>storage.get(k)??null,setItem:(k,v)=>storage.set(k,v)},
    });
    const button={},nodes={'#tc-adopt':{append(){}},button,input:{checked:false}};
    const attempts=[];
    const runtime={
        instantiate:()=>({}),
        transferAlert:async(_,rule)=>{
            const id=ids[rule.item_id];
            attempts.push(id);
            return id==='new'?18:0;
        },
    };
    await enable({page:{},viewer:'42',one:selector=>nodes[selector],guestKey,
        state:async()=>runtime,refreshInbox(){},visit(){}});
    await button.onclick();
    assert.deepEqual(attempts,['invalid','wrong-type','outside-i32','new']);
    assert.deepEqual(JSON.parse(storage.get(guestKey)).map(r=>r.id),['invalid','wrong-type','outside-i32']);
    assert.equal(JSON.parse(storage.get(prefix+'new')).alert_id,18);
});

test('Web Push removal uses the form URL even when its action property is the submit button',async t=>{
    const {enable}=await import('../ultros/static/workspace-alerts.js');
    const submitter={name:'action',value:'remove'};
    let submit,request,removed=0;
    const form={
        action:submitter,isConnected:true,
        getAttribute:key=>key==='action'?'/market-beta/alerts':null,
        addEventListener(type,listener){if(type==='submit')submit=listener;},
    };
    const subscription={endpoint:'https://push.invalid/browser',unsubscribe:async()=>removed++};
    mockGlobals(t,{
        isSecureContext:false,
        navigator:{serviceWorker:{getRegistration:async()=>({pushManager:{getSubscription:async()=>subscription}})}},
        FormData:class extends URLSearchParams{
            constructor(_,button){super({viewer:'42',id:'5',[button.name]:button.value});}
        },
        fetch:async(url,options)=>{
            request={url,...options};
            return {ok:true,json:async()=>({push_endpoint:subscription.endpoint})};
        },
    });
    enable({one:selector=>selector==='#tc-push-enable'?{}:null,
        all:selector=>selector.includes('[data-push=true]')?[form]:[],visit(){}});
    await submit({target:form,submitter,preventDefault(){}});
    assert.equal(request.url,'/market-beta/alerts');
    assert.equal(request.method,'POST');
    assert.equal(request.headers['X-Ultros-Unsubscribe'],'1');
    assert.equal(request.body.get('action'),'remove');
    assert.equal(removed,1);
});

test('failed Web Push removal restores the control and cannot write into a later page',async t=>{
    const {enable}=await import('../ultros/static/workspace-alerts.js');
    let submit,focus=0,visits=0;
    const message={id:'tc-alert-message'};
    const button={setAttribute(k,v){this[k]=v;},focus(){focus++;}};
    const form={isConnected:true,getAttribute:()=>'/market-beta/alerts',
        addEventListener(type,listener){if(type==='submit')submit=listener;}};
    const body={};
    mockGlobals(t,{
        document:{body,activeElement:body},isSecureContext:false,FormData:URLSearchParams,
        fetch:async()=>({ok:false}),
    });
    const nodes={'#tc-push-enable':{},'#tc-alert-message':message};
    enable({one:selector=>form.isConnected?nodes[selector]:null,
        all:selector=>selector.includes('[data-push=true]')?[form]:[],visit:()=>visits++});
    const remove=()=>submit({target:form,submitter:button,preventDefault(){}});
    await remove();
    assert.equal(button.disabled,false);
    assert.equal(button['aria-describedby'],message.id);
    assert.match(message.textContent,/confirm removal/);
    assert.equal(focus,1);
    const pending=remove();
    form.isConnected=false;
    await pending;
    assert.equal(focus,1);
    assert.equal(visits,0);
});
