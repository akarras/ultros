// This module is published inside /pkg/<revision>/device/. Only an explicit
// device operation loads the local document codec. Sync requires explicit consent.
import init, {DeviceList,online_payload,online_receipt} from './device_lists.js';
import {
    guestCreate, guestLoad, guestSave, guestRemove, guestListRecords, guestConnect, guestAcknowledge,
    encodeGuestListBackup, decodeGuestListBackup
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
        const next=read(doc);
        const result=creating ? await guestCreate(next.name,doc.snapshot()) :
            await guestSave(id,record.revision,next.name,doc.snapshot(),true);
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
const onlineLink=id=>'/login?next='+encodeURIComponent(path(id)+'?make_online=1');

async function destination(viewer){
    const response=await fetch('/api/v1/current_user',{cache:'no-store',redirect:'error'});
    if(!response.ok)throw Error('Sign in again');
    // The current-user endpoint already encodes its ID as a string.
    const {id,username}=await response.json();
    if(id!==viewer)throw Error('Account changed');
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

function continuation(root,record,full,offline){
    const {online,id}=record;
    const viewer=account();
    const heading=document.createElement('h1');
    heading.textContent=record.name;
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
    if(offline)message.textContent='Reconnect to sync this list. Its last device copy remains here.';
    else if(viewer!==online.owner){
        message.textContent='Sign in with the account that connected this list.';
        actions.append(documentLink(onlineLink(id),'Sign in'));
    }else if(online.list_id && online.acknowledged>=record.revision){
        location.replace('/list/'+online.list_id);
        return;
    }else if(online.legacy){
        message.textContent='Open the full editor to manage the original device and account copies.';
    }else{
        message.textContent='An earlier sync is unfinished. Resume to send the saved changes to the same private account list.';
        const retry=action('Resume sync',async()=>{
            retry.disabled=true;
            message.textContent='Checking account…';
            try{
                await destination(viewer);
                const current=await guestLoad(id);
                if(!current||current.online?.owner!==viewer||current.online.legacy)throw Error();
                if(current.revision!==record.revision){location.reload();return;}
                message.textContent=loc()==='en'?'Syncing…':t('loading','Loading…');
                location.replace(await upload(current,viewer,payload(current,viewer,JSON.stringify(current.online.scope))));
            }catch{
                message.textContent='Couldn’t sync. Check your connection and account, then retry. Your saved list is still here.';
                retry.disabled=false;
            }
        });
        retry.id='dl-resume';
    }
    action(loc()==='en'?'Back up local copy':t('export_backup','Export backup'),()=>backup(record));
    if(!offline)actions.append(documentLink(full,'Full editor'));
    actions.append(documentLink('/list',loc()==='en'?'All lists':t('lists','Lists')));
}

export async function openDevice(root) {
    const message=root.querySelector('[role=status]');
    const id=decodeURIComponent(location.pathname.replace(/\/$/,'').split('/').pop());
    if (id==='list') return directory(root);
    const full=path(id)+'?full=1';
    try {
        const [record,,view]=await Promise.all([guestLoad(id),start(),import('./device-view.js')]);
        if (!record) {
            message.replaceChildren(
                loc()==='en'?'This list is missing from this browser. ':t('device_missing','This device list no longer exists.')+' ',
                documentLink('/list',loc()==='en'?'Manage lists':t('lists','Lists'))
            );
            return;
        }
        const offline=root.hasAttribute('data-offline-editor');
        if(record.online)return continuation(root,record,full,offline);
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
        let stopped=false;
        const session={
            current,full,viewer,login:onlineLink(id),
            async destination(){return destination(viewer);},
            async connect(scope){
                if(stopped||offline||!viewer)throw Error();
                // Check the account again at commit time. Assemble and
                // validate the request before marking the list as connected.
                await destination(viewer);
                const body=payload(saved,viewer,scope);
                saved=await guestConnect(id,viewer,scope,saved.revision);
                stopped=true;
                try{return await upload(saved,viewer,body);}
                catch{continuation(root,saved,full,offline);}
            },
            async price(state,market) {
                return (await project()).quote(doc,state,market);
            },
            async change(change){
                if(stopped) throw new Error(loc()==='en'?'Reopen the list to continue.':t('device_closed','This list is closed. Reopen it to edit.'));
                try {
                    doc.change(JSON.stringify(change));
                    const next=read(doc);
                    // The storage transaction checks the revision and clones
                    // the bytes. Only publish after its commit succeeds.
                    saved=await guestSave(id,saved.revision,next.name,doc.snapshot(),true);
                    return workspace(next);
                } catch(error) {
                    // The document may already include this edit. Never retry
                    // it, overwrite a newer revision, or pretend it was saved.
                    stopped=true;
                    throw error;
                }
            },
            exportSaved:()=>backup(saved),
            exportDraft:()=>backup({name:read(doc).name,snapshot:doc.snapshot()}),
            remove:async()=>{
                if(stopped) return;
                await guestRemove(id,saved.revision,true);
                stopped=true;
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
