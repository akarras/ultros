// Pending shopping counts are separate from the full editor's CRDT. A
// record represents an absolute acquired count, never an increment. No
// title, item name, price, credentials or server HTML is persisted.
const root='ultros.shopping-progress.v1.';
const number=n=>Number.isInteger(n) && n>=0 && n<=2147483647;
const id=n=>number(n) && n>0;
const states=['queued','check','changed','locked'];
const prefix=(viewer,list)=>root+viewer+'.'+(list?list+'.':'');

// Validate the *owner* as a decimal string. Discord ids must never pass
// through Number, including when checking keys written by another tab.
export function parseDraft(key,raw,viewer) {
    if (!/^[1-9]\d{0,19}$/.test(viewer) || !key.startsWith(prefix(viewer))) return null;
    const [list,row,nonce,extra]=key.slice(prefix(viewer).length).split('.');
    if(extra!==undefined || !/^[a-f0-9]{32}$/.test(nonce||''))return null;
    try {
        const {state,expected,body,project=false}=JSON.parse(raw);
        if(typeof project!=='boolean')return null;
        const {id:rowId,list_id,item_id,hq,acquired,quantity}=body;
        if(!states.includes(state) || !id(rowId) || String(rowId)!==row ||
            !id(list_id) || String(list_id)!==list || !id(item_id) ||
            ![null,true,false].includes(hq) || !id(quantity) || !number(expected) ||
            !number(acquired) || expected>quantity || acquired>quantity || expected===acquired)return null;
        return {key,raw,state,expected,project,body:{id:rowId,list_id,item_id,hq,quantity,acquired}};
    } catch { return null; }
}

export function decision(draft,entry,row) {
    const b=draft.body;
    if(entry?.list?.id!==b.list_id || !['Write','Owner'].includes(entry.permission)) return 'locked';
    if(!row || row.id!==b.id || row.list_id!==b.list_id || row.item_id!==b.item_id ||
        row.hq!==b.hq || (row.quantity??1)!==b.quantity)return 'changed';
    const current=row.acquired??0;
    if(current===b.acquired)return 'saved';
    if(current!==draft.expected || draft.state==='changed')return 'changed';
    // Neither an unconfirmed write nor a previously revoked grant can cause
    // automatic replay. The player has to retry after checking the list.
    return draft.state==='queued'?'ready':'check';
}

function records(viewer,list) {
    const start=prefix(viewer,list);
    return Object.keys(localStorage).filter(k=>k.startsWith(start))
        .map(key=>parseDraft(key,localStorage.getItem(key),viewer)).filter(Boolean);
}

function writeProgress(viewer,body,expected,project,signal) {
    const kind=project?'project_only':'shopping_only';
    return fetch('/api/v1/list/item/edit?viewer='+encodeURIComponent(viewer)+'&'+kind+'=true&expected_acquired='+expected,{
        method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(body),
        signal,cache:'no-store',redirect:'error'
    });
}
function replace(draft,state,acquired=draft.body.acquired,expected=draft.expected) {
    if(localStorage.getItem(draft.key)!==draft.raw)return false;
    if(!state) localStorage.removeItem(draft.key);
    else if(draft.state!==state || draft.body.acquired!==acquired || draft.expected!==expected) {
        const body={...draft.body,acquired};
        const raw=JSON.stringify({state,body,expected,project:draft.project});
        localStorage.setItem(draft.key,raw);
        draft.expected=expected;
        draft.body=body;
        draft.raw=raw;
        draft.state=state;
    }
    return true;
}

function button(el,text,action) {
    const b=el('button',text,'tc-view-button');
    b.type='button';
    b.addEventListener('click',action);
    return b;
}

export function progressDirectory({one,el,link},viewer) {
    const directory=one('#tc-accounts');
    if(!directory)return;
    const banner=el('div','','tc-note tc-progress-directory');
    directory.after(banner);
    function update(){
        banner.replaceChildren();
        banner.hidden=true;
        let drafts;
        try { drafts=records(viewer); } catch { return; }
        if (!drafts.length) return;
        banner.hidden=false;
        banner.append(el('strong','Progress saved on this device'));
        for(const list of new Set(drafts.map(d=>d.body.list_id))){
            const title=one('.tc-directory-rows a[href="/list/'+list+'"]')?.textContent;
            const rows=drafts.filter(d=>d.body.list_id===list);
            const line=el('div');
            line.append(link('/list/'+list+'#tc-pending-progress',(title||'List #'+list)+' · '+rows.length+' to review'));
            const discard=button(el,'Discard',()=>{
                if(!confirm('Remove '+rows.length+' saved change(s) for this list from this device?'))return;
                try { rows.forEach(d=>replace(d)); update(); }
                catch {discard.textContent='Could not discard';}
            });
            line.append(discard);
            banner.append(line);
        }
    }
    addEventListener('storage',e=>{if(!e.key||e.key.startsWith(prefix(viewer)))update();});
    addEventListener('pageshow',update);
    update();
}

export function enableProgress({one,all,el,link,pendingLocalEdits},viewer,listId){
    const room=one('#tc-list-room');
    const banner=el('section','','tc-pending-progress');
    banner.id='tc-pending-progress';
    banner.tabIndex=-1;
    banner.setAttribute('aria-label','Shopping progress on this device');
    const notice=el('p');
    notice.setAttribute('role','status');
    const actions=el('div');
    const entries=el('ul');
    banner.append(notice,actions,entries);
    room.before(banner);
    const scope=prefix(viewer,listId);
    const meta=()=>one('#tc-list-watch',room)?.dataset;
    const trip=()=>one('#tc-shopping',room)?.dataset.trip||'';
    const editable=()=>meta()?.editable==='true';
    const canWrite=()=>editable() && !pendingLocalEdits()(listId);
    let syncing=false, failure='', controller, stale=false, refreshing=false, reviewRow, tripListener, tripSnapshot;
    banner.addEventListener('focusin',event=>{
        // While a write is pending the disabled action gives focus to the
        // banner itself. Keep the row until the reviewer picks a new action.
        if(event.target!==banner)reviewRow=event.target.closest('li')?.dataset.row;
    });
    function refresh(){
        // A live viewer cancels this event when it can reprice the page.
        // Paused pages and browsers without sockets still need a way back.
        stale=room.dispatchEvent(new Event('ultros:list-refresh',{cancelable:true}));
        refreshing=!stale;
    }
    function confirm(form,body){
        const input=one('input[type=number]',form);
        const prior=input.value;
        // Keep any newer keystrokes that arrived while the POST was in flight.
        input.defaultValue=String(body.acquired);
        input.value=prior;
        input.dataset.confirmed='true';
        input.dispatchEvent(new Event('input',{bubbles:true}));
        const output=one('output',form);
        output.textContent=prior===input.defaultValue?'Saved':'Saved '+body.acquired+'. New count unsaved.';
        failure='';
        refresh();
    }
    // The choice is an absolute count, never an inferred delta. Only
    // offer it when the confirmed row is still the same shopping need.
    function confirmedCount(form,{body,project},snapshot){
        // A locked trip has no shopping form. Use only its most recent
        // authorized server snapshot, never the optimistic/offline count.
        if(!form){
            const row=snapshot?.rows.get(body.id);
            if(row && snapshot.project===project && row.item_id===body.item_id && row.hq===body.hq &&
                row.quantity===body.quantity && number(row.acquired) && row.acquired<=body.quantity)return row.acquired;
            return;
        }
        if(project!==form.classList.contains('tc-doc-progress') || Number(form.dataset.item)!==body.item_id ||
            form.dataset.quality!==(body.hq===null?'':body.hq?'HQ':'NQ'))return;
        const input=one('input[type=number]',form);
        const count=Number(input.defaultValue);
        if(Number(input.max)===body.quantity && number(count) && count<=body.quantity)return count;
    }
    function render(){
        let drafts;
        try{drafts=records(viewer,listId);}catch{ drafts=[]; }
        tripListener?.(drafts,syncing);
        const offline=!navigator.onLine;
        const visible=!!meta();
        const editorPending=pendingLocalEdits()(listId);
        const writable=editable() && !editorPending;
        const disabled=syncing||!writable;
        const pending=new Map();
        const duplicates=new Set();
        for(const draft of drafts){
            if(pending.has(draft.body.id))duplicates.add(draft.body.id);
            pending.set(draft.body.id,draft);
        }
        const titles=new Map();
        const forms=new Map();
        for(const form of all('form.tc-progress,form.tc-doc-progress[data-row]',room)){
            const row=Number(form.dataset.row);
            const input=one('input[type=number]',form), submit=one('button',form), output=one('output',form);
            forms.set(row,form);
            titles.set(row,input.getAttribute('aria-label')?.replace(/^Acquired /,''));
            if(form.dataset.sending)continue;
            const label=offline?'Save offline':'Save';
            if(submit.textContent!==label){
                submit.textContent=label;
                submit.setAttribute('aria-label',label+' progress for '+titles.get(row));
            }
            if(pending.has(row)){
                form.dataset.queued='true';
                submit.disabled=true;
                input.readOnly=true;
                const {body,state}=pending.get(row);
                const text=body.acquired+' / '+body.quantity+
                    (state==='queued'?' · Saved here':' · Review');
                if(output.firstElementChild?.matches('a') && output.textContent===text)continue;
                const badge=link('#tc-pending-progress',text);
                badge.setAttribute('aria-label',titles.get(row)+' · '+badge.textContent+' · Review pending progress');
                output.replaceChildren(badge);
            }else if(form.dataset.queued){
                delete form.dataset.queued;
                submit.disabled=false;
                input.readOnly=false;
                output.replaceChildren();
            }
        }
        const focus=document.activeElement;
        const reviewing=banner.contains(focus);
        const returnFocus=reviewing && focus.matches(':focus-visible');
        banner.hidden=!visible || !(drafts.length || (offline && editable()) || failure || stale);
        if(banner.hidden){
            // The last Keep/Set action takes the panel out of the tab order.
            // Rejoin that item at its name, never an adjacent Save button.
            if(returnFocus){
                const item=forms.get(Number(reviewRow))?.closest('tr')?.querySelector('th a[href]');
                (item||one('#tc-active-trip:not([hidden]) h2')||one('.tc-to-items,.tc-tabs a[aria-current=true]',room)||one('.tc-list-live button'))?.focus();
            }
            reviewRow=undefined;
            notice.textContent='';
            entries.replaceChildren();
            actions.replaceChildren();
            return;
        }
        const waiting=drafts.length+' pending on this device. ';
        notice.textContent=failure || (syncing?'Checking current access and progress…':
            !drafts.length?(offline?'Offline. Save progress here to sync when you reconnect.':'Totals may be out of date.'):
            waiting+(!editable()?'Editing is unavailable.':editorPending?
                'Sync the full editor first.':offline?'Totals show confirmed counts.':
                'Review any changes before retrying.'));
        const focused=reviewing && focus!==banner;
        const focusRow=focus?.closest('li')?.dataset.change;
        entries.replaceChildren();
        actions.replaceChildren();
        if(stale && !offline)actions.append(link(location.href,'Reload current totals'));
        if(!offline && !disabled && drafts.some(d=>d.state!=='changed')){
            actions.append(button(el,'Check and sync',()=>sync(true)));
        }
        const snapshot=drafts.length && !offline && !refreshing && !stale && writable ? tripSnapshot?.() : undefined;
        for(const draft of drafts){
            const b=draft.body;
            const li=el('li');
            li.dataset.change=draft.key.slice(scope.length);
            li.dataset.row=String(b.id);
            li.setAttribute('aria-live','polite');
            const title=titles.get(b.id)||'Item #'+b.item_id;
            const quality=b.hq===null?'':b.hq?' HQ':' NQ';
            const current=draft.state==='changed' && !offline && !stale && !refreshing && writable &&
                !duplicates.has(b.id) ?
                confirmedCount(forms.get(b.id),draft,snapshot) : undefined;
            const reason={changed:current===undefined?'List changed. Review the row before entering a new count.':
                    'List changed. '+current+' / '+b.quantity+' confirmed.',
                locked:'Check access before retrying.',check:'Save unconfirmed. Check before retrying.',queued:'Waiting to sync.'};
            li.append(el('span',title+quality+' · '+draft.expected+' → '+b.acquired+' / '+b.quantity),
                el('small',reason[draft.state]));
            const discard=button(el,current===undefined?'Discard':'Keep '+current,()=>{
                try{replace(draft);failure='';render();}
                catch{failure='Could not remove the saved change.';render();}
            });
            discard.disabled=syncing;
            discard.setAttribute('aria-label',current===undefined?'Discard saved progress for '+title+quality:
                'Keep '+current+' for '+title+quality+' and discard the saved count');
            discard.dataset.discard='';
            const controls=el('div','','tc-queue-actions');
            // A completed purchase can move to another page or disappear
            // from Still needed. Ask the server for just this authorized row.
            if(current===undefined && !offline && !disabled && !forms.has(b.id) &&
                one('#tc-shopping',room)?.dataset.review!==String(b.id)){
                const review=link('/list/'+listId+'?review='+b.id+trip()+'#tc-pending-progress','Review row');
                review.className='tc-view-button';
                review.setAttribute('aria-label','Review shopping row for '+title+quality);
                controls.append(review);
            }
            if(current!==undefined && current!==b.acquired){
                const apply=button(el,'Set to '+b.acquired,()=>{
                    void sync(true,{key:draft.key,raw:draft.raw,current});
                });
                apply.dataset.resolve='';
                apply.disabled=syncing;
                apply.setAttribute('aria-label','Set to '+b.acquired+' for '+title+quality+' instead of '+current);
                controls.append(apply);
            }
            if(offline && !disabled && draft.state==='queued'){
                // Several purchases can arrive before reconnect. Each tap
                // keeps the original expected count for the eventual check.
                for(const delta of [-1,1]){
                    const amount=b.acquired+delta;
                    const step=button(el,delta<0?'−':'+',()=>{
                        if(navigator.onLine || !canWrite() || syncing)return;
                        try{
                            replace(draft,amount===draft.expected?null:'queued',amount);
                            failure='';
                        }catch{
                            failure='Could not change the saved count.';
                        }
                        render();
                    });
                    step.dataset.step=String(delta);
                    step.disabled=amount<0 || amount>b.quantity;
                    step.setAttribute('aria-label',(delta<0?'Decrease':'Increase')+' saved count for '+title+quality);
                    controls.append(step);
                }
            }
            controls.append(discard);
            li.append(controls);
            entries.append(li);
        }
        if(editorPending) actions.append(link('/list/'+listId+'?full=1'+trip(),'Open full editor'));
        if(focused){
            // Preserve the same action across count and socket updates.
            // Do not move the next keypress onto a different saved change.
            const area=focusRow?Array.from(entries.children).find(li=>li.dataset.change===focusRow):actions;
            const match=area && all('button:enabled,a',area).find(n=>
                n.getAttribute('aria-label')===focus.getAttribute('aria-label') && n.textContent===focus.textContent);
            (match||banner).focus({preventScroll:true});
        }
    }

    function newDraft(body,state,expected,project){
        const bytes=crypto.getRandomValues(new Uint8Array(16));
        const nonce=Array.from(bytes,b=>b.toString(16).padStart(2,'0')).join('');
        const key=scope+body.id+'.'+nonce;
        const raw=JSON.stringify({state,body,expected,project});
        const draft=parseDraft(key,raw,viewer);
        if(!draft || !canWrite())return false;
        localStorage.setItem(key,raw);
        if(localStorage.getItem(key)!==raw)throw new Error();
        return true;
    }

    // Multiple physical stacks can fill one row offline. Keep one absolute
    // result against the original count and never replace another tab's
    // changed, revoked or unconfirmed draft.
    function queueTrip(body,expected,project){
        if(navigator.onLine || syncing || !canWrite())return false;
        const drafts=records(viewer,listId).filter(d=>d.body.id===body.id);
        if(!drafts.length){
            if(!newDraft(body,'queued',expected,project))return false;
        }else{
            const [draft]=drafts;
            const prior=draft.body;
            if(drafts.length!==1 || draft.state!=='queued' || draft.project!==project ||
                prior.acquired!==expected || prior.item_id!==body.item_id || prior.hq!==body.hq ||
                prior.quantity!==body.quantity || !number(body.acquired) || body.acquired>body.quantity ||
                !replace(draft,body.acquired===draft.expected?null:'queued',body.acquired))return false;
        }
        render();
        return true;
    }
    function keep(form,body,state){
        const input=one('input[type=number]',form);
        const output=one('output',form);
        if(input.valueAsNumber!==body.acquired){
            output.textContent='Count changed. Save the new value instead.';
            return;
        }
        try{
            if(records(viewer,listId).some(d=>d.body.id===body.id)){
                render();
                return;
            }
            // Distinct keys mean simultaneous tabs cannot erase one another.
            if(!newDraft(body,state,Number(input.defaultValue),form.classList.contains('tc-doc-progress'))){
                output.textContent='Check the list and enter a different count.';
                return;
            }
            if(input.value===String(body.acquired)){
                input.value=input.defaultValue;
                input.dispatchEvent(new Event('input',{bubbles:true}));
            }
            failure='';
            render();
            if(navigator.onLine && state==='queued')void sync(false);
        }catch{
            output.textContent='Not saved. Browser storage is unavailable. Keep this tab open and retry.';
        }
    }

    async function reconcile(manual,signal,choice){
        const drafts=records(viewer,listId);
        if(!drafts.length||signal.aborted||!canWrite())return;
        const query='?viewer='+encodeURIComponent(viewer);
        const get=await fetch('/api/v1/list/'+listId+query,{cache:'no-store',redirect:'error',signal});
        if([401,403,404,409].includes(get.status)){
            for(const draft of drafts) if(draft.state!=='changed')replace(draft,'locked');
            failure='Account or list access changed. Saved counts were not sent.';
            refresh();
            return;
        }
        if(!get.ok)throw new Error();
        const [entry,rows]=await get.json();
        const byId=new Map(rows.map(row=>[row.id,row]));
        let needsRefresh=false;
        for (const draft of drafts){
            if(signal.aborted || !navigator.onLine || !canWrite())break;
            // A single conflict action must not send another row, or a
            // newer draft from another tab. Read again before the guarded
            // write in case the server changed since the choice was shown.
            if(choice && (draft.key!==choice.key || draft.raw!==choice.raw || draft.state!=='changed'))continue;
            const {body}=draft;
            const expected=choice?choice.current:draft.expected;
            const candidate=choice?{...draft,expected,state:'check'}:draft;
            const action=decision(candidate,entry,byId.get(body.id));
            if(action==='saved'){
                replace(draft);
                needsRefresh=true;
                continue;
            }
            if(action==='changed' || action==='locked' ||
                drafts.some(other=>other.body.id===body.id && other.body.acquired!==body.acquired)) {
                const next=action==='locked' && draft.state!=='changed'?'locked':'changed';
                needsRefresh ||= !!choice || draft.state!==next;
                replace(draft,next);
                continue;
            }
            if(action==='check' && !manual)continue;
            // Before any write, mark it unconfirmed. A timeout, navigation or
            // power loss can only lead to a read, never a blind second write.
            if(!replace(draft,'check',body.acquired,expected))continue;
            const result=await writeProgress(viewer,body,expected,draft.project,signal);
            if (result.ok && await result.json()===null) replace(draft);
            else if([400,409,422].includes(result.status))replace(draft,'changed');
            else if([401,403,404].includes(result.status)){
                replace(draft,'locked');
                refresh();
                break;
            } else throw new Error();
            needsRefresh=true;
        }
        if(needsRefresh)refresh();
    }

    async function sync(manual=false,choice){
        if(syncing || !navigator.onLine || document.hidden || !canWrite())return;
        try {if(!records(viewer,listId).length)return;}catch{return;}
        syncing=true;
        failure='';
        render();
        controller=new AbortController();
        const signal=controller.signal;
        const timeout=setTimeout(()=>controller.abort(),30000);
        try{
            const reconcileHere=()=>reconcile(manual,signal,choice);
            if(navigator.locks?.request)await navigator.locks.request(scope,{signal},reconcileHere);
            else await reconcileHere();
        }catch{
            if(navigator.onLine && editable())failure='Could not confirm saved progress. Retry when connected.';
            refresh();
        }finally{
            clearTimeout(timeout);
            controller=undefined;
            syncing=false;
            render();
        }
    }
    // A device list is a separate, explicit snapshot. The normal offline
    // count queue never loads a document codec or writes a duplicate list.
    function attachCopy(){
        const open=one('#tc-copy-start',room), dialog=one('#tc-copy',room);
        if(!open || !dialog?.showModal)return;
        const save=one('[data-create]',dialog), cancel=one('[data-cancel]',dialog);
        const status=one('[role=status]',dialog);
        let pending;
        function obstacle(){
            if(!navigator.onLine)return 'Reconnect to save a separate copy.';
            if(meta()?.access!=='Owner' || !canWrite())return 'Check access and sync the full editor first.';
            if(syncing || records(viewer,listId).length || one('.tc-progress[data-sending]',room) ||
                all('form.tc-progress input, .tc-doc-progress input[type=number], .tc-manual input[type=number]',room)
                    .some(input=>input.value!==input.defaultValue)){
                return 'Save or review pending counts before making a copy.';
            }
        }
        open.hidden=false;
        open.onclick=()=>{
            try {status.textContent=obstacle()||'';}
            catch {status.textContent='Browser storage is unavailable.';}
            dialog.showModal();
        };
        cancel.onclick=()=>dialog.close();
        dialog.onclose=()=>pending?.abort();
        dialog.oncancel=event=>{if(cancel.disabled)event.preventDefault();};
        save.onclick=async()=>{
            if(pending)return;
            save.disabled=true;
            const task=pending=new AbortController();
            const timer=setTimeout(()=>task.abort(),30000);
            try{
                const message=obstacle();
                if(message){status.textContent=message;return;}
                status.textContent='Checking the latest shopping list…';
                const {copyShopping}=await import(one('.tc-tools').dataset.device);
                const current=()=>dialog.isConnected && dialog.open && !task.signal.aborted && !obstacle();
                if(!current())throw Error();
                const id=await copyShopping(viewer,listId,Number(dialog.dataset.count),task.signal,()=>{
                    if(!current())throw Error();
                    cancel.disabled=true;
                    status.textContent='Saving the device copy…';
                });
                if(dialog.open && dialog.isConnected)location.assign('/list/device/'+encodeURIComponent(id));
            }catch{
                if(dialog.open){
                    status.textContent='Couldn’t make a copy. Check pending counts, access and browser storage, then reload the list.';
                    refresh();
                }
            }finally{
                clearTimeout(timer);
                pending=null;
                cancel.disabled=save.disabled=false;
            }
        };
    }
    function reconnect(){render();void sync();}
    function access(){
        stale=false;
        refreshing=false;
        if(!editable()){
            controller?.abort();
            try {
                for(const draft of records(viewer,listId)){
                    if(draft.state==='queued')replace(draft,'locked');
                }
            } catch { /* The server will still recheck every write. */ }
        }
        render();
    }
    // Online project forms keep their versioned native submit. An offline
    // purchase stores only the resulting count, never a recipe or order edit.
    room.addEventListener('submit',event=>{
        const form=event.target;
        if(navigator.onLine || !form.matches('form.tc-doc-progress[data-row]'))return;
        event.preventDefault();
        if(form.dataset.queued || !canWrite())return;
        const input=form.elements.complete;
        keep(form,{id:Number(form.dataset.row),list_id:Number(listId),item_id:Number(form.dataset.item),
            hq:form.dataset.quality?form.dataset.quality==='HQ':null,
            acquired:input.valueAsNumber,quantity:Number(input.max)},'queued');
    });
    room.addEventListener('ultros:list-access',access);
    addEventListener('storage',e=>{
        if(e.key?.startsWith(scope) && !e.newValue && meta())refresh();
        if(!e.key || e.key.startsWith(scope) || e.key.startsWith('ultros.listdoc.'))render();
    });
    addEventListener('online',reconnect);
    addEventListener('offline',()=>{controller?.abort();render();});
    addEventListener('pagehide',()=>controller?.abort());
    addEventListener('pageshow',event=>{if(event.persisted)reconnect();});
    document.addEventListener('visibilitychange',()=>{if(!document.hidden)reconnect();});
    access();
    void sync();
    return {
        render,confirm,attachCopy,
        watchTrip(listener,read){tripListener=listener;tripSnapshot=read;render();},
        async purchase(body,expected,project,signal){
            if(syncing || !canWrite() || body.list_id!==Number(listId))return false;
            if(!navigator.onLine)return queueTrip(body,expected,project)?'queued':false;
            if(records(viewer,listId).some(d=>d.body.id===body.id))return false;
            const result=await writeProgress(viewer,body,expected,project,signal);
            if([400,401,403,404,409,422].includes(result.status))return false;
            if(!result.ok || await result.json()!==null)throw new Error();
            return 'saved';
        },
        offline(form,body){
            if(navigator.onLine)return false;
            keep(form,body,'queued');
            return true;
        },
        unconfirmed(form,body){
            const output=one('output',form);
            output.append(' ',button(el,'Keep for retry',()=>keep(form,body,'check')));
        }
    };
}
