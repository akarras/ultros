// Shares the Leptos guest-alert and local-inbox records. No item catalogue,
// live prices, webhooks or account notifications are stored in these records.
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
const lock=action=>navigator.locks?navigator.locks.request('ultros.guest_alerts.v1',action):Promise.resolve().then(action);
const money=new Intl.NumberFormat('en');

export async function enable({page,viewer,one,el,link,guestKey,historyKey,counts,announce,subscribe}){
    const signed=!!viewer;
    const feedback=one('#tc-alert-message');
    const say=message=>{if(feedback)feedback.textContent=message;};
    const history=one('#tc-local-history');
    const rules=one('#tc-local-rules');
    const form=one('#tc-new-rule[data-guest=true]');
    const adopt=one('#tc-adopt');
    const controls=(parent,title,action)=>{
        const button=el('button',title,'tc-secondary');
        button.type='button';
        button.onclick=async()=>{
            button.disabled=true;
            try{await action();}
            catch{say('Couldn’t save this change. Check your browser storage and try again.');}
            finally{button.disabled=false;}
        };
        parent.append(button);
        return button;
    };
    const tools=()=>el('div','','tc-controls');
    const itemIcon=(row,id)=>{
        if(!Number.isSafeInteger(id)||id<=0)return;
        const icon=el('img','');
        icon.loading='lazy';
        icon.alt='';
        icon.height=icon.width=32;
        icon.src='/static/itemicon/'+id+'?size=Small';
        row.append(icon);
    };
    function savedAlerts(){
        const saved=load(historyKey);
        if(!history)return;
        if(!saved.length&&signed){history.replaceChildren();history.hidden=true;return;}
        history.hidden=false;
        const top=el('div','','tc-title');
        top.append(el('h2','On this device'));
        const actions=tools();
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
        if(saved.some(r=>!r.read))controls(actions,'Mark all read',()=>change(null));
        if(saved.length){
            const details=el('details','');
            details.append(el('summary','Clear history'));
            controls(details,'Confirm clearing local history',()=>change(null,true));
            actions.append(details);
        }
        top.append(actions);
        const list=el('ul','','tc-roster tc-notifications');
        for(const row of saved.sort((a,b)=>Date.parse(b.at)-Date.parse(a.at))){
            const line=el('li',''),desc=el('div','');
            line.dataset.unread=String(!row.read);
            itemIcon(line,row.item_id);
            const path=/^\/item\/(?:[\w-]+\/)?\d+(?:\?quality=hq)?$/.test(row.url)?row.url:'/item/'+Number(row.item_id);
            desc.append(el('small',(row.read?'':'Unread · ')+new Date(row.at).toLocaleString()),
                link(path,row.title),el('p',row.body));
            line.append(desc);
            if(!row.read){
                const mark=tools();
                controls(mark,'Mark read',()=>change(row.id.Local));
                line.append(mark);
            }
            list.append(line);
        }
        history.replaceChildren(top,list);
        if(!saved.length)history.append(el('p','No notifications in this browser yet.','tc-note'));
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
                    if(rows.length>=50){say('This browser has reached its limit of 50 rules. Remove a rule or sign in.');return;}
                    save(guestKey,[...rows,rule]);
                    location.assign('/alerts?tab=rules');
                });
            }catch{say('Couldn’t save this alert. Allow browser storage and try again.');}
            finally{submit.disabled=false;}
        };
    }
    const items=new Map();
    const market={worlds:new Map(),names:new Map()};
    const name=id=>items.get(id)||'Item #'+id;
    let selected='',catalog,revision=0;
    async function loadNames(rows){
        const ids=[...new Set(rows.map(r=>r.item_id).filter(id=>!items.has(id)))];
        if(!ids.length)return;
        const data=await fetch('/market-beta/device-items',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({ids})});
        if(data.ok)for(const row of await data.json())items.set(row.id,row.name);
    }

    function drawRules(rows){
        if(!rules || signed)return;
        rules.hidden=false;
        const top=el('div','','tc-title');
        top.append(el('h2',rows.length+' / 50 browser alerts'));
        const actions=tools();
        if(window.Notification?.permission==='default'){
            controls(actions,'Enable desktop notifications',async()=>{
                const result=await Notification.requestPermission();
                say(result==='granted'?'Desktop notifications enabled.':'Notifications remain available in your inbox.');
                drawRules(load(guestKey));
            });
        }
        top.append(actions);
        const list=el('ul','','tc-roster tc-notifications');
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
            const item=el('li',''),desc=el('div','');
            itemIcon(item,row.item_id);
            const key=Object.entries(row.world_selector)[0].join(':');
            const marketName=market.names.get(key);
            const where=marketName||key;
            const path='/item/'+(marketName?encodeURIComponent(marketName)+'/':'')+Number(row.item_id)+(row.hq_only?'?quality=hq':'');
            const price=el('span',money.format(row.price_threshold),'tc-gil');
            const line=el('p',where+' · '+(row.hq_only?'HQ only':'Any quality')+' · ≤ ');
            line.append(price);
            desc.append(link(path,name(row.item_id)),line,
                el('small',(row.enabled?'Active':'Paused')+' · '+(row.cooldown_seconds/60)+' min cooldown'));
            if(row.last_fired_at)desc.append(el('small','Last triggered '+new Date(row.last_fired_at).toLocaleString()));
            const buttons=tools();
            controls(buttons,row.enabled?'Pause':'Resume',()=>change(row.id,false));
            const details=el('details','');
            details.append(el('summary','Delete'));
            controls(details,'Confirm deletion',()=>change(row.id,true));
            buttons.append(details);
            item.append(desc,buttons);
            list.append(item);
        }
        rules.replaceChildren(top,list);
        if(!rows.length)rules.append(link('/alerts?tab=new','Create your first price alert →'));
    }

    function offerAdoption(rows){
        if(!signed||!adopt)return;
        adopt.hidden=!rows.length;
        if(!rows.length)return;
        const panel=el('div','','tc-controls');
        const paused=new Set(rows.filter(r=>!r.enabled).map(r=>r.id));
        const active=new Set(rows.filter(r=>r.enabled).map(r=>r.id));
        const text=el('p','Browser alerts stop checking prices while you’re signed in. Move them to your Ultros inbox for background delivery.');
        const include=el('input','');
        if(paused.size){
            const choice=el('label','','tc-alert-check');
            include.type='checkbox';
            choice.append(include,'Turn on and move '+paused.size+' paused '+(paused.size===1?'alert':'alerts'));
            panel.append(choice);
        }
        const button=controls(panel,'Move alerts to account',async()=>{
            const resume=include.checked;
            await lock(async()=>{
                const rows=load(guestKey);
                for(const row of rows){
                    // Never activate an unseen rule or one paused in another tab.
                    if(!(active.has(row.id)&&row.enabled) && !(resume&&paused.has(row.id)))continue;
                    const key='ultros:guest-alert-adoption:v1:'+viewer+':'+row.id;
                    let receipt=JSON.parse(localStorage.getItem(key));
                    if(!receipt?.alert_id){
                        const {item_id,world_selector,price_threshold,hq_only,cooldown_seconds}=row;
                        const res=await fetch('/market-beta/alerts/'+viewer+'/adopt',{
                            method:'POST',headers:{'Content-Type':'application/json'},
                            body:JSON.stringify({trigger:{type:'below_threshold',item_id,world_selector,price_threshold,hq_only},
                                cooldown_seconds,endpoint_ids:[]})
                        });
                        if(!res.ok){say('Couldn’t transfer all alerts. Check the signed-in account and remaining rules.');return;}
                        receipt=await res.json();
                        if(!receipt.alert_id)throw new Error();
                        try{localStorage.setItem(key,JSON.stringify(receipt));}catch{
                            say('The account rule was created, but this browser couldn’t save the transfer. Check account rules before retrying.');
                            return;
                        }
                    }
                    save(guestKey,load(guestKey).filter(r=>r.id!==row.id));
                }
                location.assign('/alerts?tab=rules');
            });
        });
        const update=()=>{
            const count=active.size+(include.checked?paused.size:0);
            button.disabled=!count;
            button.textContent=count?'Move '+count+' '+(count===1?'alert':'alerts')+' to account':'Move alerts to account';
        };
        include.onchange=update;
        update();
        adopt.replaceChildren(text,panel);
    }

    function receive({Listings}){
        const event=Listings?.Added||Listings?.Updated;
        if(!event)return;
        void lock(()=>{
            const rows=load(guestKey);
            const now=Date.now(),at=new Date(now).toISOString();
            const notices=[];
            for(const row of rows){
                const match=bestMatch(row,event,market.worlds,now);
                if(!match)continue;
                const world=market.worlds.get(match.world_id).name;
                row.last_fired_at=at;
                notices.push({
                    id:{Local:crypto.randomUUID()},item_id:row.item_id,at,read:false,
                    title:'Price alert · '+name(row.item_id),body:money.format(match.price_per_unit)+' gil each · '+(match.hq?'HQ':'NQ')+' · '+world,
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
        }).catch(()=>say('The browser couldn’t record a price alert. Check available storage.'));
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
            say('Reconnect to check browser prices. Your rules are saved.');
        }
    }
    addEventListener('storage',e=>{
        if(e.key===guestKey||!e.key)refresh().catch(()=>{});
        if(e.key===historyKey||!e.key)savedAlerts();
    });
    addEventListener('online',()=>refresh().catch(()=>{}));
    await refresh();
}
