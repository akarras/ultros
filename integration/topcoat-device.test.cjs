// Run with node --test integration/topcoat-device.test.cjs
'use strict';
const assert=require('node:assert/strict');
const {test}=require('node:test');
const {readFileSync}=require('node:fs');
const {setImmediate:flush}=require('node:timers/promises');

const owner='811000000000000001',other='811000000000000002';
const pending={id:'device:private',name:'Private shopping',revision:2,online:{owner,acknowledged:0,list_id:null}};
const local={id:'device:independent',name:'Supplies',revision:1};
const path='/list/device/device%3Aprivate';
const read=name=>readFileSync(require.resolve('../ultros/static/workspace-'+name+'.js'),'utf8');
const moduleURL=source=>'data:text/javascript;base64,'+Buffer.from(source).toString('base64');
// Exercise the published entry points with inert substitutes for IndexedDB,
// the optional WASM bundle and Topcoat templates. No server is needed.
const store=moduleURL(`
    export const guestLoad=async id=>fixture.records.find(r=>r.id===id);
    export const guestListRecords=async()=>JSON.stringify(fixture.records);
    export const encodeGuestListBackup=record=>{fixture.backups.push(record.name);return '{}';};
    export const guestSave=(...args)=>fixture.save(...args);
    export const guestWatch=(id,revision,callback)=>{fixture.notify=callback;return ()=>fixture.notify=null;};
    export const guestCreate=null,guestRemove=null,guestConnect=null,
        guestAcknowledge=null,decodeGuestListBackup=null;
`);
const codec=moduleURL('export default function init(){throw Error("Unexpected codec load")} export const DeviceList=null,online_payload=null,online_receipt=null;');
const editor=()=>import(moduleURL(read('device').replace('./guest-list-store.mjs',store).replace('./device_lists.js',codec)));
const directory=()=>import(moduleURL(read('lists').replace('/static/guest-list-store.mjs',store)));

const view=()=>import(moduleURL(readFileSync(require.resolve('../ultros/static/device-view.js'),'utf8')
    .replace('./editor.js',moduleURL('export const savedNames=()=>new Map(),remember=()=>{};'))));

test('device purchase edits never send a rounded Classic price back to the document',async()=>{
    const {progress}=await view();
    const row=JSON.parse('{"id":12,"quantity":2,"acquired":0,"target_price":9007199254740993}');
    assert.equal(row.target_price,9007199254740992);
    assert.deepEqual(progress(row,row.acquired+1),{action:'progress',rows:[[12,1]]});
});

test('device edits preserve zero targets and only a blank field clears them',async()=>{
    const {editedItem}=await view();
    const row={id:12,quantity:2,acquired:3,hq:false,target_price:0};
    for(const [value,expected] of [['0',0],['',null],['15',15]]){
        const fields={quantity:{valueAsNumber:2},acquired:{valueAsNumber:3},
            target_price:{value,valueAsNumber:value===''?NaN:Number(value)}};
        assert.deepEqual(editedItem(row,fields,false),{...row,target_price:expected});
    }
});

function element(tag,textContent=''){
    return Object.assign(new EventTarget(),{
        tag,textContent,children:[],dataset:{},isConnected:true,
        append(...nodes){this.children.push(...nodes);},
        prepend(...nodes){this.children.unshift(...nodes);},
        replaceChildren(...nodes){this.children=nodes;},
        setAttribute(){},focus(){},click(){},hasAttribute(){return false;},
        querySelector(selector){return this.children.find(n=>n.tag===selector);},
        querySelectorAll(){return [];}
    });
}
function setup({record=pending,viewer=owner,live=owner,offline=false}={}){
    const root=element('section'),devices=element('div');
    root.append(element('h1'),element('[role=status]'));
    root.hasAttribute=key=>offline && key==='data-offline-editor';
    const tools={dataset:{viewer}};
    const nodes={'.tc-tools':tools,'#tc-devices':devices,'.tc-dock':element('details'),'#tc-lists':element('div')};
    const one=s=>nodes[s];
    global.window=new EventTarget();
    global.document=Object.assign(new EventTarget(),{querySelector:one,createElement:element,head:element('head')});
    global.location={pathname:path,replace(url){fixture.redirects.push(url);}};
    global.fixture={root,devices,records:[local,record],requests:[],backups:[],redirects:[],live};
    global.fetch=async(url,init)=>{
        fixture.requests.push([url,init.cache,init.redirect]);
        return {ok:true,json:async()=>({id:await fixture.live})};
    };
    const helpers={one,all:()=>[],el:element,read:()=>null,signal:new AbortController().signal,
        link:(href,label)=>Object.assign(element('a',label),{href})};
    const controls=()=>root.querySelector('div').children;
    const button=text=>controls().find(n=>n.textContent===text);
    const locked=()=>{
        assert.notEqual(root.querySelector('h1').textContent,record.name);
        assert.ok(controls().every(n=>n.tag==='a' && (n.href==='/list'||n.href.startsWith('/login?'))));
        assert.deepEqual(fixture.redirects,[]);
        assert.deepEqual(fixture.backups,[]);
    };
    return Object.assign(fixture,{helpers,controls,button,locked});
}

// The Rust tests cover Loro. Here each write competes with a controllable
// IndexedDB revision and the codec records exactly what gets applied.
async function independent(){
    const f=setup({record:{...local,id:pending.id,snapshot:1},offline:true});
    const codec=moduleURL(`
        export default async function init(){}
        export const DeviceList={open:()=>fixture.doc},online_payload=null,online_receipt=null;
    `);
    const view=moduleURL('export const mount=(_,session)=>fixture.session=session;');
    const api=await import(moduleURL(read('device').replace('./guest-list-store.mjs',store)
        .replace('./device_lists.js',codec).replace('./device-view.js',view)));
    let snapshot=1;
    Object.assign(f,{api,changes:[],writes:[],merges:[],doc:{
        change(value){f.changes.push(JSON.parse(value));},
        merge(base,next){
            if(next===-1)throw Error('Incompatible history');
            f.merges.push([base,next]);
            snapshot=next;
        },
        read:()=>JSON.stringify({name:'Supplies '+snapshot,items:[]}),
        snapshot:()=>[snapshot,f.changes.length],
        free(){}
    }});
    f.save=async(id,revision,name,bytes,deviceOnly)=>{
        assert.equal(id,pending.id);
        assert.equal(deviceOnly,true);
        f.writes.push([revision,name,bytes]);
        if(f.race)f.race();
        if(f.records[1]?.revision!==revision || f.records[1].online)throw {code:'conflict'};
        return f.records[1]={id,revision:revision+1,snapshot:bytes,name};
    };
    f.advance=()=>{
        const revision=f.records[1].revision+1;
        f.records[1]={...f.records[1],revision,snapshot:revision};
    };
    await api.openDevice(f.root);
    return f;
}

test('device editor and picker retry the committed revision without repeating an edit',async()=>{
    for(const picker of [false,true]){
        const f=await independent();
        f.race=()=>{if(f.writes.length<3)f.advance();};
        if(picker)await f.api.addToDevice(pending.id,'',[{item_id:5}],[]);
        else assert.equal((await f.session.change({action:'undo'})).name,'Supplies 3');
        assert.deepEqual(f.merges,[[1,2],[2,3]]);
        assert.deepEqual(f.writes,[[1,'Supplies 1',[1,1]],[2,'Supplies 2',[2,1]],[3,'Supplies 3',[3,1]]]);
        assert.equal(f.changes.length,1);
        assert.deepEqual(f.requests,[]);
    }
});

test('retry is bounded and keeps the same draft through quota failure and manual recovery',async()=>{
    const f=await independent();
    f.race=f.advance;
    await assert.rejects(f.session.change({action:'progress'}),{code:'conflict',retryable:true});
    assert.equal(f.writes.length,16);
    f.race=()=>{throw {code:'quota'};};
    await assert.rejects(f.session.retry(),{code:'quota',retryable:true});
    f.race=null;
    assert.equal((await f.session.retry()).name,'Supplies 17');
    assert.equal(f.changes.length,1);
    assert.equal(f.records[1].revision,18);
    await assert.rejects(f.session.retry());
});

test('a missing, bound or incompatible revision cannot become a merge base',async()=>{
    for(const replacement of [null,{online:pending.online},{revision:2,online:pending.online},{revision:2,snapshot:-1}]){
        const f=await independent();
        f.race=()=>{f.records[1]=replacement && {...f.records[1],...replacement};};
        await assert.rejects(f.session.change({action:'undo'}),error=>!error.retryable);
        await assert.rejects(f.session.retry());
        assert.equal(f.writes.length,1);
        assert.deepEqual(f.merges,[]);
        assert.deepEqual(f.requests,[]);
    }
});

test('idle tabs import independent changes without writing, then stop on same-revision binding',async()=>{
    const f=await independent();
    let update;
    f.session.watch(record=>{update=f.session.refresh(record);});
    await flush();
    f.advance();
    await f.notify();
    assert.equal((await update).name,'Supplies 2');
    f.records[1]={...f.records[1],online:pending.online};
    await f.notify();
    assert.equal(await update,undefined);
    assert.equal(f.notify,null);
    await assert.rejects(f.session.change({action:'undo'}));
    assert.deepEqual(f.merges,[[1,2]]);
    assert.deepEqual(f.writes,[]);
    assert.deepEqual(f.requests,[]);
});

test('connected copies stay private in the offline shell and across sign-out and account changes',async()=>{
    assert.equal(Number(owner),Number(other));
    for(const config of [{offline:true},{viewer:''},{viewer:other},{live:other},{live:Number(owner)},{live:null}]){
        for(const binding of [{},{legacy:true,list_id:17},{list_id:17,acknowledged:2}]){
            const record={...pending,online:{...pending.online,...binding}};
            const f=setup({...config,record});
            await (await editor()).openDevice(f.root);
            f.locked();
            if(config.offline || 'viewer' in config)assert.deepEqual(f.requests,[]);
            else assert.deepEqual(f.requests,[['/api/v1/current_user','no-store','error']]);
        }
    }
});

test('resuming an interrupted sync loads the list module before it builds the upload',async()=>{
    const f=setup({});
    const codec=moduleURL(`
        let ready=false;
        export default async function init(){ready=true;}
        export const DeviceList=null,online_receipt=null;
        export const online_payload=()=>{if(!ready)throw Error('The module is not loaded');return '{}';};
    `);
    const api=await import(moduleURL(read('device').replace('./guest-list-store.mjs',store).replace('./device_lists.js',codec)));
    await api.openDevice(f.root);
    const retry=f.button('Resume sync');
    await retry.onclick({currentTarget:retry});
    assert.ok(f.requests.some(([url])=>url==='/api/v1/list/online'),'The saved revision must be sent');
});

test('no name, backup or redirect while checking or when an earlier check completes late',async()=>{
    const check=Promise.withResolvers();
    const f=setup({live:check.promise});
    const opening=(await editor()).openDevice(f.root);
    await flush();
    f.locked();
    f.live=other;
    window.dispatchEvent(new Event('focus'));
    await flush();
    check.resolve(owner);
    await opening;
    f.locked();
});

test('a failed live check hides the copy until the owner reconnects',async()=>{
    const f=setup();
    const fetchOwner=global.fetch;
    global.fetch=async()=>{throw Error('unavailable');};
    await (await editor()).openDevice(f.root);
    f.locked();
    global.fetch=fetchOwner;
    window.dispatchEvent(new Event('online'));
    await flush();
    assert.equal(f.root.querySelector('h1').textContent,pending.name);
    document.hidden=true;
    document.dispatchEvent(new Event('visibilitychange'));
    f.locked();
});

test('the verified owner can recover pending and legacy copies and reopen a synced list',async t=>{
    t.mock.method(global,'setTimeout',fn=>fn());
    for(const legacy of [false,true]){
        const record={...pending,online:{...pending.online,legacy,list_id:legacy?17:null}};
        const f=setup({record});
        await (await editor()).openDevice(f.root);
        assert.equal(f.root.querySelector('h1').textContent,pending.name);
        assert.equal(!!f.button('Resume sync'),!legacy);
        assert.equal(f.button('Full editor').href,path+'?full=1');
        await f.button('Back up local copy').onclick();
        assert.deepEqual(f.backups,[pending.name]);
    }
    const f=setup({record:{...pending,online:{owner,list_id:17,acknowledged:2}}});
    await (await editor()).openDevice(f.root);
    assert.deepEqual(f.redirects,['/list/17']);
});

test('a stale continuation rechecks the account before backup or sync and removes private controls',async()=>{
    for(const action of ['Back up local copy','Resume sync']){
        const f=setup();
        await (await editor()).openDevice(f.root);
        f.live=other;
        const button=f.button(action);
        await button.onclick({currentTarget:button});
        f.locked();
        assert.deepEqual(f.requests,Array(2).fill(['/api/v1/current_user','no-store','error']));
    }
});

test('late translations update a missing device list and its existing recovery link without reopening storage',async t=>{
    const f=setup();
    const lookup=t.mock.fn(()=>undefined);
    f.records={find:lookup};
    document.documentElement={dataset:{locale:'ja'}};
    document.createTextNode=text=>element('#text',text);
    const old=global.__ultrosI18n;
    t.after(()=>{global.__ultrosI18n=old;});
    const response=Promise.withResolvers();
    t.mock.method(global,'fetch',()=>response.promise);
    const i18n=await import('../ultros/static/workspace-i18n.js?missing-list');
    const loading=i18n.loadStrings();
    await (await editor()).openDevice(f.root,href=>href+'?lang=ja');
    const message=f.root.querySelector('[role=status]');
    const text=()=>message.children.map(child=>child.textContent??child).join('');
    const link=message.children.at(-1);
    assert.equal(text(),'This device list no longer exists. Lists');
    const ja=require('../ultros-frontend/ultros-i18n/locales/ja.json');
    response.resolve(Response.json({device_missing:ja.device_runtime_missing,lists:ja.lists}));
    await loading;
    assert.equal(text(),ja.device_runtime_missing+' '+ja.lists);
    assert.equal(message.children.at(-1),link);
    assert.equal(link.href,'/list?lang=ja');
    assert.equal(lookup.mock.callCount(),1);
    assert.equal(fetch.mock.callCount(),1);
});

test('device recovery keeps the explicit locale on both editors and the sign-in return',async()=>{
    const localized=href=>href+(href.includes('?')?'&':'?')+'lang=ja';
    const api=await editor();
    const pendingList=setup();
    await api.openDevice(pendingList.root,localized);
    assert.equal(pendingList.button('Full editor').href,path+'?full=1&lang=ja');
    const synced=setup({record:{...pending,online:{owner,list_id:17,acknowledged:2}}});
    await api.openDevice(synced.root,localized);
    assert.deepEqual(synced.redirects,['/list/17?lang=ja']);
    const loggedOut=setup({viewer:''});
    await api.openDevice(loggedOut.root,localized);
    const login=new URL(loggedOut.button('Sign in').href,'https://ultros.invalid');
    assert.equal(login.searchParams.get('next'),path+'?lang=ja');
});

test('directory keeps independent records visible and verifies the current account before showing a pending sync',async()=>{
    const check=Promise.withResolvers();
    const f=setup({live:check.promise});
    f.records.push({...pending,name:'Other player',online:{...pending.online,owner:other}},
        {...pending,name:'Already synced',online:{owner,acknowledged:2,list_id:37}});
    const names=()=>f.devices.children.map(n=>n.textContent);
    await (await directory()).enableLists(f.helpers);
    await flush();
    assert.deepEqual(names(),[local.name]);
    check.resolve(owner);
    await flush();
    assert.deepEqual(names(),[local.name,pending.name+' · Finish sync']);
    assert.equal(f.devices.children[1].href,path);
    f.live=other;
    window.dispatchEvent(new Event('focus'));
    await flush();
    assert.deepEqual(names(),[local.name]);
    location.pathname='/list';
    await (await editor()).openDevice(f.root);
    assert.deepEqual(f.root.querySelector('ul').children.map(li=>li.children[0].textContent),[local.name]);
});

test('a signed-out directory drops a list connected by another tab without changing its revision',async()=>{
    const f=setup({viewer:''});
    await (await directory()).enableLists(f.helpers);
    await flush();
    assert.deepEqual(f.devices.children.map(n=>n.textContent),[local.name]);
    f.records[0]={...local,online:pending.online};
    window.dispatchEvent(new Event('focus'));
    await flush();
    assert.equal(f.devices.children.some(n=>n.href),false);
    assert.deepEqual(f.requests,[]);
});

test('device trips send every pending row to one worker or offer Classic before launching it',async t=>{
    setup();
    const workers=[];
    const previous=Object.getOwnPropertyDescriptor(global,'Worker');
    t.after(()=>{if(previous)Object.defineProperty(global,'Worker',previous);else delete global.Worker;});
    global.Worker=class {
        constructor(){workers.push(this);}
        postMessage(data){
            this.request=structuredClone(data);
            if(fixture.holdWorker)return;
            this.onmessage({data:{quote:{plans:[],units:1}}});
        }
        terminate(){this.terminated=true;}
    };
    const result=element('section');
    document.querySelector=s=>s==='#tc-device-results'?{content:{firstElementChild:{cloneNode:()=>result}}}:null;
    const room=element('section'),options=element('form');
    options.append(element('h2'),element('select'),element('.tc-trip-stops'),element('button[type=button]'),element('button[type=submit]'));
    fixture.options=options;
    const runtime=moduleURL('export const instantiate=()=>fixture.options, send=(el,key,value)=>el[key]=value;');
    const trip=moduleURL('export const mountTrip=()=>({update(){}});');
    const {deviceTrips,solve,cards}=await import(moduleURL(read('device-trip')
        .replace("'./workspace-trip.js'+revision","'"+trip+"'")
        .replace("'./workspace-runtime.js'+revision","'"+runtime+"'")));
    assert.equal(typeof cards,'function');
    const items=Array.from({length:1026},(_,id)=>({id:id+1,item_id:id+1,quantity:2,acquired:id%2,hq:null}));
    // An order on each side of the old cutoff can share a physical stack.
    Object.assign(items[256],{item_id:items[0].item_id,hq:true});
    items.splice(1,0,{id:2000,item_id:2000,quantity:2,acquired:2,hq:false});
    const trips=await deviceTrips({room,el:element,geography:[],state:()=>({items}),
        scope:{value:'{}',selectedOptions:[{dataset:{name:'Aether'}}]}});
    await trips.compare();
    const results=room.children[1];
    assert.match(options.message,/1,024 distinct items/);
    assert.equal(results.children[0].href,path+'?full=1&buy=true');
    assert.equal(workers.length,0);
    // 1,025 pending rows still fit in eight requests for 1,024 unique items.
    for(const count of [1025,513,512,257,256]){
        for(const row of items)if(row.id>count)row.acquired=row.quantity;
        trips.update();
        const before=workers.length;
        await trips.compare();
        assert.equal(workers.length,before+1);
        const worker=workers.at(-1);
        assert.equal(worker.terminated,true);
        assert.equal(worker.request.market,'Aether');
        assert.equal(worker.request.input.items.length,count);
        assert.deepEqual(worker.request.input.items,items.filter(r=>r.acquired<r.quantity));
        assert.equal(results.children[0],result);
    }
    for(const row of items)row.acquired=row.quantity;
    trips.update();
    await trips.compare();
    assert.equal(workers.length,5);
    assert.deepEqual(results.children,[]);
    assert.match(options.message,/Nothing left/);

    // Account overflow and locked reviews also call the exported solver.
    fixture.holdWorker=true;
    const controller=new AbortController();
    const pendingQuote=solve(workers[0].request,controller.signal);
    assert.equal(workers.length,6);
    controller.abort();
    await assert.rejects(pendingQuote,/interrupted/);
    assert.equal(workers.at(-1).terminated,true);
    await assert.rejects(solve(workers[0].request,controller.signal),{name:'AbortError'});
    assert.equal(workers.length,6);
});

async function tripWorker(t){
    const saved={document:global.document,self:global.self,fetch:global.fetch};
    t.after(()=>Object.assign(global,saved));
    const solves=[],messages=[];
    global.document=undefined;
    global.self={location:{origin:'https://market.invalid'},postMessage:msg=>messages.push(msg),solves};
    const wasm=moduleURL(`
        export default async function init(){}
        export function compare_trips(input){self.solves.push(JSON.parse(input));return '{"plans":[]}';}
    `);
    const source=read('device-trip').replace('import(source.href)',"import('"+wasm+"')");
    await import(moduleURL(source)+'#'+encodeURIComponent(t.name));
    const orders=n=>Array.from({length:n},(_,id)=>({id,item_id:id+1,quantity:2,acquired:1,hq:null}));
    const input={items:orders(513),excluded:[4],skipped:['9007199254740993']};
    const data={bundle:'https://market.invalid/device/device_trips.js',market:'Aether',input};
    return {solves,messages,orders,data};
}

test('the trip worker batches only public IDs and solves once with the complete market',async t=>{
    const {solves,messages,orders,data}=await tripWorker(t);
    const {input}=data,{items}=input,requests=[];
    items.push({...items[0],id:513,hq:true});
    const listings=Array.from({length:50001},(_,i)=>[String(i+1),1,Math.floor(i/100)+1,10,1,false]);
    global.fetch=async(url,init)=>{
        const body=JSON.parse(init.body);
        requests.push([url,body]);
        const ids=new Set(body.ids);
        return {ok:true,status:200,json:async()=>listings.filter(row=>ids.has(row[2]))};
    };
    await self.onmessage({data});
    assert.deepEqual(requests,[0,128,256,384,512].map(i=>['/market-beta/device-stacks',
        {market:'Aether',ids:items.slice(i,Math.min(513,i+128)).map(r=>r.item_id)}]));
    assert.deepEqual(solves,[{...input,listings}]);
    assert.deepEqual(messages,[{quote:{plans:[]}}]);

    await self.onmessage({data:{...data,input:{...input,items:orders(1025)}}});
    assert.equal(requests.length,5);
    assert.equal(solves.length,1);
    assert.deepEqual(messages.at(-1),{error:true});

    // A later batch can push the raw transfer over budget. Never submit the
    // earlier batches alone, even if they contain a price for every order.
    let batches=0;
    global.fetch=async(url,init)=>{
        const {ids}=JSON.parse(init.body);
        const rows=Array(++batches===1?50000:25001).fill(['1',1,ids[0],10,1,false]);
        return {ok:true,status:200,json:async()=>rows};
    };
    await self.onmessage({data});
    assert.equal(batches,2);
    assert.equal(solves.length,1);
    assert.deepEqual(messages.slice(1),[{error:true},{error:true}]);

    // A 413 may be retried with smaller lookups, never with separate solves.
    const attempts=[],split=[listings[0],listings[100]];
    global.fetch=async(url,init)=>{
        const {ids}=JSON.parse(init.body);
        attempts.push(ids);
        if(ids.length>1)return {ok:false,status:413};
        return {ok:true,status:200,json:async()=>[split[ids[0]-1]]};
    };
    await self.onmessage({data:{...data,input:{...input,items:orders(2)}}});
    assert.deepEqual(attempts,[[1,2],[1],[2]]);
    assert.equal(solves.length,2);
    assert.deepEqual(solves[1].listings,split);
    attempts.length=0;
    await self.onmessage({data:{...data,input:{...input,items:orders(1024)}}});
    assert.equal(attempts.length,1,'no spare requests for a split');
    assert.deepEqual(messages.at(-1),{error:true});
    assert.equal(solves.length,2);
});

test('dense public books still reach one global solve across the 512-item boundary',async t=>{
    const {solves,messages,orders,data}=await tripWorker(t);
    // At 880 IDs a half-size retry would leave 816 IDs for six lookups.
    // Only a retry covering at least 112 IDs can finish in eight requests.
    for(const count of [512,513,880]){
        const items=orders(count),listings=[];
        for(const {item_id} of items){
            const volume=count===880?(item_id<=128?391:1):(item_id<=64?820:1);
            for(let i=0;i<volume;i++){
                listings.push([String(listings.length+1),1+i%10,item_id,10,1,false]);
            }
        }
        let calls=0;
        global.fetch=async(url,init)=>{
            calls++;
            const ids=new Set(JSON.parse(init.body).ids);
            const rows=listings.filter(row=>ids.has(row[2]));
            return rows.length>50000?{ok:false,status:413}:{ok:true,status:200,json:async()=>rows};
        };
        const input={...data.input,items};
        await self.onmessage({data:{...data,input}});
        assert.ok(calls<=8);
        if(count===880)assert.equal(calls,8);
        assert.deepEqual(messages.pop(),{quote:{plans:[]}});
        assert.deepEqual(solves.splice(0),[{...input,listings}]);
    }
});

test('a partial, oversized or mismatched response cannot produce a trip',async t=>{
    const {solves,messages,orders,data}=await tripWorker(t);
    data.input.items=orders(1);
    const row=['1',1,1,10,1,false];
    for(const response of [
        {status:206},
        {headers:new Headers({'Content-Range':'bytes 0-1/4'})},
        {json:async()=>[['1',1,2,10,1,false]]},
        {json:async()=>Array(50001).fill(row)}
    ]){
        global.fetch=async()=>({ok:true,status:200,json:async()=>[row],...response});
        await self.onmessage({data});
        assert.deepEqual(messages.pop(),{error:true});
        assert.equal(solves.length,0);
    }
    // No supply is a valid complete response.
    global.fetch=async()=>({ok:true,status:200,json:async()=>[]});
    await self.onmessage({data});
    assert.deepEqual(solves,[{...data.input,listings:[]}]);
});

test('worker trip cards group identical stacks while preserving each receipt ID in order',async t=>{
    const previous=global.document;
    t.after(()=>{global.document=previous;});
    const result=element('section'),card=element('details'),stop=element('div'),body=element('tbody');
    result.querySelectorAll=()=>[{}, {}, {}, {}];
    card.append(element('[data-lock-trip]'));
    stop.append(element('h3'),element('strong'),element('table'),body);
    function row(){
        const tr=element('tr'),link=element('a');
        link.append(element('img'));
        tr.append(link);
        const cells=[{}, {}, {firstElementChild:{}}, {firstElementChild:{}}];
        tr.querySelectorAll=()=>cells;
        return tr;
    }
    const templates={
        '#tc-device-results':{firstElementChild:{cloneNode:()=>result}},
        '#tc-device-stop':{cloneNode:()=>stop},
        '#tc-device-stack':{firstElementChild:{cloneNode:row}}
    };
    global.document={querySelector:s=>({content:templates[s]})};
    const {cards}=await import(moduleURL(read('device-trip')));
    const stacks=[
        [1,'9007199254740992',10,3,false],[1,'9007199254740993',10,3,false],
        [1,'3',10,3,true],[1,'4',10,3,false],[1,'5',10,2,false],[1,'6',11,2,false],[2,'7',11,2,false]
    ];
    const quote={units:18,estimate:'184',plans:[{stops:[[1,stacks]],cost:'184',extra:0,short:[]}]};
    cards(quote,new Map([[1,{item_id:1}],[2,{item_id:2}]]),new Map([[1,'A']]),element,()=>'',{instantiate:()=>card});
    assert.deepEqual(body.children.map(tr=>tr.dataset.stacks),['9007199254740992,9007199254740993','3','4','5','6','7']);
    const [,count,,total]=body.children[0].querySelectorAll('td');
    assert.equal(count.textContent,'2 × 3');
    assert.equal(total.firstElementChild.textContent,'60');
    assert.equal(stop.querySelector('strong').textContent,'184');
});
