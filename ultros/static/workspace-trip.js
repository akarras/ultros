// Only Compare trips loads this module. A tab keeps its own itinerary.
// Account trips are priced on the server, local ones by a device worker.
const sameOrder=(a,b)=>a && b && a.id===b.id && a.item_id===b.item_id && a.hq===b.hq;
const matches=(a,b)=>sameOrder(a,b) && a.quantity===b.quantity;
const gil=value=>value.toLocaleString('en-US');

// A stack can exceed the remaining need. Charge for the entire stack but
// never record more than the list quantity. Keep listing ids as strings.
export function itinerary(orders,stops){
    const offsets=new Map(), seen=new Set();
    return stops.map(stop=>({...stop,stacks:stop.stacks.map(stack=>{
        const order=orders.get(stack.row);
        if(!order || seen.has(stack.key) || !/^-?\d+$/.test(stack.key) ||
            !Number.isSafeInteger(stack.quantity) || stack.quantity<1 ||
            !Number.isSafeInteger(stack.price) || stack.price<1)throw Error('Invalid stack');
        seen.add(stack.key);
        const start=offsets.get(order.id)??order.acquired;
        const end=Math.min(start+stack.quantity,order.quantity);
        if(end<=start)throw Error('Unexpected stack');
        offsets.set(order.id,end);
        return {...stack,order,start,end};
    })}));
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
    return {
        source,stops:itinerary(source.rows,stops),
        total:one('.tc-route-totals strong',card).textContent,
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
            description:s.quality+' · '+stackStatus(s)+' · '+gil(BigInt(s.price)*BigInt(s.quantity))+' gil'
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

// An account trip uses exact, viewer-bound snapshots. The device editor
// supplies an IndexedDB-backed adapter and never calls these endpoints.
export function enableTrips(helpers,viewer,listId,queued){
    const {one,all,pendingLocalEdits}=helpers;
    const room=one('#tc-list-room');
    const meta=()=>one('#tc-list-watch',room)?.dataset;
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
            if(!locked)return;
            room.dispatchEvent(new Event('ultros:trip-locked'));
            one('#tc-route-results',room)?.remove();
            one('#tc-shopping h1',room).textContent='Shopping trip';
            one('#tc-shopping .tc-trip',room).hidden=true;
            one('#tc-quote-change',room).hidden=true;
            one('[data-refresh-trip]',room).hidden=true;
        },
        purchase(row,to,project,signal){
            const body={id:row.id,list_id:Number(listId),item_id:row.item_id,hq:row.hq,quantity:row.quantity,acquired:to};
            return queued.purchase(body,row.acquired,project,signal);
        },
        refresh(){
            if(room.dispatchEvent(new Event('ultros:list-refresh',{cancelable:true})) &&
                !document.hidden && navigator.onLine)session.checkFailed();
        },
        async quote(skip,version,signal){
            const url='/market-beta/list/'+listId+'/trip?mode=routes'+one('#tc-shopping',room).dataset.trip;
            const res=await fetch(url,{
                method:'POST',redirect:'error',cache:'no-store',signal,
                headers:{'Content-Type':'application/json','X-Ultros-Viewer':viewer,'X-Ultros-List-Version':version},
                body:JSON.stringify(skip)
            });
            if(signal.aborted)return;
            if([401,403,404].includes(res.status)){
                room.dispatchEvent(new Event('ultros:trip-revoked'));
                if(meta()){room.replaceChildren();room.dispatchEvent(new Event('ultros:list-access'));location.reload();}
                return;
            }
            if(res.status===409)return null;
            if(!res.ok || !res.headers.get('content-type')?.startsWith('text/plain'))throw Error();
            const template=document.createElement('template');
            template.innerHTML=await res.text();
            const result=template.content.firstElementChild;
            if(template.content.childElementCount!==1 || !result?.matches('#tc-route-results,.tc-note') ||
                one('iframe,script,form',result))throw Error();
            return result;
        }
    };
    const session=mountTrip(helpers,options);
    room.addEventListener('ultros:list-access',session.update);
    addEventListener('storage',event=>{
        if(!event.key || event.key.startsWith('ultros.listdoc.'))session.draw();
    });
    queued.watchTrip(session.progress,options.read);
    return session;
}

// A selected itinerary is one snapshot, independent of the changing list.
// Both editors supply row counts, guarded writes and their own price source.
export function mountTrip(helpers,options){
    const {one,all,el,link,revision}=helpers;
    const {room,refresh}=options;
    const panel=el('section','','tc-project tc-active-trip');
    panel.id='tc-active-trip';
    panel.hidden=true;
    panel.setAttribute('aria-label','Locked shopping trip');
    room.after(panel);
    const header=el('div','','tc-title');
    const title=el('h2');
    title.tabIndex=-1;
    const total=el('strong','','tc-gil');
    const perWorld=el('strong','','tc-gil');
    const totals=el('div','','tc-trip-totals');
    const whole=el('span','Locked total');
    const here=el('span','This stop');
    whole.append(total);
    here.append(perWorld);
    totals.append(whole,here);
    header.append(title,totals);
    const summary=el('p','','tc-dim');
    const meter=el('progress');
    meter.setAttribute('aria-label','Stacks recorded');
    const nav=el('nav','','tc-trip-nav');
    nav.setAttribute('aria-label','Trip stops');
    const status=el('p','','tc-trip-status');
    status.setAttribute('role','status');
    const drift=el('p','','tc-note');
    const tools=el('div','','tc-trip-actions');
    const undo=button(el,'Undo purchase',()=>save(null));
    const pop=button(el,'Open companion',open);
    const review=button(el,'Review new prices',()=>reviewTrip());
    const end=button(el,'End trip',()=>{
        if(pending)return;
        close();
        if(options.end)options.end();
        else location.reload();
    });
    tools.append(undo,pop,review,end);
    const detail=el('div','','tc-trip-lines');
    const next=button(el,'Next world',()=>select(index+1),'tc-button');
    const missing=el('ul','','tc-trip-missing');
    const preview=el('section','','tc-trip-preview');
    preview.hidden=true;
    preview.setAttribute('aria-label','Review replacement routes');
    panel.append(header,summary,meter,nav,drift,tools,status,detail,next,missing,preview);
    const unavailable=new Set(), receipts=new Map();
    const typed=new Map();
    let live,active,rendered,index=0,version,drafts=[],syncing=false,history=[],generation=0;
    let pending,checking,companion,companionFrame,uncertain=false,confirming=false,pricesChanged=false;
    const blocked=()=>syncing || pending || uncertain || options.blocked();
    const editable=()=>options.editable() && live.project===active.source.project;
    const orders=()=>withDrafts(live.rows,drafts,live.project,!navigator.onLine);
    const stops=()=>progress(active.stops,orders(),unavailable);
    const message=text=>{status.textContent=text;};
    function discardReview(){
        checking?.abort();
        checking=null;
        preview.hidden=true;
        preview.replaceChildren();
    }
    function close(){
        pending?.abort();
        pending=null;
        discardReview();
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
        title.textContent=total.textContent=perWorld.textContent=summary.textContent=drift.textContent=status.textContent='';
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
        message(options.local?'Locked in this tab. Purchases save on this device.':'Locked in this tab. Purchases update the list.');
        select(0);
        if(!companion)import('./list-companion.mjs'+revision).then(api=>{
            companion=api;
            pop.disabled=false;
        }).catch(()=>{pop.hidden=true;});
    }
    pop.disabled=true;
    function adoptCounts(){
        const model=options.read();
        if(!model){close();live=null;return;}
        if(active && (uncertain || confirming))message('Counts checked. Review the remaining stacks before buying.');
        confirming=false;
        if(version!==model.version || !live || uncertain){
            discardReview();
            live=model;
            version=model.version;
            uncertain=false;
            if(!pending && history.length && !lastPurchase())history=[];
        }
        options.header(!!active);
        draw();
    }

    function line(s,canEdit){
        const row=el('li','','tc-trip-line');
        row.dataset.stack=s.key;
        row.dataset.state=s.done?'done':s.changed||s.skipped?'changed':'open';
        const identity=el('div','','tc-trip-identity');
        const img=el('img');
        img.alt='';
        img.src=s.icon;
        img.loading='lazy';
        const name=link(s.href,s.name);
        name.target='_blank';
        name.rel='noopener';
        name.dataset.focus=s.key+'-name';
        name.setAttribute('aria-label',s.name+' · Open item in a new tab');
        const quality=el('span',s.quality,'tc-trip-quality');
        const info=el('div');
        const caption=el('span',stackStatus(s),'tc-trip-caption');
        info.append(name,quality,caption);
        identity.append(img,info);
        const prices=el('div','','tc-trip-cost');
        const amount=el('strong',gil(BigInt(s.price)*BigInt(s.quantity)),'tc-gil');
        const price=el('span',gil(s.quantity)+' × ','tc-dim');
        price.append(el('span',gil(s.price),'tc-gil'));
        prices.append(amount,price);
        row.append(identity,prices);
        if(!s.done && !s.changed){
            const actions=el('form','','tc-trip-order');
            const skip=button(el,s.skipped?'Restore':'Unavailable',()=>{
                if(blocked())return;
                discardReview();
                if(!unavailable.delete(s.key))unavailable.add(s.key);
                message(unavailable.has(s.key)?'This stack will be left out of the next quote.':'Stack restored.');
                draw();
            });
            skip.dataset.focus=s.key+'-skip';
            skip.disabled=!!blocked();
            skip.setAttribute('aria-label',(s.skipped?'Restore ':'Mark unavailable · ')+s.name+' '+s.quality);
            if(canEdit && !s.skipped){
                const quantity=el('input');
                quantity.type='number';
                quantity.inputMode='numeric';
                quantity.min='1';
                quantity.max=String(s.left);
                quantity.required=true;
                quantity.disabled=!!blocked()||!s.canBuy;
                quantity.setAttribute('aria-label','Quantity purchased for '+s.name+' '+s.quality);
                quantity.dataset.focus=s.key+'-quantity';
                const draft=typed.get(s.key);
                quantity.value=draft?.left===s.left?draft.value:String(s.left);
                quantity.oninput=()=>typed.set(s.key,{left:s.left,value:quantity.value});
                const buy=el('button','Bought','tc-button');
                buy.type='submit';
                buy.dataset.focus=s.key+'-buy';
                buy.setAttribute('aria-label','Bought · '+s.name+' '+s.quality);
                buy.disabled=quantity.disabled;
                actions.append(quantity,buy);
                actions.onsubmit=event=>{
                    event.preventDefault();
                    void save(s.key,quantity.valueAsNumber);
                };
            }
            actions.append(skip);
            row.append(actions);
        }
        return row;
    }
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
        here.hidden=current.length===1;
        summary.textContent=done+' of '+stacks.length+' stacks recorded'+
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
        if(pricesChanged)notes.push('Market activity since you locked this trip. Prices here stay fixed.');
        if(uncertain)notes.push('Check current counts before recording more purchases.');
        if(options.blocked() && !options.local)notes.push('Sync changes in the full editor before recording purchases.');
        if(drafts.length)notes.push('Review pending counts above before repricing.');
        drift.textContent=notes.join(' ');
        drift.hidden=!notes.length;
        undo.hidden=!canEdit;
        undo.disabled=!canUndo;
        end.disabled=!!pending;
        review.textContent=uncertain || !version?'Check counts':'Review new prices';
        review.disabled=!!(syncing || pending || options.blocked() || checking || drafts.length || !navigator.onLine);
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
            const count=stacks.filter(s=>s.done).length+' / '+stacks.length;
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
        next.hidden=!another;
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
        discardReview();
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
                (result==='queued'?' Saved on this device.':'')+' '+gil(to)+' / '+gil(row.quantity)+' acquired.');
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
        message(selection?'Checking prices before switching…':'Comparing remaining stacks…');
        draw();
        try{
            const result=await options.quote(skip,version,request.signal);
            if(checking!==request || !active || blocked() || drafts.length)return;
            if(!result){
                discardReview();
                uncertain=!options.local;
                message('List changed. Check the new counts before reviewing another route.');
                refresh();
                return;
            }
            const cards=all('details.tc-route',result);
            // A reviewed price, world order or listing may have changed.
            // Verify the actual physical stacks, never a card's old position.
            if(selection){
                const chosen=cards.find(card=>JSON.stringify(route(card,live,helpers))===selection);
                if(chosen){activate(chosen);return;}
            }
            const heading=el('h2','Replacement routes');
            heading.tabIndex=-1;
            const explanation=el('p','Current trip stays locked until you choose a replacement. Recorded and unavailable stacks are excluded.','tc-dim');
            const keep=button(el,'Keep current trip',()=>{
                discardReview();
                message('Current trip kept.');
                review.focus();
            });
            for(const card of cards){
                const control=one('[data-lock-trip]',card);
                control.textContent='Use this route';
                control.setAttribute('aria-label','Use this route via '+one('.tc-trip-label strong',card).textContent);
                const signature=JSON.stringify(route(card,live,helpers));
                control.onclick=()=>reviewTrip(signature);
                one('.tc-lock-controls span',card).textContent='Replace locked trip';
                one('.tc-lock-controls',card).hidden=false;
            }
            preview.replaceChildren(heading,explanation,keep,result);
            preview.hidden=false;
            message(selection?'Prices or stacks changed. Review the updated options.':'Compare the new prices below.');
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
    addEventListener('offline',()=>{discardReview();draw();});
    addEventListener('online',()=>{if(active){refresh();draw();}});
    addEventListener('pagehide',()=>{discardReview();companion?.closeCompanion();});
    adoptCounts();
    return {
        update:adoptCounts,draw,close,
        progress(next,busy){
            drafts=next;
            syncing=busy;
            if(drafts.length)discardReview();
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
