'use strict';
const {test}=require('node:test');
const assert=require('node:assert/strict');
const {readFileSync}=require('node:fs');
const {setImmediate}=require('node:timers/promises');
const read=name=>readFileSync(require.resolve('../ultros/static/workspace-'+name+'.js'),'utf8');
const load=js=>import('data:text/javascript;base64,'+Buffer.from(js).toString('base64'));

// Exercise the account adapter without a DOM or real prices. The shared
// lock/receipt controller and worker transport have their own tests.
const adapter=load("const location={origin:'https://market.invalid'};"+read('account-trip')
    .replace("await import('./workspace-device-trip.js'+revision)",'helpers.worker'));
const api=load('const addEventListener=()=>{};'+read('trip')
    .replace("await import('./workspace-account-trip.js'+helpers.revision)",'helpers.adapter')
    .replace('const session=mountTrip(helpers,options);','const session={options,update(){}};'));

async function fixture(count=513){
    const requests=[],reviews=[],purchases=[],checks=[];
    const room=new EventTarget(),lifetime=new AbortController();
    const rows=Array.from({length:count},(_,i)=>[i+1,i+1,null,3,2]);
    rows.push([9001,1,true,2,0],[9002,2,false,2,2]);
    const metadata={
        names:Object.fromEntries(rows.map(([,item])=>[item,'Item '+item])),
        worlds:{5:'Cactuar'},centers:{4:2,5:2,6:3},home:4,limit:'dc'
    };
    const marker={
        dataset:{tripWorker:JSON.stringify(metadata)},matches:()=>true,
        replaceWith(next){room.result=next;}
    };
    const stamp={version:'v1',editable:'true'};
    const nodes={
        '#tc-list-room':room,'#tc-list-watch':{dataset:stamp},
        '#tc-trip-data':{dataset:{market:'Aether',name:'Private project',project:'true',rows:JSON.stringify(rows)}},
        '#tc-shopping':{dataset:{list:'77',trip:'&travel=dc'}},
        '.tc-tools':{dataset:{viewer:'123',device:'/pkg/version/device/editor.js'}},
        '#tc-device-results':{},'[data-trip-worker]':marker,span:{textContent:'Classic'}
    };
    room.contains=node=>nodes['[data-trip-worker]']===node;
    const worker={
        async solve(data,signal){
            requests.push({data,signal});
            return {units:count+2,plans:[{stops:[[5,[]]]}]};
        },
        cards(quote,orders,worlds,el,nameOf){
            return {quote,world:worlds.get(5),name:nameOf(orders.get(count)),orders};
        }
    };
    const runtime={
        async snapshot(panel,url,raw){
            if(panel==='tc-list-update'){
                checks.push([url,JSON.parse(raw)]);
                return {dataset:{snapshot:'ready'},hasChildNodes:()=>false};
            }
            reviews.push([panel,url,JSON.parse(raw)]);
            return {dataset:{snapshot:'ready'},firstElementChild:marker};
        }
    };
    const helpers={one:s=>nodes[s],all:()=>[],worker,runtime,signal:lifetime.signal,adapter:await adapter};
    const queued={watchTrip(){},purchase(...args){purchases.push(args);}};
    const {options}=(await api).enableTrips(helpers,'123','77',queued);
    const review=skip=>options.quote(skip,'v1',lifetime.signal,{travel:'dc'});
    return {options,room,stamp,worker,nodes,reviews,checks,purchases,requests,marker,runtime,review,lifetime};
}

test('oversized account orders use one complete worker quote and keep guarded account purchases',async()=>{
    const f=await fixture();
    f.options.header(false);
    f.options.header(false); // unchanged subscription acknowledgement
    await setImmediate();
    assert.equal(f.requests.length,1);
    assert.deepEqual(f.checks,[['/list/77?mode=routes&travel=dc',{viewer:'123',counts:true,version:'v1'}]]);
    const {bundle,market,input}=f.requests[0].data;
    assert.equal(bundle,'https://market.invalid/pkg/version/device/device_trips.js');
    assert.equal(market,'Aether');
    assert.equal(input.items.length,514);
    assert.equal(input.items[512].item_id,513);
    assert.equal(input.items.at(-1).hq,true);
    assert.equal(input.items.at(-1).id,9001);
    assert.equal(input.items.at(-1).list_id,0);
    assert.deepEqual(input.skipped,[]);
    assert.deepEqual(input.excluded,[4,6]);
    assert.equal(input.home,4);
    assert.equal(input.centers[4],2);
    assert.equal(f.room.result.name,'Item 513');
    assert.equal(f.room.result.world,'Cactuar');
    f.options.purchase(f.room.result.orders.get(513),3,true,f.lifetime.signal);
    assert.deepEqual(f.purchases,[[{id:513,list_id:77,item_id:513,hq:null,quantity:3,acquired:3},2,true,f.lifetime.signal]]);
});

test('reference overflow reviews verify access first and retain distinct 64-bit receipt IDs',async()=>{
    const f=await fixture(1);
    const skip=['9007199254740992','9007199254740993'];
    assert.equal((await f.review(skip)).world,'Cactuar');
    assert.deepEqual(f.reviews,[['tc-reprice','/list/77?mode=routes&travel=dc',
        {viewer:'123',version:'v1',skip,proposed:{travel:'dc'}}]]);
    assert.deepEqual(f.requests[0].data.input.skipped,skip);
    assert.deepEqual(f.checks,[['/list/77?mode=routes&travel=dc',{viewer:'123',counts:true,version:'v1'}]]);
    f.runtime.snapshot=async()=>({dataset:{snapshot:'changed'}});
    assert.equal(await f.review(skip),null);
    let revoked=false;
    f.room.addEventListener('ultros:trip-revoked',()=>{revoked=true;});
    f.runtime.snapshot=async()=>null;
    await f.review(skip);
    assert.ok(revoked);
    assert.equal(f.requests.length,1);
});

test('sign-out while the public worker runs clears the account view, even without live updates',async()=>{
    for(const initial of [true,false]){
        const f=await fixture(1);
        let revoked=false;
        f.room.addEventListener('ultros:trip-revoked',()=>{revoked=true;});
        const solve=f.worker.solve;
        f.worker.solve=async(...args)=>{
            const result=await solve(...args);
            f.runtime.snapshot=async()=>null;
            return result;
        };
        if(initial){
            f.options.header(false);
            await setImmediate();
            assert.equal(f.room.result,undefined);
        }else{
            assert.equal(await f.review([]),null);
        }
        assert.equal(revoked,true);
    }
});

test('a different authorized count snapshot blocks a replacement without discarding the locked trip',async()=>{
    const f=await fixture(1);
    let revoked=false;
    f.room.addEventListener('ultros:trip-revoked',()=>{revoked=true;});
    const snapshot=f.runtime.snapshot;
    f.runtime.snapshot=async(panel,...args)=>panel==='tc-list-update'
        ?{dataset:{snapshot:'ready'},hasChildNodes:()=>true}
        :snapshot(panel,...args);
    assert.equal(await f.review(['9007199254740993']),null);
    assert.equal(revoked,false);
    assert.equal(f.purchases.length,0);
});

test('a late verification cannot approve a different list version or an abandoned page',async()=>{
    for(const change of [f=>{f.stamp.version='v2';},f=>f.lifetime.abort()]){
        const f=await fixture(1);
        const snapshot=f.runtime.snapshot;
        f.runtime.snapshot=async(panel,...args)=>{
            const result=await snapshot(panel,...args);
            if(panel==='tc-list-update')change(f);
            return result;
        };
        assert.equal(await f.review([]),null);
        assert.equal(f.checks.length,1);
    }
});

test('an inconclusive access check keeps the Classic link without revoking access',async()=>{
    const f=await fixture(1);
    let revoked=false;
    f.room.addEventListener('ultros:trip-revoked',()=>{revoked=true;});
    const snapshot=f.runtime.snapshot;
    f.runtime.snapshot=async(panel,...args)=>{
        if(panel==='tc-list-update')throw Error('offline');
        return snapshot(panel,...args);
    };
    assert.equal(await f.review([]),f.marker);
    assert.equal(revoked,false);
});

test('late worker output cannot overwrite newer counts or a revoked room',async()=>{
    const f=await fixture(1);
    const solve=f.worker.solve;
    f.worker.solve=async(...args)=>{
        const result=await solve(...args);
        f.stamp.version='v2';
        return result;
    };
    assert.equal(await f.review([]),null);
    assert.equal(await f.review([]),null);
    assert.equal(f.requests.length,1);
    f.worker.solve=async(...args)=>{
        const result=await solve(...args);
        f.options.close();
        return result;
    };
    f.options.header(false);
    await setImmediate();
    assert.ok(f.requests.at(-1).signal.aborted);
    assert.equal(f.room.result,undefined);
});

test('unavailable, incomplete and out-of-scope worker quotes leave the Classic link intact',async()=>{
    const f=await fixture(1);
    const tools=f.nodes['.tc-tools'].dataset;
    const editor=tools.device;
    delete tools.device;
    assert.equal(await f.review([]),f.marker);
    assert.equal(f.requests.length,0);
    tools.device=editor;
    for(const solve of [
        async()=>{throw Error('no worker');},
        async()=>({units:1,plans:[]}),
        async()=>({units:3,plans:[{stops:[[4,[]]]}]})
    ]){
        f.worker.solve=solve;
        assert.equal(await f.review([]),f.marker);
    }
    delete f.nodes['#tc-device-results'];
    assert.equal(await f.review([]),f.marker);
    assert.equal(f.checks.length,0);
    const serverCard={dataset:{},matches:()=>true};
    f.runtime.snapshot=async()=>({dataset:{snapshot:'ready'},firstElementChild:serverCard});
    assert.equal(await f.review([]),serverCard);
});
