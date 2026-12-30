'use strict';
const {test}=require('node:test');
const assert=require('node:assert/strict');
const {readFileSync}=require('node:fs');

// Mount the offline view with its real click handlers and a controllable
// storage transaction. The editor bundle and recipe panel are built separately.
const source=readFileSync(require.resolve('../ultros/static/device-view.js'),'utf8')
    .replace("import {remember,savedNames} from './editor.js';","const savedNames=()=>new Map(),remember=()=>{};")
    .replace("import('./device-crafting.js')","({render(){}})");
const view=import('data:text/javascript;base64,'+Buffer.from(source).toString('base64'));

function element(tag){
    return {
        tag,children:[],dataset:{},value:'',classList:{toggle(){}},
        setAttribute(key,value){this[key]=value;},
        getAttribute(key){return this[key];},
        removeAttribute(key){delete this[key];},
        addEventListener(type,listener){this['on'+type]=listener;},
        append(...nodes){this.children.push(...nodes);},
        insertCell(){const cell=element('td');this.append(cell);return cell;},
        replaceChildren(...nodes){this.children=nodes;},
        findAll(match){
            return this.children.flatMap(child=>typeof child==='string'?[]:
                [ ...(match(child)?[child]:[]), ...child.findAll(match) ]);
        },
        querySelectorAll(selector){return this.findAll(n=>n.className===selector.slice(1));},
        querySelector(selector){return this.findAll(n=>n.tag===selector)[0];},
        closest(){},focus(){},scrollIntoView(){}
    };
}

async function editor({project=false,acquired=0,quantity=4,watch,refresh,market}={}){
    const {mount}=await view;
    global.document={...element(),activeElement:element(),createElement:element,createDocumentFragment:element};
    global.window=element();
    global.matchMedia=()=>({matches:false});
    const root=element(),nodes=new Map();
    root.hasAttribute=key=>!market && key==='data-offline-editor';
    const one=root.querySelector=selector=>{
        if(selector==='dialog[open]')return nodes.get('#dl-dialog')?.open?nodes.get('#dl-dialog'):null;
        if(!nodes.has(selector))nodes.set(selector,element());
        return nodes.get(selector);
    };
    one('#dl-tools').append(element('summary'));
    one('#dl-rename').elements={title:element()};
    one('#dl-sync').elements={market:element()};
    one('#dl-change').elements={quality:element()};
    if(market){
        root.dataset={home:market.home,zone:market.zone};
        const select=one('#dl-price select');
        select.options=[element('option')];
        select.add=option=>select.options.push(option);
        select.dispatchEvent=()=>{};
        Object.defineProperty(select,'selectedOptions',{get:()=>select.options.filter(o=>o.value===select.value)});
    }
    const table=one('#dl-table');
    table.tBodies=[element('tbody')];
    table.append(...table.tBodies);
    const row={id:20,item_id:5,list_id:0,hq:null,acquired,quantity,target_price:null};
    const state=items=>({items,project,manual:project?[]:items,targets:[],name:'Ore',canUndo:true});
    const writes=[],backups=[],retries=[];
    mount(root,{
        current:{...state([row]),scope:market?.scope},watch,refresh,
        change(change){
            const save=Promise.withResolvers();
            writes.push({change,...save});
            return save.promise;
        },
        retry(){
            const save=Promise.withResolvers();
            retries.push(save);
            return save.promise;
        },
        exportDraft(){backups.push('draft');}
    });
    const button=text=>table.findAll(n=>n.tag==='button' && n.textContent===text)[0];
    return {root,one,row,writes,backups,button,retries,state,
        commit(...items){writes.at(-1).resolve(state(items));}
    };
}

test('an unscoped device list follows the price zone without saving it or changing home',async t=>{
    const worlds=[{name:'Gilgamesh',id:63},{name:'Faerie',id:54}];
    const regions=[{name:'North-America',id:2,datacenters:[{name:'Aether',id:1,worlds}]}];
    const prior=global.Option,location=global.location;
    global.location=new URL('https://ultros.invalid/list/device/test');
    global.Option=class {constructor(label,value){this.value=value;this.dataset={};}};
    t.after(()=>{
        if(prior)global.Option=prior;else delete global.Option;
        if(location)global.location=location;else delete global.location;
    });
    const requests=t.mock.method(global,'fetch',async url=>({ok:true,json:async()=>url==='/api/v1/world_data'?{regions}:[]}));
    for(const scope of [null,{World:54}]){
        const {root,one,writes}=await editor({market:{zone:'Aether',home:'Gilgamesh',scope}});
        await new Promise(resolve=>setImmediate(resolve));
        assert.equal(one('#dl-price select').value,JSON.stringify(scope??{Datacenter:1}));
        one('#dl-price').onsubmit({preventDefault(){}});
        const [path,init]=requests.mock.calls.at(-1).arguments;
        assert.equal(path,'/market-beta/device-items');
        assert.equal(JSON.parse(init.body).market,scope?'Faerie':'Aether');
        await new Promise(resolve=>setImmediate(resolve));
        assert.equal(root.dataset.home,'Gilgamesh');
        assert.deepEqual(writes,[]);
    }
});

test('rapid increments wait for the previous revision and use its latest row',async()=>{
    const {root,one,row,writes,button,commit}=await editor();
    const plus=button('+');
    const first=plus.onclick(),second=plus.onclick();
    assert.deepEqual(writes.map(w=>w.change),[{action:'progress',rows:[[row.id,1]]}]);
    assert.equal(button('Edit').disabled,true);
    assert.equal(one('#dl-progress').textContent,'0 / 4');
    const latest={...row,acquired:1,target_price:70};
    commit(latest);
    await first;
    assert.deepEqual(writes[1].change,{action:'progress',rows:[[latest.id,2]]});
    assert.equal(root['aria-busy'],'true');
    assert.match(one('#dl-feedback').textContent,/Saving/);
    assert.equal(one('#dl-undo').disabled,true);
    commit({...latest,acquired:writes[1].change.rows[0][1]});
    await second;
    assert.equal(one('#dl-progress').textContent,'2 / 4');
    assert.equal(root['aria-busy'],undefined);
    assert.equal(button('Edit').disabled,false);
    assert.equal(one('#dl-undo').disabled,false);
});

test('project clicks respect current limits and never recreate removed materials',async()=>{
    const {row,writes,button,commit}=await editor({project:true,quantity:2});
    const plus=button('+');
    const first=plus.onclick(),second=plus.onclick(),extra=plus.onclick();
    assert.deepEqual(writes[0].change,{action:'progress',rows:[[row.id,1]]});
    commit({...row,acquired:1});
    await first;
    assert.deepEqual(writes[1].change,{action:'progress',rows:[[row.id,2]]});
    commit({...row,acquired:2});
    await Promise.all([second,extra]);
    assert.equal(writes.length,2);
    const minus=button('−');
    const remove=minus.onclick(),stale=minus.onclick();
    assert.deepEqual(writes[2].change,{action:'progress',rows:[[row.id,1]]});
    commit();
    await Promise.all([remove,stale]);
    assert.equal(writes.length,3);
});

test('finish, reset and relative edits keep their click order across saves',async()=>{
    const {one,row,writes,button,commit}=await editor({acquired:1});
    const first=button('+').onclick(),finish=button('Finish').onclick();
    const reset=one('#dl-reset').onclick(),minus=button('−').onclick();
    commit({...row,acquired:2});
    await first;
    assert.deepEqual(writes[1].change,{action:'acquired',ids:[row.id],acquired:true});
    commit({...row,acquired:4});
    await finish;
    assert.deepEqual(writes[2].change,{action:'reset'});
    commit({...row,acquired:0});
    await Promise.all([reset,minus]);
    assert.equal(writes.length,3,'the final decrement cannot go below zero');
});

test('finish visible keeps the clicked selection but uses the latest project quantities',async()=>{
    const {one,row,writes,button,commit}=await editor({project:true});
    const first=button('+').onclick(),finish=one('#dl-done').onclick();
    one('#dl-filter').value='6';
    one('#dl-filter').oninput();
    const latest={...row,acquired:1,quantity:7},added={...row,id:24,item_id:6};
    commit(latest,added);
    await first;
    assert.deepEqual(writes[1].change,{action:'progress',rows:[[row.id,7]]});
    commit({...latest,acquired:7},added);
    await finish;
});

test('a passive refresh waits for open forms and destructive confirmations to close',async()=>{
    for(const selector of ['#dl-dialog','#dl-connect','#dl-trash']){
        let notify,done;
        const {one,row,state,writes}=await editor({
            watch(callback){notify=callback;return ()=>{done=callback();};},
            refresh:async()=>state([{...row,acquired:2}])
        });
        const form=one(selector);
        form.open=true;
        await notify();
        assert.equal(one('#dl-progress').textContent,'0 / 4');
        form.open=false;
        if(selector==='#dl-dialog')form.onclose();
        else form.ontoggle();
        await done;
        assert.equal(one('#dl-progress').textContent,'2 / 4');
        assert.deepEqual(writes,[]);
    }
});

test('retry saves the draft once before continuing queued clicks against the merged row',async()=>{
    const {one,row,writes,button,retries,state,commit}=await editor();
    const plus=button('+');
    const first=plus.onclick(),second=plus.onclick();
    writes[0].reject({code:'quota',retryable:true});
    await first;
    const retry=one('#dl-status').findAll(n=>n['aria-label']==='Retry saving this edit')[0];
    retry.onclick();
    retry.onclick();
    assert.equal(retries.length,1);
    assert.equal(writes.length,1);
    const merged={...row,acquired:2,target_price:100};
    retries[0].resolve(state([merged]));
    await new Promise(resolve=>setImmediate(resolve));
    assert.equal(writes.length,2);
    assert.deepEqual(writes[1].change,{action:'progress',rows:[[merged.id,3]]});
    commit({...merged,acquired:writes[1].change.rows[0][1]});
    await second;
    assert.equal(one('#dl-working').inert,false);
    assert.equal(one('#dl-progress').textContent,'3 / 4');
});

for(const [code,message] of [['conflict',/Another tab/],['quota',/previous copy/]]){
    test(code+' stops queued edits and preserves the failed draft for backup',async()=>{
        const {root,one,row,writes,backups,button,commit}=await editor();
        const plus=button('+');
        const first=plus.onclick(),second=plus.onclick(),finish=button('Finish').onclick();
        if(code==='quota'){
            commit({...row,acquired:1});
            await first;
        }
        writes.at(-1).reject({code});
        await Promise.all([first,second,finish]);
        await plus.onclick();
        assert.equal(writes.length,code==='quota'?2:1);
        assert.equal(root['aria-busy'],undefined);
        assert.equal(one('#dl-working').inert,true);
        assert.equal(one('#dl-feedback').textContent,'');
        const status=one('#dl-status');
        assert.match(status.children[0],message);
        status.querySelector('button').onclick();
        assert.deepEqual(backups,['draft']);
    });
}
