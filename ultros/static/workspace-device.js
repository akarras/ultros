// This module is published inside /pkg/<revision>/device/. Only an explicit
// device operation loads the local document codec. Sync requires explicit consent.
import init, {DeviceList,online_payload,online_receipt} from './device_lists.js';
import {
    guestCreate, guestLoad, guestSave, guestRemove, guestListRecords, guestConnect, guestAcknowledge,
    encodeGuestListBackup, decodeGuestListBackup, guestWatch
} from './guest-list-store.mjs';

const i18n = () => globalThis.__ultrosI18n;
const loc = () => i18n()?.locale?.() || (typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en';
const t = (key, fallback, vars) => i18n()?.t ? i18n().t(key, vars, fallback) : fallback;

let ready;
const start = () => ready ||= init().catch(error=>{ready=null;throw error;});
const read = doc=>JSON.parse(doc.read());
const path = id=>'/list/device/'+encodeURIComponent(id);
const catalogKey = () => loc() === 'en' ? 'ultros.device.item-names.v1' : 'ultros.device.item-names.v1.' + loc();

export function savedNames() {
    try {
        const stored=JSON.parse(localStorage.getItem(catalogKey()));
        if (Array.isArray(stored)) return new Map(stored);
    } catch { /* Item IDs and the original documents remain available. */ }
    return new Map();
}

// Public item labels only. Never store prices as if they were current.
export function remember(rows) {
    try {
        const names=savedNames();
        for(const {id,name,canHq} of rows){
            if(!Number.isSafeInteger(id) || !name) continue;
            const previous=names.get(id);
            names.delete(id);
            names.set(id,{name,canHq:canHq ?? previous?.canHq});
        }
        localStorage.setItem(catalogKey(),JSON.stringify([...names].slice(-2000)));
    } catch { /* Storage is optional for the display cache. */ }
}

export async function createDevice(name,file) {
    await start();
    let doc;
    try {
        if (file) {
            const backup=decodeGuestListBackup(await file.text());
            doc=DeviceList.open(backup.snapshot);
            if (read(doc).name!==backup.name) {
                doc.change(JSON.stringify({action:'rename',name:backup.name}));
            }
        } else {
            if(!name) throw new Error('Missing name');
            doc=DeviceList.create(name);
        }
        const record=await guestCreate(read(doc).name,doc.snapshot());
        return record.id;
    } finally {doc?.free();}
}

// Rebuild only the confirmed shopping rows, across all pages. No account
// identities, ACLs, document history, sharing links or alert rules are copied.
export async function copyShopping(viewer,listId,count,signal,beforeSave) {
    await start();
    const response=await fetch('/api/v1/list/'+encodeURIComponent(listId)+'?viewer='+encodeURIComponent(viewer),
        {cache:'no-store',redirect:'error',signal});
    if(!response.ok)throw Error('Access changed');
    const [entry,rows]=await response.json();
    if(entry?.permission!=='Owner' || String(entry.list?.id)!==listId ||
        !Array.isArray(rows) || !rows.length || rows.length!==count)throw Error('List changed');
    const items=rows.map(row=>{
        if(String(row.list_id)!==listId || (row.target_price!=null && !Number.isSafeInteger(row.target_price))){
            throw Error('Invalid shopping row');
        }
        return {id:0,list_id:0,item_id:row.item_id,hq:row.hq,quantity:row.quantity??1,
            acquired:row.acquired??0,target_price:row.target_price??null};
    });
    const doc=DeviceList.create('Copy of '+entry.list.name);
    try{
        doc.change(JSON.stringify({action:'scope',scope:entry.list.wdr_filter}));
        doc.change(JSON.stringify({action:'add',items}));
        const copy=read(doc);
        // A merge would lose a separate count or price target.
        if(copy.items.length!==items.length)throw Error('Duplicate shopping row');
        const snapshot=doc.snapshot();
        beforeSave();
        return (await guestCreate(copy.name,snapshot)).id;
    }finally{doc.free();}
}

function editable(record) {
    if(!record) throw new Error('List no longer exists');
    if(record.online) throw Object.assign(new Error('Use the full editor'),{code:'project'});
    return DeviceList.open(record.snapshot);
}

// Only independent lists can advance the base revision. A binding can appear
// without a revision bump. Never import its bytes, even for a draft backup.
function mergeRevision(doc,base,latest) {
    if(!latest || latest.id!==base.id || latest.online || latest.revision<=base.revision){
        throw Object.assign(Error('This list is no longer editable here.'),{code:'conflict'});
    }
    doc.merge(base.snapshot,latest.snapshot);
}

// The edit is already in the live peer. Retry only the revision-checked write,
// preserving the local undo stack and the exact operations across every race.
async function saveDocument(doc,base,onMerge) {
    for(let attempt=1;;attempt++){
        const next=read(doc),snapshot=doc.snapshot();
        try{
            const record=await guestSave(base.id,base.revision,next.name,snapshot,true);
            return {record,next};
        }catch(error){
            if(error?.code==='conflict'){
                const latest=await guestLoad(base.id);
                mergeRevision(doc,base,latest);
                base=latest;
                onMerge?.(base);
                if(attempt<16)continue;
            }else if(['missing','invalid','corrupt','account'].includes(error?.code))throw error;
            throw Object.assign(Error('Unable to save this revision.',{cause:error}),{
                code:error?.code,retryable:true
            });
        }
    }
}

export async function addProject(id,name,request) {
    return addToDevice(id,name,[],[],request);
}

export async function addToDevice(id,name,items,labels,request) {
    const creating=id==='new-device';
    if(creating && !name) throw new Error('Missing name');
    await Promise.all([start(),request && import('./device-crafting.js').then(m=>m.prepare(request))]);
    const record=creating ? null : await guestLoad(id);
    const doc=creating ? DeviceList.create(name) : editable(record);
    try{
        doc.change(JSON.stringify(request?{action:'add_targets',request}:{action:'add',items}));
        const result=creating ? await guestCreate(read(doc).name,doc.snapshot()) :
            (await saveDocument(doc,record)).record;
        remember(labels.map(item=>({
            id:item.id,name:item.name,canHq:!['plain','nq-only'].includes(item.quality)
        })));
        return result.id;
    }finally{doc.free();}
}

function backup(document) {
    const file=new Blob([encodeGuestListBackup(document)],{type:'application/json'});
    const link=documentLink(URL.createObjectURL(file),'Download');
    link.download='ultros-device-list.json';
    link.click();
    setTimeout(()=>URL.revokeObjectURL(link.href),30000);
}

function documentLink(url,text) {
    const a=document.createElement('a');
    a.href=url;
    a.textContent=text;
    return a;
}

async function directory(root) {
    const list=document.createElement('ul');
    list.className='tc-char-list';
    for(const record of JSON.parse(await guestListRecords())){
        if(record.online || record.error) continue;
        const item=document.createElement('li');
        item.append(documentLink(path(record.id),record.name));
        list.append(item);
    }
    root.querySelector('h1').textContent=loc()==='en'?'Device lists':t('lists','Lists');
    root.querySelector('[role=status]').textContent=list.children.length ?
        'Saved on this device. Reconnect for shared lists and prices.' : 'No device lists available offline.';
    root.append(list);
}

// Use the same private, idempotent document endpoint as the full editor.
// Device operations above never upload a snapshot. This is reached only
// through a separate action that names the destination account.
const account=()=>document.querySelector('.tc-tools')?.dataset.viewer;
const signIn=next=>'/login?next='+encodeURIComponent(next);

async function destination(viewer){
    if(!viewer || account()!==viewer || navigator.onLine===false)throw Error('Sign in again');
    const response=await fetch('/api/v1/current_user',{cache:'no-store',redirect:'error'});
    if(!response.ok || response.redirected)throw Error('Sign in again');
    // The current-user endpoint already encodes its ID as a string.
    const {id,username}=await response.json();
    if(id!==viewer || account()!==viewer || navigator.onLine===false)throw Error('Account changed');
    return username;
}

async function upload(document,viewer,payload){
    const result=await fetch('/api/v1/list/online',{method:'POST',cache:'no-store',redirect:'error',
        headers:{'Content-Type':'application/json'},body:payload});
    if(!result.ok)throw Error('Could not upload');
    const {revision,id}=document;
    const list=online_receipt(await result.text(),viewer,id,String(revision));
    const saved=await guestAcknowledge(id,viewer,list,revision);
    // If the full editor made a newer device edit during the upload,
    // let it reconcile that edit before opening the online workspace.
    return saved.revision===revision?'/list/'+list:path(id)+'?full=1';
}

function payload(record,viewer,scope){
    return online_payload(viewer,record.id,String(record.revision),scope,record.snapshot);
}

function continuation(root,record,full,offline,navHref){
    const {online,id}=record;
    const viewer=account();
    const heading=document.createElement('h1');
    const message=document.createElement('p');
    message.setAttribute('role','status');
    const actions=document.createElement('div');
    actions.className='tc-controls';
    root.replaceChildren(heading,message,actions);
    const action=(text,run)=>{
        const button=document.createElement('button');
        button.type='button';
        button.textContent=text;
        button.onclick=run;
        actions.append(button);
        return button;
    };
    const back=documentLink(navHref('/list'),loc()==='en'?'All lists':t('lists','Lists'));
    const lifetime=new AbortController();
    let generation=0;
    let syncing=false;
    function lock(){
        generation++;
        heading.textContent=loc()==='en'?'Device list':t('lists','Lists');
        actions.replaceChildren(back);
        if(offline || navigator.onLine===false){
            message.textContent='Reconnect and reload to verify the account connected to this list.';
        }else{
            message.textContent=t('online_account_required','Sign in with the account that connected this list.');
            actions.prepend(documentLink(signIn(navHref(path(id))),t('lists_device_sign_in','Sign in')));
        }
    }
    // The page's viewer may be stale after a login in another tab. Check the
    // live session before exposing even the name, and again on every export.
    async function verified(){
        const request=generation;
        try{
            await destination(viewer);
            return request===generation && heading.isConnected;
        }catch{
            if(request===generation)lock();
            return false;
        }
    }
    async function resume(event){
        if(syncing)return;
        syncing=true;
        const retry=event.currentTarget;
        retry.disabled=true;
        message.textContent='Checking account…';
        try{
            if(!await verified())return;
            const current=await guestLoad(id);
            if(!current||current.online?.owner!==viewer||current.online.legacy)throw Error();
            if(!retry.isConnected)return;
            if(current.revision!==record.revision){location.reload();return;}
            message.textContent=loc()==='en'?'Syncing…':t('loading','Loading…');
            // This screen opens without the list module. The upload needs it.
            await start();
            const url=await upload(current,viewer,payload(current,viewer,JSON.stringify(current.online.scope)));
            if(await verified())location.replace(navHref(url));
        }catch{
            if(await verified())message.textContent='Couldn’t sync. Check your connection and account, then retry. Your saved list is still here.';
        }finally{syncing=false;retry.disabled=false;}
    }
    async function refresh(){
        if(!heading.isConnected){lifetime.abort();return;}
        lock();
        if(offline || navigator.onLine===false || !viewer || viewer!==online.owner || document.hidden)return;
        actions.replaceChildren(back);
        message.textContent='Checking account…';
        if(!await verified())return;
        if(online.list_id && online.acknowledged>=record.revision){
            location.replace(navHref('/list/'+online.list_id));
            return;
        }
        heading.textContent=record.name;
        if(online.legacy){
            message.textContent='Open the full editor to manage the original device and account copies.';
        }else{
            message.textContent='An earlier sync is unfinished. Resume to send the saved changes to the same private account list.';
            action('Resume sync',resume).id='dl-resume';
        }
        action(loc()==='en'?'Back up local copy':t('export_backup','Export backup'),async()=>{
            if(await verified())backup(record);
        });
        actions.append(documentLink(full,'Full editor'),back);
    }
    if(!offline && viewer && viewer===online.owner){
        for(const event of ['online','offline','focus'])window.addEventListener(event,refresh,{signal:lifetime.signal});
        document.addEventListener('visibilitychange',refresh,{signal:lifetime.signal});
    }
    return refresh();
}

export async function openDevice(root, navHref = href => href) {
    const message=root.querySelector('[role=status]');
    const id=decodeURIComponent(location.pathname.replace(/\/$/,'').split('/').pop());
    if (id==='list') return directory(root);
    const full=navHref(path(id)+'?full=1');
    try {
        const record=await guestLoad(id);
        if (!record) {
            const language=loc();
            const notice=document.createTextNode('');
            const recovery=documentLink(navHref('/list'),'');
            const describe=()=>{
                notice.textContent=language==='en'?'This list is missing from this browser. ':t('device_missing','This device list no longer exists.')+' ';
                recovery.textContent=language==='en'?'Manage lists':t('lists','Lists');
            };
            describe();
            message.replaceChildren(notice,recovery);
            if(language!=='en'&&!i18n()?.ready?.())document.addEventListener('ultros:translations',()=>{
                if(notice.isConnected && recovery.isConnected && loc()===language)describe();
            },{once:true});
            return;
        }
        const offline=root.hasAttribute('data-offline-editor');
        if(record.online)return continuation(root,record,full,offline,navHref);
        const [,view]=await Promise.all([start(),import('./device-view.js')]);
        const doc=editable(record);
        const viewer=account();
        const project=()=>import('./device-crafting.js');
        async function workspace(raw) {
            const items=raw.items.filter(row=>row.quantity>0);
            if(!raw.project) return {...raw,items};
            try{
                return await (await project()).project(doc,raw,offline);
            }catch{
                return {...raw,items,manual:items,planError:'Reconnect to load the crafting tools.'};
            }
        }
        const current=await workspace(read(doc));
        let saved=record;
        let stopped=false,draft=false,retryable=false,unwatch;
        function close(){
            stopped=true;
            unwatch?.();
        }
        async function persist(change){
            draft=true;
            retryable=false;
            try{
                if(change)doc.change(JSON.stringify(change));
                // Keep the last durable base for export and an explicit retry.
                const result=await saveDocument(doc,saved,base=>{saved=base;});
                saved=result.record;
                draft=false;
                return workspace(result.next);
            }catch(error){
                if(error?.retryable)retryable=true;
                else close();
                throw error;
            }
        }
        const session={
            current,full,viewer,directory:navHref('/list'),login:signIn(navHref(path(id)+'?make_online=1')),
            watch(update){
                const check=async()=>{
                    if(!root.isConnected){close();return;}
                    if(stopped || draft)return;
                    let latest;
                    try{latest=await guestLoad(id);}catch{return;}
                    if(stopped || draft || !root.isConnected)return;
                    if(!latest || latest.online || latest.revision>saved.revision)await update(latest);
                };
                unwatch=guestWatch(id,()=>saved.revision,check);
                void check(); // Cover changes made while loading the editor.
                return check;
            },
            async refresh(latest){
                if(!latest || latest.online){
                    close();
                    message.replaceChildren('This list was connected or removed in another tab. ',
                        documentLink(navHref('/list'),t('lists','All lists')));
                    root.replaceChildren(message);
                    return;
                }
                mergeRevision(doc,saved,latest);
                const next=read(doc);
                saved=latest;
                return workspace(next);
            },
            async destination(){return destination(viewer);},
            async connect(scope){
                if(stopped||draft||offline||!viewer)throw Error();
                // Check the account again at commit time. Assemble and
                // validate the request before marking the list as connected.
                await destination(viewer);
                const body=payload(saved,viewer,scope);
                saved=await guestConnect(id,viewer,scope,saved.revision);
                close();
                message.textContent=loc()==='en'?'Syncing…':t('loading','Loading…');
                root.replaceChildren(message);
                try{return navHref(await upload(saved,viewer,body));}
                catch{return continuation(root,saved,full,offline,navHref);}
            },
            async price(state,market) {
                return (await project()).quote(doc,state,market);
            },
            async change(change){
                if(stopped || draft) throw new Error(loc()==='en'?'Reopen the list to continue.':t('device_closed','This list is closed. Reopen it to edit.'));
                return persist(change);
            },
            async retry(){
                if(stopped || !retryable)throw Error();
                return persist();
            },
            exportSaved:()=>{if(!saved.online)backup(saved);},
            exportDraft:()=>backup({name:read(doc).name,snapshot:doc.snapshot()}),
            remove:async()=>{
                if(stopped || draft)throw Error();
                await guestRemove(id,saved.revision,true);
                close();
            }
        };
        view.mount(root,session);
        if (!root.hasAttribute('data-offline-editor')) void prepareOffline(root);
    } catch(error) {
        if(error.code==='project' && navigator.onLine && !root.hasAttribute('data-offline-editor')){
            location.replace(full);
            return;
        }
        if(!root.contains(message)) root.replaceChildren(message);
        message.replaceChildren(error.code==='project' ?
            'Reconnect to open this online list in the full editor.' :
            'This device list couldn’t be opened. Your saved data hasn’t been changed. ',
            documentLink(full,'Open the full editor'));
    }
}

async function prepareOffline(root) {
    const state=root.querySelector('#tc-offline-state');
    try{
        if(!navigator.serviceWorker || !isSecureContext) throw new Error();
        const registration=await navigator.serviceWorker.register('/service-worker.js');
        await navigator.serviceWorker.ready;
        const worker=registration.active;
        if(!worker) throw new Error();
        const ready=await new Promise(resolve=>{
            const channel=new MessageChannel();
            const finish=value=>{channel.port1.close();clearTimeout(timer);resolve(value);};
            const timer=setTimeout(()=>finish(false),30000);
            channel.port1.onmessage=event=>finish(event.data?.ready===true);
            worker.postMessage({type:'ULTROS_PREPARE_DEVICE_EDITOR',path:new URL('.',import.meta.url).pathname},[channel.port2]);
        });
        if(!ready) throw new Error();
        state.textContent=loc()==='en'?'Available offline':t('device_saved','Saved on this device');
    }catch{state.textContent='Saved locally · offline reload unavailable';}
}

const offline=document.querySelector('[data-offline-editor]');
if(offline) openDevice(offline).catch(()=>{offline.querySelector('[role=status]').textContent='Unable to open local storage.';});
