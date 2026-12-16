// Price books are public. Device orders, counts and exclusions exist only
// inside this tab and a short-lived local worker. No list snapshot is sent.
const revision=new URL(import.meta.url).search;
const one=(s,root=document)=>root.querySelector(s);
const all=(s,root=document)=>[...root.querySelectorAll(s)];
const format=n=>BigInt(n).toLocaleString('en-US');

if(typeof document==='undefined'){
    self.onmessage=async({data:{bundle,market,input}})=>{
        try{
            const source=new URL(bundle);
            if(source.origin!==self.location.origin || !source.pathname.endsWith('/device/device_trips.js'))throw Error();
            const {default:init,compare_trips}=await import(source.href);
            await init();
            const ids=[...new Set(input.items.map(r=>r.item_id))];
            const listings=[];
            for(let i=0;i<ids.length;i+=64){
                const response=await fetch('/market-beta/device-stacks',{
                    method:'POST',redirect:'error',cache:'no-store',headers:{'Content-Type':'application/json'},
                    body:JSON.stringify({market,ids:ids.slice(i,i+64)})
                });
                if(!response.ok)throw Error();
                const rows=await response.json();
                if(listings.length+rows.length>75000)throw Error();
                for(const row of rows)listings.push(row);
            }
            self.postMessage({quote:JSON.parse(compare_trips(JSON.stringify({...input,listings})))});
        }catch{self.postMessage({error:true});}
    };
}

function solve(data,signal){
    return new Promise((resolve,reject)=>{
        signal.throwIfAborted();
        const worker=new Worker(import.meta.url,{type:'module'});
        const stop=()=>{worker.terminate();signal.removeEventListener('abort',cancel);};
        function cancel(){stop();reject(Error('Trip interrupted'));}
        signal.addEventListener('abort',cancel,{once:true});
        worker.onerror=cancel;
        worker.onmessage=({data})=>{
            stop();
            if(data.quote)resolve(data.quote);
            else reject(Error('Trip unavailable'));
        };
        worker.postMessage(data);
    });
}

// Use the same compact stack table and per-listing identifiers as the
// account comparison. Names from device storage are always text nodes.
function cards(quote,orders,worlds,el,nameOf){
    const result=el('section','','tc-project');
    result.id='tc-route-results';
    if(!quote.plans.length){
        result.append(el('p',quote.units?'No matching stacks. Check the market and travel limits.':
            'Nothing left to buy. All shopping counts are complete.','tc-note'));
        return result;
    }
    const totals=el('dl','','tc-stats');
    const best=quote.plans[0];
    for(const [label,n,money] of [['Units needed',quote.units],['Unit estimate',quote.estimate,true],
        [best.missing?'Available stacks':'Whole stacks',best.cost,true],['Extra units',best.extra]]){
        const cell=el('div');
        cell.append(el('dt',label),el('dd',format(n),money?'tc-gil':''));
        if(label==='Unit estimate' && quote.missing)cell.append(el('dd',format(quote.missing)+' short','tc-delta'));
        totals.append(cell);
    }
    result.append(totals);
    for(const plan of quote.plans){
        const card=el('details','','tc-route');
        card.open=plan===best;
        const summary=el('summary');
        const label=el('span','','tc-trip-label');
        const title=plan.stops.map(([id])=>worlds.get(id)).join(' → ');
        label.append(el('strong',title));
        if(plan.approximate)label.append(el('span','Large order · approximate'));
        const counts=el('span','','tc-route-totals');
        counts.append(el('strong',format(plan.cost),'tc-gil'),
            el('span',plan.stops.length+(plan.stops.length===1?' stop':' stops')),
            el('span',format(plan.extra)+' extra'),
            el('span',plan.missing?format(plan.missing)+' short':'Complete',plan.missing?'tc-loss':'tc-gain'));
        summary.append(label,counts);
        const controls=el('div','','tc-lock-controls');
        const lock=el('button','Lock trip','tc-button');
        lock.type='button';
        lock.dataset.lockTrip='';
        lock.setAttribute('aria-label','Lock trip via '+title);
        controls.append(lock,el('span','Record purchases on this device','tc-dim'));
        card.append(summary,controls);
        for(const [world,stacks] of plan.stops){
            const name=worlds.get(world);
            const heading=el('div','','tc-title');
            heading.append(el('h3',name),el('strong',format(stacks.reduce((sum,[,,price,count])=>
                sum+BigInt(price)*BigInt(count),0n)),'tc-gil'));
            const scroll=el('div','','tc-scroll');
            const table=el('table','','tc-compact tc-stack-orders');
            table.dataset.world=name;
            const head=table.createTHead().insertRow();
            const columns=['Item','Quality','Stacks × units','Per unit','Total'];
            for(const text of columns){
                const th=el('th',text);
                th.scope='col';
                head.append(th);
            }
            const body=table.createTBody();
            for(const [row,key,price,quantity,hq] of stacks){
                const tr=body.insertRow();
                Object.assign(tr.dataset,{row,stacks:key,price,quantity});
                const order=orders.get(row);
                const th=el('th');
                th.scope='row';
                const item=el('a',nameOf(order),'tc-identity');
                item.href='/item/'+encodeURIComponent(name)+'/'+order.item_id+'?quality='+(hq?'hq':'nq');
                const img=el('img');
                img.src='/static/itemicon/'+order.item_id+'?size=Small';
                img.loading='lazy';
                img.alt='';
                item.prepend(img);
                th.append(item);
                tr.append(th);
                function cell(text){
                    const td=tr.insertCell();
                    td.dataset.column=columns[td.cellIndex];
                    td.textContent=text;
                    return td;
                }
                cell(hq?'HQ':'NQ');
                cell('1 × '+format(quantity));
                cell('').append(el('span',format(price),'tc-gil'));
                cell('').append(el('span',format(BigInt(price)*BigInt(quantity)),'tc-gil'));
            }
            scroll.append(table);
            card.append(heading,scroll);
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
    const {mountTrip}=await import('./workspace-trip.js'+revision);
    const link=(href,text)=>Object.assign(el('a',text),{href});
    const centers={}, worlds=new Map();
    let homeId=null;
    for(const r of geography)for(const dc of r.datacenters)for(const w of dc.worlds){
        worlds.set(w.id,w.name);
        centers[w.id]=dc.id;
        if(w.name===home)homeId=w.id;
    }
    const heading=el('h2','Compare trips');
    heading.tabIndex=-1;
    const options=el('form');
    const toolbar=el('div','','tc-controls');
    const label=el('label','Travel');
    const limit=el('select');
    limit.add(new Option('Whole market','scope'));
    if(homeId){
        limit.add(new Option('Home data center','dc'));
        limit.add(new Option('Home world','world'));
    }
    label.append(limit);
    const price=el('button','Refresh prices');
    const dismiss=el('button','Close');
    dismiss.type='button';
    const exclusions=el('details','','tc-device-limits');
    const destinations=el('div','','tc-trip-stops');
    exclusions.append(el('summary','Skip worlds or data centers'),destinations);
    toolbar.append(label,price,dismiss);
    options.append(toolbar,exclusions);
    const notice=el('p','','tc-dim');
    notice.setAttribute('role','status');
    const results=el('div');
    room.append(heading,options,notice,results);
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
    async function quote(skipped,version,signal){
        const items=[...current.rows.values()].filter(r=>r.quantity>r.acquired);
        if(items.length>256 || !market || state().planError)throw Error();
        const excluded=all('input:checked',destinations).flatMap(n=>n.value.split(',').map(Number));
        const input={items,centers,limit:limit.value,home:homeId,excluded,skipped};
        const data=await solve({bundle,market,input},signal);
        if(version!==current.version || signal.aborted)return null;
        return cards(data,current.rows,worlds,el,nameOf);
    }
    function hide(){
        invalidate();
        room.hidden=true;
        trigger.textContent='Compare trips';
        if(!blocked())trigger.focus();
    }
    const session=mountTrip({one,all,el,link,revision},{
        room,local:true,end:hide,read:()=>current,blocked,editable:()=>!blocked(),
        header(locked){
            if(locked){
                room.hidden=true;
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
        price.disabled=false;
        if(!room.hidden)notice.textContent='Refresh prices to compare the current list and travel limits.';
    }
    async function compare(){
        if(session.active){one('#tc-active-trip h2').focus();return;}
        invalidate();
        room.hidden=false;
        heading.focus();
        const open=[...current.rows.values()].filter(r=>r.quantity>r.acquired);
        if(open.length>256 || state().planError){
            notice.textContent=open.length>256?'Compare up to 256 unfinished rows at a time.':
                'Review the list’s crafting plan before comparing trips.';
            return;
        }
        if(!open.length){
            notice.textContent='Nothing left to buy. All shopping counts are complete.';
            return;
        }
        const job=request=new AbortController();
        const timeout=setTimeout(()=>job.abort(),20000);
        price.disabled=true;
        notice.textContent='Checking '+market+' stacks on this device…';
        try{
            const result=await quote([],current.version,job.signal);
            if(!result || request!==job)return;
            results.replaceChildren(result);
            notice.textContent=market+' · Before tax and travel. Your list and purchases stay in this browser.';
        }catch{
            if(request===job && !room.hidden)notice.textContent='Couldn’t compare trips. Check your connection or choose a smaller market.';
        }finally{
            clearTimeout(timeout);
            if(request===job){price.disabled=false;request=null;}
        }
    }
    dismiss.onclick=hide;
    options.onchange=invalidate;
    options.onsubmit=event=>{event.preventDefault();void compare();};
    return {
        compare,close(){session.close();hide();},
        update(){invalidate();refreshModel();session.update();}
    };
}
