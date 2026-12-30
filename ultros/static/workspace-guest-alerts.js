// Shares the Leptos guest-alert and local-inbox records. No item catalogue,
// live prices, webhooks or account notifications are stored in these records.
const i18n = () => globalThis.__ultrosI18n;
const loc = () => i18n()?.locale?.() || (typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en';
const bcp = () => i18n()?.bcp47?.() || (loc() === 'cn' ? 'zh-Hans' : loc() === 'tc' ? 'zh-Hant' : loc());
const fmtNum = (n, opts) => i18n()?.fmtNum ? i18n().fmtNum(n, opts) : new Intl.NumberFormat(bcp(), opts).format(n);
const fmtDate = (d, opts) => {
    if (i18n()?.fmtDate) return i18n().fmtDate(d, opts);
    const v = d instanceof Date ? d : new Date(d);
    return Number.isNaN(v.getTime()) ? '' : new Intl.DateTimeFormat(bcp(), opts).format(v);
};
const t = (key, fallback, vars) => i18n()?.t?.(key, vars, '') || fallback;
const dateTimeOpts = {dateStyle:'short', timeStyle:'short'};
export function marketIndex(regions){
    const worlds=new Map(),names=new Map();
    for(const region of regions){
        names.set('Region:'+region.id,region.name);
        for(const dc of region.datacenters){
            names.set('Datacenter:'+dc.id,dc.name);
            for(const world of dc.worlds){
                names.set('World:'+world.id,world.name);
                worlds.set(world.id,{World:world.id,Datacenter:dc.id,Region:region.id,name:world.name});
            }
        }
    }
    return {worlds,names};
}

export function bestMatch(rule,event,worlds,now){
    if(!rule.enabled||rule.item_id!==event.item_id)return;
    if(rule.last_fired_at && !(now-Date.parse(rule.last_fired_at)>=rule.cooldown_seconds*1000))return;
    const [scope,id]=Object.entries(rule.world_selector||{})[0]||[];
    if(!['World','Datacenter','Region'].includes(scope)||!Number.isSafeInteger(id))return;
    let best;
    for(const [offer] of event.listings){
        if(offer.item_id!==rule.item_id || worlds.get(offer.world_id)?.[scope]!==id)continue;
        if(rule.hq_only&&!offer.hq)continue;
        if(offer.price_per_unit<=rule.price_threshold && (!best||offer.price_per_unit<best.price_per_unit))best=offer;
    }
    return best;
}

function load(key){
    const rows=JSON.parse(localStorage.getItem(key)??'[]');
    if(!Array.isArray(rows))throw new Error('Invalid records');
    return rows;
}
function save(key,rows){
    localStorage.setItem(key,JSON.stringify(rows));
}
// Match Classic's typed receipt. An unreadable record cannot prove that
// the account already has a copy of this guest rule.
function adopted(key){
    const raw=localStorage.getItem(key);
    if(!raw)return false;
    try{
        const id=JSON.parse(raw)?.alert_id;
        return Number.isInteger(id)&&id>0&&id<=2147483647;
    }catch{return false;}
}
const lock=action=>navigator.locks?.request?navigator.locks.request('ultros.guest_alerts.v1',action):Promise.resolve().then(action);

// A readwrite transaction would auto-commit while awaiting the transfer.
// Instead hold the connection that won an upgrade of a dedicated empty DB.
// IndexedDB blocks the next upgrade until this tab closes the connection
// (including on tab exit). No account data or expiring leases are stored.
async function lockAdoption(action,signal){
    if(navigator.locks?.request)return lock(action);
    if(!globalThis.indexedDB)throw new Error('No cross-tab storage lock available');
    let version;
    while(!signal?.aborted){
        const db=await new Promise((resolve,reject)=>{
            const open=indexedDB.open('ultros-guest-alert-transfers',version);
            let upgraded=false;
            open.onupgradeneeded=()=>{upgraded=true;};
            open.onerror=()=>{
                if(open.error.name!=='VersionError')return reject(open.error);
                version=undefined;
                resolve(null);
            };
            open.onsuccess=()=>{
                if(upgraded)return resolve(open.result);
                // Another tab owns this version. Queue behind its connection.
                version=open.result.version+1;
                open.result.close();
                resolve(null);
            };
        });
        if(!db)continue;
        try{
            if(!signal?.aborted)return await action();
        }finally{db.close();}
    }
}
// Reconnecting or navigating can replace the disabled button during a transfer.
// Guard the whole tab even in browsers without Web Locks.
let adopting=false;

export async function enable({page,viewer,one,guestKey,historyKey,counts,announce,subscribe,refreshInbox,state,visit,signal}){
    const signed=!!viewer;
    const feedback=one('#tc-alert-message');
    const say=(key,fallback)=>{
        if(!feedback)return;
        const text=loc()==='en'?fallback:t(key,fallback);
        feedback.textContent=text;
        // A new inbox event may have replaced this message during preload.
        if(loc()!=='en'&&!i18n()?.ready?.())document.addEventListener('ultros:translations',()=>{
            if(feedback.textContent===text)feedback.textContent=t(key,fallback);
        },{once:true,signal});
    };
    const history=one('#tc-local-history');
    const rules=one('#tc-local-rules');
    const form=one('#tc-new-rule[data-guest=true]');
    const adopt=one('#tc-adopt');
    const runtime=page?await state():null;
    const bind=(button,action)=>{
        button.onclick=async()=>{
            button.disabled=true;
            try{await action();}
            catch{say('alert_local_storage','Couldn’t save this change. Check your browser storage and try again.');}
            finally{button.disabled=false;}
        };
    };
    function browserRow(section,id,path,fields){
        const line=runtime.instantiate(one('template',section),fields);
        const image=one('img',line);
        if(Number.isSafeInteger(id)&&id>0)image.src='/static/itemicon/'+id+'?size=Small';
        else image.remove();
        one('a',line).href=path;
        return line;
    }
    function savedAlerts(){
        const saved=load(historyKey);
        if(!history)return;
        history.hidden=!saved.length&&signed;
        const list=one('ul',history);
        const [mark,clear]=history.querySelectorAll('.tc-title button');
        mark.hidden=!saved.some(row=>!row.read);
        one('.tc-blank',history).hidden=!!saved.length;
        one('details',history).hidden=!saved.length;
        const current=new Set(saved.map(row=>row.id.Local));
        const change=async(id,remove=false)=>{
            await lock(()=>{
                const rows=load(historyKey);
                if(remove)save(historyKey,rows.filter(row=>!current.has(row.id.Local)));
                else{
                    for(const row of rows)if(id?row.id.Local===id:current.has(row.id.Local))row.read=true;
                    save(historyKey,rows);
                }
            });
            counts();
            savedAlerts();
        };
        bind(mark,()=>change(null));
        bind(clear,()=>change(null,true));
        list.replaceChildren();
        for(const row of saved.sort((a,b)=>Date.parse(b.at)-Date.parse(a.at))){
            const path=/^\/item\/(?:[\w-]+\/)?\d+(?:\?quality=hq)?$/.test(row.url)?row.url:'/item/'+Number(row.item_id);
            const line=browserRow(history,row.item_id,path,{title:row.title,detail:row.body,flag:!row.read,
                stamp:fmtDate(row.at,dateTimeOpts)});
            line.dataset.unread=String(!row.read);
            bind(one('button',line),()=>change(row.id.Local));
            list.append(line);
        }
    }
    if(history)savedAlerts();

    if(form){
        const submit=one('button',form);
        submit.disabled=false;
        form.onsubmit=async e=>{
            e.preventDefault();
            submit.disabled=true;
            try{
                const f=form.elements;
                const [scope,id]=f.market.selectedOptions[0].dataset.scope.split(':');
                const rule={
                    id:crypto.randomUUID(),item_id:Number(f.namedItem('item').value),
                    world_selector:{[scope]:Number(id)},price_threshold:Number(f.price.value),
                    hq_only:!!f.hq?.checked,cooldown_seconds:Number(f.cooldown.value),
                    last_fired_at:null,enabled:true,created_at:new Date().toISOString()
                };
                await lock(()=>{
                    const rows=load(guestKey);
                    if(rows.length>=50){say('guest_alert_err_limit','This browser has reached its limit of 50 rules. Remove a rule or sign in.');return;}
                    save(guestKey,[...rows,rule]);
                    visit('/alerts?tab=rules');
                });
            }catch{say('alert_local_storage','Couldn’t save this alert. Allow browser storage and try again.');}
            finally{submit.disabled=false;}
        };
    }
    const items=new Map();
    const market={worlds:new Map(),names:new Map()};
    let itemLocale=loc();
    const name=id=>(itemLocale===loc()&&items.get(id))||t('item_fallback','Item #'+id,{id});
    let selected='',catalog,revision=0;
    async function loadNames(rows=load(guestKey)){
        const language=loc();
        if(itemLocale!==language){items.clear();itemLocale=language;}
        const ids=[...new Set(rows.map(r=>r.item_id).filter(id=>!items.has(id)))];
        if(!ids.length)return;
        const url='/market-beta/device-items'+(language!=='en'?'?lang='+encodeURIComponent(language):'');
        const data=await fetch(url,{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({ids})});
        if(!data.ok)return;
        const names=await data.json();
        if(language===itemLocale)for(const row of names)items.set(row.id,row.name);
    }

    function drawRules(rows){
        if(!rules || signed)return;
        rules.hidden=false;
        one('h2 span',rules).textContent=fmtNum(rows.length);
        const permission=one('.tc-title button',rules);
        permission.hidden=window.Notification?.permission!=='default';
        if(!permission.hidden){
            bind(permission,async()=>{
                const result=await Notification.requestPermission();
                if(result==='granted')say('guest_alert_browser_enabled_toast','Desktop notifications enabled.');
                else say('guest_alert_browser_denied_toast','Notifications remain available in your inbox.');
                drawRules(load(guestKey));
            });
        }
        const list=one('ul',rules);
        list.replaceChildren();
        one('.tc-blank',rules).hidden=!!rows.length;
        const change=async(id,remove)=>{
            await lock(()=>{
                const rows=load(guestKey);
                const row=rows.find(r=>r.id===id);
                if(!row)return;
                if(remove)save(guestKey,rows.filter(r=>r.id!==id));
                else{row.enabled=!row.enabled;save(guestKey,rows);}
            });
            await refresh();
        };
        for(const row of rows){
            const key=Object.entries(row.world_selector)[0].join(':');
            const marketName=market.names.get(key);
            const where=marketName||key;
            const path='/item/'+(marketName?encodeURIComponent(marketName)+'/':'')+Number(row.item_id)+(row.hq_only?'?quality=hq':'');
            const item=browserRow(rules,row.item_id,path,{title:name(row.item_id),flag:row.enabled,
                detail:where,hq:row.hq_only,
                price:fmtNum(row.price_threshold),
                stamp:fmtNum(row.cooldown_seconds/60),fired:row.last_fired_at?fmtDate(row.last_fired_at,dateTimeOpts):''});
            const [toggle,remove]=item.querySelectorAll('button');
            bind(toggle,()=>change(row.id,false));
            bind(remove,()=>change(row.id,true));
            list.append(item);
        }
    }

    function offerAdoption(rows){
        if(!signed||!adopt)return;
        adopt.hidden=!rows.length;
        if(!rows.length)return;
        const paused=new Set(rows.filter(r=>!r.enabled).map(r=>r.id));
        const active=new Set(rows.filter(r=>r.enabled).map(r=>r.id));
        const panel=runtime.instantiate(one('template',adopt),{count:active.size,paused:paused.size,total:rows.length});
        one('.tc-controls',adopt)?.remove();
        adopt.append(panel);
        bind(one('button',panel),async()=>{
            if(adopting)return;
            const resume=one('input',panel).checked;
            let complete=false;
            const transfer=async()=>{
                const rows=load(guestKey);
                let transferred=false,rejected=false;
                for(const row of rows){
                    if(signal?.aborted)return;
                    // Never activate an unseen rule or one paused in another tab.
                    if(!(active.has(row.id)&&row.enabled) && !(resume&&paused.has(row.id)))continue;
                    const key='ultros:guest-alert-adoption:v1:'+viewer+':'+row.id;
                    if(!adopted(key)){
                        const {item_id,world_selector,price_threshold,hq_only,cooldown_seconds}=row;
                        let id;
                        try{
                            id=await runtime.transferAlert(viewer,{item_id,world_selector,price_threshold,hq_only,cooldown_seconds});
                        }catch{
                            // An interrupted response leaves the server outcome unknown.
                            say('alert_transfer_unknown','Couldn’t confirm the transfer. Check your account for this alert before retrying.');
                            return;
                        }
                        if(id===0){rejected=true;continue;}
                        // The procedure checks the viewer on each write. A changed
                        // account returns a nonnumeric result and ends this batch.
                        if(!Number.isSafeInteger(id)||id<0){
                            say('guest_alert_adopt_account_changed','Your signed-in account changed during the transfer. Sign in again and retry.');
                            return;
                        }
                        // The first rule can make this session eligible for live notifications,
                        // even if saving its receipt or transferring a later rule fails.
                        if(!transferred)refreshInbox();
                        transferred=true;
                        try{localStorage.setItem(key,JSON.stringify({alert_id:id}));}catch{
                            say('alert_transfer_receipt','The account rule was created, but this browser couldn’t save the transfer. Check account rules before retrying.');
                            return;
                        }
                    }
                    save(guestKey,load(guestKey).filter(r=>r.id!==row.id));
                }
                if(rejected){say('alert_transfer_incomplete','Couldn’t transfer all alerts. Check the signed-in account and remaining rules.');return;}
                complete=true;
            };
            adopting=true;
            try{await lockAdoption(transfer,signal);}
            finally{
                adopting=false;
                // Storage events only reach other tabs. Recount even if writing
                // a receipt failed after some earlier transfers succeeded.
                if(!complete&&!signal?.aborted)offerAdoption(load(guestKey));
            }
            if(complete&&!signal?.aborted)visit('/alerts?tab=rules');
        });
    }

    // A fast listing can beat the dictionary request. Give the current
    // translation load a chance to finish before saving permanent history.
    // Never wait on the network with the cross-tab storage lock held.
    let pendingLocale, pendingTranslation;
    async function receive({Listings}){
        const event=Listings?.Added||Listings?.Updated;
        if(!event)return;
        const language=loc();
        if(language!=='en' && !i18n()?.ready?.()){
            if(pendingLocale!==language){
                pendingLocale=language;
                pendingTranslation=new Promise(resolve=>{
                    const done=()=>{
                        clearTimeout(timer);
                        document.removeEventListener('ultros:translations',done);
                        resolve();
                    };
                    const timer=setTimeout(done,1000);
                    document.addEventListener('ultros:translations',done,{once:true});
                });
            }
            await pendingTranslation;
            if(signal?.aborted)return;
        }
        void lock(()=>{
            const rows=load(guestKey);
            const now=Date.now(),at=new Date(now).toISOString();
            const notices=[];
            for(const row of rows){
                const match=bestMatch(row,event,market.worlds,now);
                if(!match)continue;
                const world=market.worlds.get(match.world_id).name;
                const item=name(row.item_id),price=fmtNum(match.price_per_unit);
                const quality=match.hq?t('hq','HQ'):t('nq','NQ');
                const english=loc()==='en';
                row.last_fired_at=at;
                notices.push({
                    id:{Local:crypto.randomUUID()},item_id:row.item_id,at,read:false,
                    title:english?'Price alert · '+item:t('inbox_guest_hit_title',item+' hit your price',{item}),
                    body:english?price+' gil each · '+quality+' · '+world:
                        t('inbox_guest_hit_body','Listed at '+price+' gil on '+world,{price,world})+' · '+quality,
                    url:'/item/'+encodeURIComponent(world)+'/'+row.item_id+(match.hq?'?quality=hq':''),source_key:row.id+':'+match.id
                });
            }
            if(!notices.length)return;
            // Persist hits before advancing cooldowns. The lock coordinates
            // competing tabs watching the same item.
            save(historyKey,[...load(historyKey),...notices].sort((a,b)=>Date.parse(b.at)-Date.parse(a.at)).slice(0,100));
            save(guestKey,rows);
            counts();
            for(const hit of notices)announce(hit.title,hit.body);
            savedAlerts();
            drawRules(rows);
        }).catch(()=>say('alert_record_failed','The browser couldn’t record a price alert. Check available storage.'));
    }
    async function refresh(){
        const rows=load(guestKey);
        if(signed){offerAdoption(rows);return;}
        drawRules(rows);
        const current=++revision;
        const ids=[...new Set(rows.filter(r=>r.enabled).map(r=>r.item_id))].sort((a,b)=>a-b);
        const key=ids.join(',');
        if(!ids.length&&selected){subscribe(null);selected='';}
        if(!rows.length)return;
        try{
            catalog??=fetch('/api/v1/world_data').then(res=>res.json()).then(data=>Object.assign(market,marketIndex(data.regions)));
            await Promise.all([catalog,loadNames(rows).catch(()=>{})]);
            if(current!==revision)return;
            drawRules(rows);
            if(key!==selected){
                selected=key;
                subscribe({AddSubscribe:{subscription_id:1,msg_type:'Listings',filter:{Items:ids}}},receive);
            }
        }catch{
            catalog=null;
            say('alert_reconnect','Reconnect to check browser prices. Your rules are saved.');
        }
    }
    addEventListener('storage',e=>{
        if(e.key===guestKey||!e.key)refresh().catch(()=>{});
        if(e.key===historyKey||!e.key)savedAlerts();
    },{signal});
    addEventListener('online',()=>refresh().catch(()=>{}),{signal});
    // The background watcher can outlive a language switch. Refresh only its
    // cached names, without reconnecting or touching stored history.
    if(!page)document.addEventListener('ultros:translations',()=>{
        if(itemLocale!==loc())loadNames().catch(()=>{});
    },{signal});
    await refresh();
}
