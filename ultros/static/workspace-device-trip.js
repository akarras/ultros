// Price books are public. Device orders, counts and exclusions exist only
// inside this tab and a short-lived local worker. No list snapshot is sent.
const i18n = () => globalThis.__ultrosI18n;
const loc = () => i18n()?.locale?.() || (typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en';
const bcp = () => i18n()?.bcp47?.() || (loc() === 'cn' ? 'zh-Hans' : loc() === 'tc' ? 'zh-Hant' : loc());
const fmtNum = (n, opts) => i18n()?.fmtNum ? i18n().fmtNum(n, opts) : new Intl.NumberFormat(bcp(), opts).format(n);
const t = (key, fallback, vars) => i18n()?.t ? i18n().t(key, vars, fallback) : fallback;
const revision=new URL(import.meta.url).search;
const one=(s,root=document)=>root.querySelector(s);
const all=(s,root=document)=>[...root.querySelectorAll(s)];
const format=n=>fmtNum(BigInt(n));
// Keep the same eight sequential requests and transfer budget. Each public
// item can serve three local orders (Any, HQ and NQ).
const MAX_REQUESTS=8, BATCH_SIZE=128, MAX_ITEMS=MAX_REQUESTS*BATCH_SIZE, MAX_BATCH_STACKS=50000, MAX_STACKS=75000;

function itemIds(items){
    if(items.length>3*MAX_ITEMS)return null;
    const ids=new Set(items.map(row=>row.item_id));
    return ids.size<=MAX_ITEMS?[...ids]:null;
}

async function marketStacks(market,ids){
    const listings=[];
    // Allow room for a failed lookup and a split even on a dense last batch.
    const normal=ids.length>64*(MAX_REQUESTS-2)?BATCH_SIZE:64;
    let offset=0,size=normal;
    for(let left=MAX_REQUESTS;left>0 && offset<ids.length;left--){
        const batch=ids.slice(offset,offset+size);
        const response=await fetch('/market-beta/device-stacks',{
            method:'POST',redirect:'error',cache:'no-store',headers:{'Content-Type':'application/json'},
            body:JSON.stringify({market,ids:batch})
        });
        // A 413 returns no prices. Retry a smaller prefix and pack the rest
        // into the remaining requests, including any IDs beyond this batch.
        if(response.status===413 && batch.length>1){
            const minimum=ids.length-offset-(left-2)*BATCH_SIZE;
            size=Math.max(Math.floor(batch.length/2),minimum);
            if(size>=batch.length)throw Error();
            continue;
        }
        if(!response.ok || response.status!==200 || response.headers?.has('content-range'))throw Error();
        const rows=await response.json();
        if(!Array.isArray(rows) || rows.length>MAX_BATCH_STACKS || listings.length+rows.length>MAX_STACKS)throw Error();
        const requested=new Set(batch);
        for(const row of rows){
            if(!Array.isArray(row) || !requested.has(row[2]))throw Error();
            listings.push(row);
        }
        offset+=batch.length;
        size=ids.length-offset>normal*(left-1)?BATCH_SIZE:normal;
    }
    if(offset!==ids.length)throw Error();
    return listings;
}

if(typeof document==='undefined'){
    self.onmessage=async({data:{bundle,market,input}})=>{
        try{
            const ids=itemIds(input.items);
            if(!ids || input.skipped.length>MAX_STACKS)throw Error();
            const source=new URL(bundle);
            if(source.origin!==self.location.origin || !source.pathname.endsWith('/device/device_trips.js'))throw Error();
            const {default:init,compare_trips}=await import(source.href);
            await init();
            const listings=await marketStacks(market,ids);
            self.postMessage({quote:JSON.parse(compare_trips(JSON.stringify({...input,listings})))});
        }catch{self.postMessage({error:true});}
    };
}

export function solve(data,signal){
    return new Promise((resolve,reject)=>{
        signal.throwIfAborted();
        if(!itemIds(data.input.items) || data.input.skipped.length>MAX_STACKS)throw Error('Trip too large');
        const worker=new Worker(import.meta.url,{type:'module'});
        const stop=()=>{worker.terminate();signal.removeEventListener('abort',cancel);};
        function cancel(){stop();reject(Error('Trip interrupted'));}
        signal.addEventListener('abort',cancel,{once:true});
        worker.onerror=worker.onmessageerror=cancel;
        worker.onmessage=({data})=>{
            stop();
            if(data.quote)resolve(data.quote);
            else reject(Error('Trip unavailable'));
        };
        try{worker.postMessage(data);}catch{cancel();}
    });
}

// Use the same compact stack table and per-listing identifiers as the
// account comparison. Names from device storage are always text nodes.
export function cards(quote,orders,worlds,el,nameOf,runtime){
    const result=one('#tc-device-results').content.firstElementChild.cloneNode(true);
    if(quote.book)result.dataset.book=quote.book;
    const best=quote.plans[0];
    if(!best){
        result.replaceChildren(el('p',quote.units?'No matching stacks. Check the market and travel limits.':
            'Nothing left to buy. All shopping counts are complete.','tc-note'));
        return result;
    }
    const totals=all('dd:not(.tc-delta)',result);
    [quote.units,quote.estimate,best.cost,best.extra].forEach((n,i)=>totals[i].textContent=format(n));
    if(best.missing)totals[2].previousElementSibling.textContent='Available stacks';
    if(quote.missing){
        const delta=one('.tc-delta',result);
        delta.hidden=false;
        delta.textContent=format(quote.missing)+' short';
    }
    const stack=one('#tc-device-stack').content.firstElementChild;
    for(const plan of quote.plans){
        const title=plan.stops.map(([id])=>worlds.get(id)).join(' → ');
        const card=runtime.instantiate(one('#tc-device-route'),{
            worlds:title,approximate:plan.approximate,cost:format(plan.cost),stops:plan.stops.length,
            extra:format(plan.extra),missing:plan.missing?format(plan.missing):''
        });
        card.open=plan===best;
        one('[data-lock-trip]',card).setAttribute('aria-label','Lock trip via '+title);
        for(const [world,stacks] of plan.stops){
            const name=worlds.get(world);
            const stop=one('#tc-device-stop').content.cloneNode(true);
            one('h3',stop).textContent=name;
            one('strong',stop).textContent=format(stacks.reduce((sum,[,,price,count])=>
                sum+BigInt(price)*BigInt(count),0n));
            one('table',stop).dataset.world=name;
            const body=one('tbody',stop);
            // Match the account table's compact runs. The lock controller
            // expands these decimal IDs in purchase order for receipts.
            for(let i=0;i<stacks.length;){
                const [row,key,price,quantity,hq]=stacks[i++],keys=[key];
                while(i<stacks.length){
                    const [next,id,p,q,quality]=stacks[i];
                    if(next!==row || p!==price || q!==quantity || quality!==hq)break;
                    keys.push(id);
                    i++;
                }
                const tr=stack.cloneNode(true),order=orders.get(row);
                Object.assign(tr.dataset,{row,stacks:keys.join(','),price,quantity});
                const item=one('a',tr);
                item.href='/item/'+encodeURIComponent(name)+'/'+order.item_id+'?quality='+(hq?'hq':'nq');
                one('img',item).src='/static/itemicon/'+order.item_id+'?size=Small';
                item.append(nameOf(order));
                const [quality,count,unit,total]=all('td',tr);
                quality.textContent=hq?t('hq','HQ'):t('nq','NQ');
                count.textContent=format(keys.length)+' × '+format(quantity);
                unit.firstElementChild.textContent=format(price);
                total.firstElementChild.textContent=format(BigInt(price)*BigInt(quantity)*BigInt(keys.length));
                body.append(tr);
            }
            card.append(stop);
        }
        if(plan.short.length){
            const lost=el('ul');
            for(const [id,missing] of plan.short)lost.append(el('li',nameOf(orders.get(id))+' · '+format(missing)+' short'));
            card.append(lost);
        }
        result.append(card);
    }
    return result;
}

export async function deviceTrips({room,trigger,scope,geography,home,el,nameOf,bundle,state,blocked,set}){
    const style=el('link');
    style.rel='stylesheet';
    style.href='/static/workspace-project.css'+revision;
    document.head.append(style);
    const [{mountTrip},runtime]=await Promise.all([import('./workspace-trip.js'+revision),import('./workspace-runtime.js'+revision)]);
    const centers={}, worlds=new Map();
    let homeId=null;
    for(const r of geography)for(const dc of r.datacenters)for(const w of dc.worlds){
        worlds.set(w.id,w.name);
        centers[w.id]=dc.id;
        if(w.name===home)homeId=w.id;
    }
    const options=runtime.instantiate(one('#tc-device-controls'));
    const heading=one('h2',options),limit=one('select',options),destinations=one('.tc-trip-stops',options);
    const dismiss=one('button[type=button]',options),submit=one('button[type=submit]',options);
    const refreshLabel=submit?.textContent;
    if(!homeId)limit.length=1;
    const notice=text=>runtime.send(options,'message',text);
    const loading=busy=>runtime.send(options,'loading',busy);
    const results=el('div');
    room.append(options,results);
    let revisionId=1,current,market,request;
    function refreshModel(){
        const data=state();
        current={version:String(++revisionId),project:data.project,name:data.name,home,
            market:scope.selectedOptions[0]?.dataset.name,rows:new Map(data.items.map(r=>[r.id,r]))};
        if(market===current.market)return;
        market=current.market;
        limit.value='scope';
        destinations.replaceChildren();
        const selected=JSON.parse(scope.value||'{}');
        for(const region of geography)for(const dc of region.datacenters){
            const eligible=dc.worlds.filter(w=>w.id===selected.World || dc.id===selected.Datacenter || region.id===selected.Region);
            if(!eligible.length)continue;
            const group=el('fieldset');
            group.append(el('legend',dc.name));
            function exclude(text,ids){
                const row=el('label');
                const box=el('input');
                box.type='checkbox';
                box.value=ids.join(',');
                row.append(box,' '+text);
                group.append(row);
            }
            if(eligible.length>1)exclude('All of '+dc.name,eligible.map(w=>w.id));
            for(const w of eligible)exclude(w.name,[w.id]);
            destinations.append(group);
        }
    }
    refreshModel();
    function policy(){
        return {limit:limit.value,excluded:all('input:checked',destinations).flatMap(n=>n.value.split(',').map(Number))};
    }
    async function quote(skipped,version,signal,proposed=policy()){
        const items=[...current.rows.values()].filter(r=>r.quantity>r.acquired);
        if(!market || state().planError)throw Error();
        const input={items,centers,...proposed,home:homeId,skipped};
        const data=await solve({bundle,market,input},signal);
        if(version!==current.version || signal.aborted)return null;
        return cards(data,current.rows,worlds,el,nameOf,runtime);
    }
    function hide(){
        invalidate();
        room.hidden=true;
        dismiss.hidden=false;
        submit.disabled=false;
        submit.textContent=refreshLabel;
        trigger.textContent='Compare trips';
        if(!blocked())trigger.focus();
    }
    const session=mountTrip({one,all,el,revision,runtime},{
        room,local:true,end:hide,read:()=>current,blocked,editable:()=>!blocked(),
        policy,reviewButton:()=>submit,
        header(locked){
            if(locked){
                dismiss.hidden=true;
                notice('Travel changes apply only when you choose a replacement route.');
                trigger.textContent='Show locked trip';
                results.replaceChildren();
            }
        },
        async purchase(row,to){
            const now=current.rows.get(row.id);
            if(blocked() || now?.acquired!==row.acquired)return false;
            return await set(now,to)?'local':false;
        },
        quote,refresh(){}
    });
    function invalidate(){
        request?.abort();
        request=null;
        results.replaceChildren();
        loading(false);
        if(!room.hidden)notice('Refresh prices to compare the current list and travel limits.');
    }
    function classic(){
        // Classic reads the same document from IndexedDB. Keep private travel
        // exclusions and any other page flags out of the navigation request.
        const link=el('a','Compare trips in Classic','tc-view-button');
        link.href=location.pathname+'?full=1&buy=true';
        results.replaceChildren(link);
    }
    async function compare(){
        if(session.active){one('#tc-active-trip h2').focus();return;}
        invalidate();
        room.hidden=false;
        heading.focus();
        const open=[...current.rows.values()].filter(r=>r.quantity>r.acquired);
        if(!itemIds(open)){
            notice('Compare up to '+format(MAX_ITEMS)+' distinct items here. Open this device list in Classic to compare the whole list.');
            classic();
            return;
        }
        if(state().planError){
            notice('Review the list’s crafting plan before comparing trips.');
            return;
        }
        if(!open.length){
            notice('Nothing left to buy. All shopping counts are complete.');
            return;
        }
        const job=request=new AbortController();
        const timeout=setTimeout(()=>job.abort(),20000);
        loading(true);
        notice('Checking '+market+' stacks on this device…');
        try{
            const result=await quote([],current.version,job.signal);
            if(!result || request!==job)return;
            results.replaceChildren(result);
            notice(market+' · Before tax and travel. Your list and purchases stay in this browser.');
        }catch{
            if(request===job && !room.hidden){
                notice('Couldn’t compare trips. Check your connection or choose a smaller market.');
                classic();
            }
        }finally{
            clearTimeout(timeout);
            if(request===job){loading(false);request=null;}
        }
    }
    dismiss.onclick=hide;
    options.onchange=()=>session.active?session.travelChanged():invalidate();
    options.onsubmit=event=>{
        event.preventDefault();
        if(session.active)void session.review();
        else void compare();
    };
    return {
        compare,close(){session.close();hide();},
        update(){invalidate();refreshModel();session.update();}
    };
}
