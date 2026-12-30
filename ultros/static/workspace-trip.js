// Only Compare trips loads this module. A tab keeps its own itinerary.
// Oversized account trips share the device solver and keep account writes.
const i18n = () => globalThis.__ultrosI18n;
const loc = () => i18n()?.locale?.() || (typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en';
const bcp = () => i18n()?.bcp47?.() || (loc() === 'cn' ? 'zh-Hans' : loc() === 'tc' ? 'zh-Hant' : loc());
const fmtNum = (n, opts) => i18n()?.fmtNum ? i18n().fmtNum(n, opts) : new Intl.NumberFormat(bcp(), opts).format(n);
const t = (key, fallback, vars) => i18n()?.t ? i18n().t(key, vars, fallback) : fallback;
const sameOrder=(a,b)=>a && b && a.id===b.id && a.item_id===b.item_id && a.hq===b.hq;
const matches=(a,b)=>sameOrder(a,b) && a.quantity===b.quantity;
const gil=value=>fmtNum(value);

// A stack can exceed the remaining need. Charge for the entire stack but
// never record more than the list quantity. Keep listing ids as strings.
export function itinerary(orders,stops){
    const offsets=new Map(), seen=new Set(), result=[];
    for(const stop of stops){
        const stacks=[];
        for(const stack of stop.stacks){
            const order=orders.get(stack.row);
            if(!order || seen.has(stack.key) || !/^-?\d+$/.test(stack.key) ||
                !Number.isSafeInteger(stack.quantity) || stack.quantity<1 ||
                !Number.isSafeInteger(stack.price) || stack.price<1)throw Error('Invalid stack');
            seen.add(stack.key);
            const start=offsets.get(order.id)??order.acquired;
            // An older greedy quote may reach the target at home before a
            // cheaper stack on a later stop. Never create a zero-unit receipt.
            if(start===order.quantity && offsets.has(order.id))continue;
            const end=Math.min(start+stack.quantity,order.quantity);
            if(end<=start)throw Error('Unexpected stack');
            offsets.set(order.id,end);
            stacks.push({...stack,order,start,end});
        }
        if(stacks.length)result.push({...stop,stacks});
    }
    return result;
}

// A live count is allocated in the frozen, home-first order. Never advance
// to a second stack of the same row until the first has been accounted for.
export function progress(stops,orders,unavailable){
    return stops.map(stop=>({...stop,stacks:stop.stacks.map(stack=>{
        const row=orders.get(stack.row);
        const changed=!matches(stack.order,row) || row.acquired<stack.order.acquired;
        const left=changed?0:Math.max(0,stack.end-Math.max(stack.start,row.acquired));
        const done=!changed && left===0;
        const skipped=!done && unavailable.has(stack.key);
        const earlier=!changed && row.acquired<stack.start;
        const canBuy=!done && !changed && !skipped && !earlier && !row.blocked;
        return {...stack,left,done,changed,skipped,earlier,canBuy,pending:!!row?.pending};
    })}));
}

// Remember the relationship to the original count across successive plans.
// An undo below that threshold returns this exact listing to the solver.
export function spent(receipts,orders,unavailable){
    const skip=new Set(unavailable);
    for(const [id,{order,start}] of receipts){
        const row=orders.get(order.id);
        if(sameOrder(row,order) && row.acquired>start)skip.add(id);
    }
    return [...skip];
}

export function withDrafts(rows,drafts,project,offline){
    const orders=new Map(rows);
    for(const draft of drafts){
        const row=orders.get(draft.body.id);
        if(!row)continue;
        const pending=offline && matches(draft.body,row) && draft.project===project &&
            draft.state==='queued' && draft.expected===row.acquired && !row.pending && !row.blocked;
        orders.set(row.id,pending?{...row,pending:true,acquired:draft.body.acquired}:
            {...rows.get(row.id),blocked:true});
    }
    return orders;
}

function snapshot(data){
    const rows=new Map(JSON.parse(data.rows).map(([id,item_id,hq,quantity,acquired])=>
        [id,{id,item_id,hq,quantity,acquired}]));
    return {rows,project:data.project==='true',name:data.name,market:data.market,home:data.home};
}

function route(card,source,{one,all}){
    const stops=all('.tc-stack-orders',card).map(table=>({
        world:table.dataset.world,
        stacks:all('tbody tr',table).flatMap(tr=>{
            const item=one('.tc-identity',tr);
            const stack={
                row:Number(tr.dataset.row), price:Number(tr.dataset.price), quantity:Number(tr.dataset.quantity),
                quality:one('[data-column=Quality]',tr).textContent,
                name:item.textContent.trim(),icon:one('img',item).src,href:item.href
            };
            return tr.dataset.stacks.split(',').map(key=>({...stack,key}));
        })
    }));
    if(!stops.length || stops.some(s=>!s.stacks.length))throw Error('Missing trip');
    const locked=itinerary(source.rows,stops);
    let total=one('.tc-route-totals strong',card).textContent;
    if(locked.length!==stops.length || locked.some((stop,i)=>stop.stacks.length!==stops[i].stacks.length)){
        let cost=0n;
        for(const {stacks} of locked)for(const stack of stacks)cost+=BigInt(stack.price)*BigInt(stack.quantity);
        total=gil(cost);
    }
    return {
        source,stops:locked,total,
        shortages:all('li',card).map(li=>li.textContent.trim())
    };
}

function button(el,label,action,style='tc-view-button'){
    const node=el('button',label,style);
    node.type='button';
    node.addEventListener('click',action);
    return node;
}

function companionState(active,stops,index,canEdit,undo,summary,notice){
    const stop=stops[index];
    return JSON.stringify({
        title:active.source.name,world:stop.world,progress:summary,
        canEdit,canUndoPurchase:undo,hasNext:index+1<stops.length && stop.stacks.every(s=>s.done),
        labels:{keepOpen:notice||'Keep this tab open. Your trip uses the prices you locked.'},
        rows:stop.stacks.map(s=>({
            key:s.key,name:s.name,quantity:s.left,done:s.done,canBuy:s.canBuy,
            quantityLabel:'Quantity purchased for '+s.name,
            description:s.quality+' · '+stackStatus(s)+' · '+gil(BigInt(s.price)*BigInt(s.quantity))+' '+t('gil','gil')
        }))
    });
}

function stackStatus(s){
    if(s.changed)return 'List changed';
    if(s.done)return s.pending?'Saved offline':'Recorded';
    if(s.skipped)return 'Unavailable';
    if(s.earlier)return 'Buy earlier stack first';
    if(!s.canBuy)return 'Review pending count';
    return gil(s.left)+' needed'+(s.pending?' · Saved offline':'');
}

// A native travel form also carries the current page's task and filters.
// Only these three fields may be proposed to the itinerary endpoint.
export function travelProposal(fields){
    return {
        travel:fields.get('travel'),
        'excluded-worlds':fields.getAll('excluded-worlds').join(','),
        'excluded-datacenters':fields.getAll('excluded-datacenters').join(',')
    };
}

export function travelAddress(href,policy){
    const url=new URL(href);
    for(const [name,value] of Object.entries(policy)){
        if(!value || name==='travel' && value==='scope')url.searchParams.delete(name);
        else url.searchParams.set(name,value);
    }
    return url.href;
}

// An account trip uses exact, viewer-bound snapshots. The device editor
// supplies an IndexedDB-backed adapter and never calls these endpoints.
export function enableTrips(helpers,viewer,listId,queued){
    const {one,all,el,pendingLocalEdits,navHref=href=>href}=helpers;
    const room=one('#tc-list-room');
    const meta=()=>one('#tc-list-watch',room)?.dataset;
    const tripAddress=()=>navHref('/list/'+listId+'?mode=routes'+one('#tc-shopping',room).dataset.trip);
    let controls,context;
    let initial;
    function revoked(){
        room.dispatchEvent(new Event('ultros:trip-revoked'));
        if(meta() && room.isConnected){room.replaceChildren();room.dispatchEvent(new Event('ultros:list-access'));location.reload();}
    }
    async function comparison(result,skip,version,signal){
        if(!result.dataset.tripWorker)return result;
        try{
            const {accountComparison}=await import('./workspace-account-trip.js'+helpers.revision);
            const cards=await accountComparison(helpers,options.read,result,skip,version,signal);
            if(!cards || cards===result)return cards;
            // Public market reads can outlive a session or a list edit, even
            // with live updates paused. Matching stamps skip all pricing.
            if(signal.aborted || helpers.signal.aborted || meta()?.version!==version)return null;
            const check=await helpers.runtime.snapshot('tc-list-update',tripAddress(),
                JSON.stringify({viewer,counts:true,version}),signal);
            if(signal.aborted || helpers.signal.aborted)return null;
            if(check===null){revoked();return null;}
            return meta()?.version===version && check.dataset.snapshot==='ready' && !check.hasChildNodes()?cards:null;
        }catch{
            // Keep the server's Classic link, including the proposed travel limits.
            return result;
        }
    }
    function stopInitial(){
        initial?.job.abort();
        initial=null;
    }
    async function initialComparison(){
        const note=one('[data-trip-worker]',room);
        if(initial?.note===note)return;
        stopInitial();
        if(!note?.dataset.tripWorker)return;
        const job=new AbortController(),version=meta()?.version;
        initial={note,job};
        const timer=setTimeout(()=>job.abort(),20000);
        const label=one('span',note), fallback=label.textContent;
        label.textContent=loc()==='en'?'Comparing trips on this device…':t('loading','Loading…');
        try{
            const result=await comparison(note,[],version,job.signal);
            if(result && result!==note && !job.signal.aborted && room.contains(note) &&
                meta()?.version===version)note.replaceWith(result);
        }finally{
            clearTimeout(timer);
            label.textContent=fallback;
        }
    }
    helpers.signal.addEventListener('abort',stopInitial,{once:true});
    addEventListener('pagehide',stopInitial,{signal:helpers.signal});
    function travelEditor(){
        const incoming=one('#tc-shopping .tc-trip',room);
        if(!incoming)return;
        const {market,home}=one('#tc-trip-data',room).dataset;
        const key=JSON.stringify([market,home,one('#tc-shopping',room).dataset.trip]);
        // Counts refresh the entire room. Keep the draft outside it so that
        // editing a destination neither blocks a refresh nor loses focus.
        if(controls && context===key){incoming.remove();return;}
        controls?.remove();
        controls=incoming;
        context=key;
        room.after(controls);
        const form=one('form',controls);
        form.reset();
        form.onchange=()=>session.travelChanged();
        form.onsubmit=event=>{event.preventDefault();void session.review();};
        for(const clear of all('[data-clear-travel]',controls)){
            clear.replaceWith(button(el,clear.textContent,()=>{
                one('select',form).value='scope';
                for(const box of all('input[type=checkbox]',form))box.checked=false;
                session.travelChanged();
                void session.review();
            }));
        }
    }
    const options={
        room,
        blocked:()=>pendingLocalEdits()(listId),
        editable:()=>meta()?.editable==='true',
        read(){
            const data=one('#tc-trip-data',room);
            if(!data || !meta())return;
            return {...snapshot(data.dataset),version:meta().version};
        },
        header(locked){
            for(const control of all('.tc-lock-controls',room))control.hidden=false;
            if(!locked){void initialComparison();return;}
            stopInitial();
            room.dispatchEvent(new Event('ultros:trip-locked'));
            one('#tc-route-results',room)?.remove();
            one('#tc-shopping h1',room).textContent=loc()==='en'?'Shopping trip':t('shopping_list','Shopping list');
            travelEditor();
            one('#tc-quote-change',room).hidden=true;
            one('[data-refresh-trip]',room).hidden=true;
        },
        policy:()=>travelProposal(new FormData(one('form',controls))),
        reviewButton:()=>one('button[type=submit]',controls),
        adopt(policy){
            history.replaceState(history.state,'',travelAddress(location.href,policy));
            for(const link of all('.tc-tools .tc-mode, .tc-list-live a, #tc-shopping nav a')){
                if(link.pathname===location.pathname)link.href=travelAddress(link.href,policy);
            }
            room.dispatchEvent(new Event('ultros:trip-travel'));
        },
        close(){stopInitial();controls?.remove();controls=null;},
        purchase(row,to,project,signal){
            const body={id:row.id,list_id:Number(listId),item_id:row.item_id,hq:row.hq,quantity:row.quantity,acquired:to};
            return queued.purchase(body,row.acquired,project,signal);
        },
        refresh(){
            if(room.dispatchEvent(new Event('ultros:list-refresh',{cancelable:true})) &&
                !document.hidden && navigator.onLine)session.checkFailed();
        },
        async quote(skip,version,signal,proposed){
            const quote=await helpers.runtime.snapshot('tc-reprice',tripAddress(),JSON.stringify({viewer,version,skip,proposed}),signal);
            if(signal.aborted)return;
            if(quote===null){revoked();return;}
            if(quote.dataset.snapshot==='changed')return null;
            const result=quote.firstElementChild;
            if(!result?.matches('#tc-route-results,.tc-note'))throw Error();
            return comparison(result,skip,version,signal);
        }
    };
    const session=mountTrip(helpers,options);
    room.addEventListener('ultros:list-access',session.update);
    addEventListener('storage',event=>{
        if(!event.key || event.key.startsWith('ultros.listdoc.'))session.draw();
    },{signal:helpers.signal});
    queued.watchTrip(session.progress,options.read);
    return session;
}

// A selected itinerary is one snapshot, independent of the changing list.
// Both editors supply row counts, guarded writes and their own price source.
export function mountTrip(helpers,options){
    const {one,all,el,revision,runtime}=helpers;
    const {room,refresh}=options;
    const panel=runtime.instantiate(one('#tc-trip-panel'),{},helpers.signal);
    room.after(panel);
    const title=one('h2',panel), [total,perWorld]=all('.tc-trip-totals strong',panel);
    const summary=one('.tc-dim',panel), meter=one('progress',panel), nav=one('nav',panel);
    const status=one('.tc-trip-status',panel), drift=one('.tc-note',panel);
    const [undo,pop,review,end]=all('.tc-trip-actions button',panel);
    const detail=one('.tc-trip-lines',panel), next=one(':scope > button',panel);
    const missing=one('.tc-trip-missing',panel), preview=one('.tc-trip-preview',panel);
    undo.onclick=()=>save(null);
    pop.onclick=open;
    review.onclick=()=>reviewTrip();
    next.onclick=()=>select(index+1);
    end.onclick=()=>{
        if(pending)return;
        close();
        if(options.end)options.end();
        else location.reload();
    };
    const unavailable=new Set(), receipts=new Map();
    const typed=new Map();
    let live,active,rendered,index=0,version,drafts=[],syncing=false,history=[],generation=0;
    let pending,checking,companion,companionFrame,uncertain=false,confirming=false,pricesChanged=false;
    let policy,proposal;
    const changedTravel=()=>JSON.stringify(policy)!==active.policy;
    const blocked=()=>syncing || pending || uncertain || options.blocked();
    const editable=()=>options.editable() && live.project===active.source.project;
    const orders=()=>withDrafts(live.rows,drafts,live.project,!navigator.onLine);
    const stops=()=>progress(active.stops,orders(),unavailable);
    const message=text=>runtime.send(panel,'message',text);
    function stopQuote(){
        checking?.abort();
        checking=null;
    }
    function discardReview(){
        stopQuote();
        proposal=null;
        delete preview.dataset.stale;
        preview.hidden=true;
        preview.replaceChildren();
    }
    // A purchase can finish while a replacement is open or being checked.
    // Keep the comparison visible, but its next action can only reprice.
    function staleReview(){
        stopQuote();
        if(!proposal || proposal.stale)return;
        proposal.stale=true;
        preview.dataset.stale='true';
        proposal.explanation.textContent='This proposal is out of date. Refresh it to check the remaining stacks. Your current trip stays locked.';
        for(const {control,caption} of proposal.controls){
            control.textContent='Refresh proposal';
            control.setAttribute('aria-label','Refresh proposal');
            caption.textContent='Out of date';
        }
        if(!proposal.controls.length){
            // Undo can restore stock after a quote with no route cards.
            const empty=proposal;
            const retry=button(el,'Refresh proposal',()=>proposal===empty && reviewTrip());
            proposal.controls.push({control:retry});
            preview.append(retry);
        }
    }
    function travelChanged(){
        if(!active)return;
        discardReview();
        policy=options.policy();
        message('Current trip kept. Review prices to compare routes with these travel settings.');
        draw();
    }
    function close(){
        pending?.abort();
        pending=null;
        discardReview();
        options.close?.();
        policy=null;
        companion?.closeCompanion();
        companionFrame=null;
        active=null;
        rendered=null;
        history=[];
        receipts.clear();
        unavailable.clear();
        typed.clear();
        panel.hidden=true;
        meter.value=0;
        meter.max=1;
        detail.replaceChildren();
        nav.replaceChildren();
        title.textContent=total.textContent=perWorld.textContent=summary.textContent='';
        message('');
        runtime.send(panel,'notice','');
        confirming=uncertain=false;
        missing.replaceChildren();
    }
    function select(position){
        if(!active || position<0 || position>=active.stops.length)return;
        index=position;
        draw();
        title.focus();
    }
    function lastPurchase(){
        const last=history.at(-1);
        if(!last)return;
        const row=orders().get(last.row.id);
        if(matches(row,last.row) && !row.blocked && row.acquired===last.to)return last;
    }
    function activate(card){
        let selected;
        try{selected=route(card,live,helpers);}
        catch{message('Could not read this route. Refresh prices to try again.');return;}
        const switching=active && options.adopt && changedTravel();
        if(switching){
            options.adopt(policy);
            // Only a count snapshot for the new travel settings can supply
            // the next version. Keep the guarded purchase history intact.
            version=null;
        }
        generation++;
        discardReview();
        // Receipts belong to trips that the player actually adopted. Preview
        // cards never change them, even if the server reorders the options.
        if(active){
            for(const [key,{order,start}] of receipts){
                const row=live.rows.get(order.id);
                if(!sameOrder(row,order) || row.acquired<=start)receipts.delete(key);
            }
        }
        active=selected;
        for(const {stacks} of active.stops){
            for(const {key,order,start} of stacks)receipts.set(key,{order,start});
        }
        pricesChanged=false;
        if(!lastPurchase())history=[];
        typed.clear();
        panel.hidden=false;
        options.header(true);
        policy=options.policy();
        active.policy=JSON.stringify(policy);
        message(options.local?'Locked in this tab. Purchases save on this device.':'Locked in this tab. Purchases update the list.');
        select(0);
        if(switching)refresh();
        if(!companion)import('./list-companion.mjs'+revision).then(api=>{
            companion=api;
            pop.disabled=false;
        }).catch(()=>{pop.hidden=true;});
    }
    function adoptCounts(){
        const model=options.read();
        if(!model){close();live=null;return;}
        if(active && (uncertain || confirming))message('Counts checked. Review the remaining stacks before buying.');
        confirming=false;
        if(version!==model.version || !live || uncertain){
            if(live && live.market===model.market && live.home===model.home && live.project===model.project)staleReview();
            else discardReview();
            live=model;
            version=model.version;
            uncertain=false;
            if(!pending && history.length && !lastPurchase())history=[];
        }
        options.header(!!active);
        if(active)policy=options.policy();
        draw();
    }

    const stackTemplate=one('#tc-trip-stack').content.firstElementChild;
    function line(s,canEdit){
        const row=document.importNode(stackTemplate,true);
        row.dataset.stack=s.key;
        row.dataset.state=s.done?'done':s.changed||s.skipped?'changed':'open';
        one('img',row).src=s.icon;
        const name=one('a',row);
        name.href=s.href;
        name.textContent=s.name;
        name.dataset.focus=s.key+'-name';
        name.setAttribute('aria-label',s.name+' · Open item in a new tab');
        one('.tc-trip-quality',row).textContent=s.quality;
        one('.tc-trip-caption',row).textContent=stackStatus(s);
        const [amount,price]=all('.tc-gil',row);
        amount.textContent=gil(BigInt(s.price)*BigInt(s.quantity));
        price.textContent=gil(s.price);
        price.previousElementSibling.textContent=gil(s.quantity);
        const form=one('form',row), [quantity,buy,skip]=form.children;
        if(s.done||s.changed){form.remove();return row;}
        const label=s.name+' '+s.quality;
        skip.dataset.focus=s.key+'-skip';
        skip.disabled=!!blocked();
        if(s.skipped)skip.textContent='Restore';
        skip.setAttribute('aria-label',(s.skipped?'Restore ':'Mark unavailable · ')+label);
        if(!canEdit || s.skipped){quantity.remove();buy.remove();return row;}
        quantity.max=String(s.left);
        buy.disabled=quantity.disabled=!!blocked()||!s.canBuy;
        quantity.setAttribute('aria-label','Quantity purchased for '+label);
        quantity.dataset.focus=s.key+'-quantity';
        buy.dataset.focus=s.key+'-buy';
        buy.setAttribute('aria-label',t('bought','Bought')+' · '+label);
        const draft=typed.get(s.key);
        quantity.value=draft?.left===s.left?draft.value:String(s.left);
        quantity.oninput=()=>typed.set(s.key,{left:s.left,value:quantity.value});
        return row;
    }
    detail.onsubmit=event=>{
        event.preventDefault();
        void save(event.target.closest('li').dataset.stack,one('input',event.target).valueAsNumber);
    };
    detail.onclick=event=>{
        const skip=event.target.closest('button[type=button]');
        if(!skip||blocked())return;
        const key=skip.closest('li').dataset.stack;
        staleReview();
        if(!unavailable.delete(key))unavailable.add(key);
        message(unavailable.has(key)?'This stack will be left out of the next quote.':'Stack restored.');
        draw();
    };
    function draw(){
        if(!active || !live)return;
        const focus=document.activeElement;
        const restore=panel.contains(focus)?focus.dataset.focus:null;
        const current=stops();
        const stop=current[index];
        const stacks=current.flatMap(s=>s.stacks);
        const done=stacks.filter(s=>s.done).length;
        const canEdit=editable();
        const canUndo=canEdit && !blocked() && !!lastPurchase();
        const another=stop.stacks.every(s=>s.done) && index+1<current.length;
        title.textContent=stop.world+' · Stop '+(index+1)+' of '+current.length;
        total.textContent=active.total;
        perWorld.textContent=gil(stop.stacks.reduce((sum,s)=>sum+BigInt(s.price)*BigInt(s.quantity),0n));
        perWorld.parentElement.hidden=current.length===1;
        summary.textContent=gil(done)+' of '+gil(stacks.length)+' stacks recorded'+
            (active.shortages.length?' · Partial route':done===stacks.length?' · Trip complete':'');
        meter.max=stacks.length;
        meter.value=done;
        const changed=live.market!==active.source.market || live.home!==active.source.home ||
            live.project!==active.source.project || live.rows.size!==active.source.rows.size ||
            [...active.source.rows.values()].some(row=>!matches(row,live.rows.get(row.id)) ||
                live.rows.get(row.id).acquired<row.acquired);
        const notes=[];
        if(!canEdit)notes.push('View only. Check access or changes to the list.');
        if(changed)notes.push('Your list or travel settings changed. Review a new trip for the remaining items.');
        if(changedTravel())notes.push(t('list_travel_changed','Travel settings changed. Your locked trip stays the same until you choose a replacement.'));
        if(pricesChanged)notes.push('Market activity since you locked this trip. Prices here stay fixed.');
        if(uncertain)notes.push('Check current counts before recording more purchases.');
        if(options.blocked() && !options.local)notes.push('Sync changes in the full editor before recording purchases.');
        if(drafts.length)notes.push('Review pending counts above before repricing.');
        runtime.send(panel,'notice',notes.join(' '));
        runtime.send(panel,'undoable',canUndo?'ready':canEdit?'blocked':'hidden');
        runtime.send(panel,'pending',!!pending);
        runtime.send(panel,'checkcounts',uncertain||!version);
        const reviewable=!(syncing||pending||options.blocked()||checking||drafts.length||!navigator.onLine);
        runtime.send(panel,'reviewable',reviewable);
        runtime.send(panel,'another',another);
        runtime.flush();
        if(proposal){
            const disabled=!reviewable || uncertain || !version;
            for(const {control} of proposal.controls)if(control.disabled!==disabled)control.disabled=disabled;
        }
        const submit=options.reviewButton();
        if(submit.disabled!==review.disabled)submit.disabled=review.disabled;
        if(submit.textContent!==review.textContent)submit.textContent=review.textContent;
        // A locked itinerary keeps its stop order and stack identities. A
        // network or price update can arrive between pointerdown and click.
        // Leave unchanged controls mounted, including any quantity draft.
        const newTrip=rendered?.trip!==active;
        if(newTrip){
            nav.replaceChildren(...current.map(({world},i)=>{
                const choice=button(el,world,()=>select(i));
                choice.append(el('small'));
                choice.dataset.focus='stop-'+i;
                return choice;
            }));
            missing.replaceChildren(...active.shortages.map(text=>el('li',text)));
            missing.hidden=!active.shortages.length;
        }
        current.forEach(({stacks},i)=>{
            const choice=nav.children[i];
            const count=gil(stacks.filter(s=>s.done).length)+' / '+gil(stacks.length);
            if(choice.lastChild.textContent!==count)choice.lastChild.textContent=count;
            if(i===index)choice.setAttribute('aria-current','step');
            else choice.removeAttribute('aria-current');
        });
        const disabled=!!blocked();
        if(newTrip || rendered.index!==index || rendered.canEdit!==canEdit || rendered.disabled!==disabled){
            const list=el('ul');
            list.append(...stop.stacks.map(s=>line(s,canEdit)));
            detail.replaceChildren(list);
        }else{
            const rows=detail.firstChild.children;
            stop.stacks.forEach((stack,i)=>{
                const prior=rendered.stacks[i];
                if(stack.left!==prior.left || stack.done!==prior.done || stack.changed!==prior.changed ||
                    stack.skipped!==prior.skipped || stack.earlier!==prior.earlier ||
                    stack.canBuy!==prior.canBuy || stack.pending!==prior.pending){
                    rows[i].replaceWith(line(stack,canEdit));
                }
            });
        }
        rendered={trip:active,index,canEdit,disabled,stacks:stop.stacks};
        companionFrame=companionState(active,current,index,canEdit && !blocked(),canUndo,summary.textContent,drift.textContent||status.textContent);
        companion?.updateCompanion(companionFrame);
        if(restore && !focus.isConnected){
            const matching=all('[data-focus]',panel).find(node=>node.dataset.focus===restore);
            const name=all('[data-focus]',panel).find(node=>node.dataset.focus===restore.replace(/-(?:buy|quantity|skip)$/,'-name'));
            const target=matching && !matching.disabled?matching:name||title;
            target.focus({preventScroll:true});
        }
    }
    async function open(){
        if(!companion || !active)return;
        try{
            await companion.openCompanion(companionFrame,(action,key,n)=>{
                if(!active || !live)return;
                if(action==='bought')void save(key,n);
                if(action==='undo')void save(null);
                if(action==='next' && !next.hidden)select(index+1);
            });
        }catch{if(active)message('Couldn’t open the companion. Allow pop-ups for Ultros and try again.');}
    }

    async function save(key,n){
        if(!active || !live || !editable() || blocked())return;
        const undoing=key===null;
        let row,to;
        if(undoing){
            const last=lastPurchase();
            if(!last)return;
            row=orders().get(last.row.id);
            to=last.row.acquired;
        }else{
            const stack=stops()[index].stacks.find(s=>s.key===key);
            if(!stack?.canBuy || !Number.isInteger(n) || n<1 || n>stack.left)return;
            row=orders().get(stack.row);
            to=row.acquired+n;
        }
        staleReview();
        generation++;
        const job=pending=new AbortController();
        const timer=setTimeout(()=>job.abort(),15000);
        message(undoing?'Undoing purchase…':'Recording purchase…');
        draw();
        try{
            const result=await options.purchase(row,to,live.project,job.signal);
            if(!active || pending!==job)return;
            if(!result){
                uncertain=!options.local && navigator.onLine;
                message(options.local?'Could not save. Check the latest device copy.':uncertain?'List changed. Checking your current count.':'Couldn’t save offline. Check pending counts and browser storage.');
                return;
            }
            if(result==='saved'){
                live={...live,rows:new Map(live.rows).set(row.id,{...row,acquired:to})};
                // No review may use the previous document version.
                version=null;
            }
            if(undoing)history.pop();
            else history.push({row,to});
            typed.clear();
            message((undoing?'Purchase undone.':'Purchase recorded.')+
                (result==='queued'?' '+t('device_saved','Saved on this device')+'.':'')+' '+gil(to)+' / '+gil(row.quantity)+' acquired.');
        }catch{
            if(pending!==job)return;
            uncertain=!options.local;
            message(navigator.onLine?'Save unconfirmed. Check the list before trying again.':
                'Save unconfirmed. Check your progress when you reconnect.');
        }finally{
            clearTimeout(timer);
            if(pending===job){
                pending=null;
                generation++;
                draw();
                if(uncertain || !version)refresh();
            }
        }
    }
    async function reviewTrip(selection){
        if(!active || syncing || pending || options.blocked() || checking || drafts.length || !navigator.onLine)return;
        if(uncertain || !version){
            confirming=true;
            message('Checking current counts…');
            refresh();
            return;
        }
        const request=checking=new AbortController();
        const timer=setTimeout(()=>request.abort(),20000);
        const skip=spent(receipts,live.rows,unavailable);
        const proposed=policy;
        const stale=proposal?.stale;
        message(selection && !stale?'Checking prices before switching…':'Comparing remaining stacks…');
        draw();
        try{
            const result=await options.quote(skip,version,request.signal,proposed);
            if(checking!==request || !active || blocked() || drafts.length)return;
            if(!result){
                staleReview();
                uncertain=!options.local;
                message('List changed. Check the new counts before reviewing another route.');
                refresh();
                return;
            }
            if(JSON.stringify(proposed)!==JSON.stringify(options.policy())){
                travelChanged();
                return;
            }
            const cards=all('details.tc-route',result);
            // A reviewed price, world order or listing may have changed.
            // Verify the actual physical stacks, never a card's old position.
            // Reconfirm if a different market became cheaper, even when
            // the selected stacks haven't changed. Older bundles expose
            // only the rendered options, so compare all of those together.
            const book=result.dataset?.book || cards.map(card=>route(card,live,helpers));
            const signature=card=>JSON.stringify([proposed,book,route(card,live,helpers)]);
            if(selection && !stale){
                const chosen=cards.find(card=>signature(card)===selection);
                if(chosen){activate(chosen);return;}
            }
            const heading=el('h2','Replacement routes');
            heading.tabIndex=-1;
            const explanation=el('p','Current trip stays locked until you choose a replacement. Recorded and unavailable stacks are excluded.','tc-dim');
            explanation.setAttribute('role','status');
            const nextProposal={explanation,controls:[],stale:false};
            const keep=button(el,'Keep current trip',()=>{
                if(proposal!==nextProposal)return;
                discardReview();
                message('Current trip kept.');
                draw();
                review.focus();
            });
            for(const card of cards){
                const control=one('[data-lock-trip]',card);
                control.textContent='Use this route';
                control.setAttribute('aria-label','Use this route via '+one('.tc-trip-label strong',card).textContent);
                const choice=signature(card);
                control.onclick=()=>proposal===nextProposal && reviewTrip(choice);
                const caption=one('.tc-lock-controls span',card);
                caption.textContent='Replace locked trip';
                nextProposal.controls.push({control,caption});
                one('.tc-lock-controls',card).hidden=false;
            }
            proposal=nextProposal;
            delete preview.dataset.stale;
            preview.replaceChildren(heading,explanation,keep,result);
            preview.hidden=false;
            message(stale?t('list_travel_review_updated','This proposal changed. Review the updated route before applying it.'):
                selection?'Prices or stacks changed. Review the updated options.':'Compare the new prices below.');
            heading.focus();
        }catch{
            if(checking===request)message('Couldn’t refresh prices. Your locked trip is unchanged.');
        }finally{
            clearTimeout(timer);
            if(checking===request)checking=null;
            draw();
        }
    }
    room.addEventListener('click',event=>{
        const choice=event.target.closest('[data-lock-trip]');
        if(!active && choice && live && !options.blocked())activate(choice.closest('details'));
    });
    const {signal}=helpers;
    const leave=()=>{discardReview();companion?.closeCompanion();};
    addEventListener('offline',()=>{staleReview();draw();},{signal});
    addEventListener('online',()=>{if(active){refresh();draw();}},{signal});
    addEventListener('pagehide',leave,{signal});
    signal?.addEventListener('abort',leave,{once:true});
    adoptCounts();
    return {
        update:adoptCounts,draw,close,travelChanged,review:()=>reviewTrip(),
        progress(next,busy){
            drafts=next;
            syncing=busy;
            if(drafts.length)staleReview();
            draw();
        },
        get generation(){return generation;},
        get active(){return !!active;},
        get saving(){return !!pending;},
        checkFailed(){
            if(active)message('Couldn’t confirm the latest counts. Try again or reload the list.');
        },
        pricesChanged(){
            if(!active)return;
            pricesChanged=true;
            options.header(true);
            draw();
        }
    };
}
