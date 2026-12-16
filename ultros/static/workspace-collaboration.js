// Use the existing list and market streams as invalidation signals. Never
// put socket payloads into the DOM or infer permission from their presence.
export async function followList(helpers,viewer,listId,attachEditors){
    const {one,all,link,el,pendingLocalEdits,tabStrip,revision}=helpers;
    const room=one('#tc-list-room');
    const meta=()=>one('#tc-list-watch',room)?.dataset;
    if(!room || !meta() || !window.WebSocket) return;
    const {watchMarkets}=await import('./workspace-live.js'+revision);
    const tools=el('div','','tc-live tc-list-live');
    const status=el('span','Connecting…');
    status.setAttribute('role','status');
    const toggle=el('button','Pause','tc-view-button');
    toggle.type='button';
    const reload=link(location.href,'Reload');
    reload.hidden=true;
    const back=one('.tc-back-shop',room)?.cloneNode(true) || link('/list','← Lists');
    back.className='tc-list-back';
    const recovery=link('/list/'+listId+'?full=1'+(one('#tc-shopping,#tc-project',room)?.dataset.trip||''),'Sync changes in the full editor');
    recovery.hidden=true;
    tools.append(back,status,toggle,reload,recovery);
    room.before(tools);

    const subscriptions=[{SubscribeList:{subscription_id:1,list_id:Number(listId)}}];
    function subscribe(){
        one('.tc-title a[href="/list"],.tc-back-shop',room)?.remove();
        subscriptions.length=1;
        if(meta().prices) subscriptions.push(JSON.parse(meta().prices));
    }
    subscribe();

    // Leave drafts untouched, including input that has lost focus. Inputs
    // in the closed dialog are populated dynamically for each row.
    const edited=new Set();
    function changed(event){
        const field=event.target;
        if(field.closest('dialog,#tc-multi') || !field.form)return;
        let differs;
        if(field.tagName==='SELECT'){
            const options=[...field.options];
            const index=options.findIndex(o=>o.defaultSelected);
            differs=field.selectedIndex!==Math.max(0,index);
        }else if(['radio','checkbox'].includes(field.type)){
            differs=field.checked!==field.defaultChecked;
        }else differs=field.value!==field.defaultValue;
        if(differs)delete field.dataset.confirmed;
        if(differs)edited.add(field);
        else edited.delete(field);
    }
    room.addEventListener('input',changed);
    room.addEventListener('change',changed);
    function busy(){
        const active=document.activeElement;
        return edited.size>0 || !!one('#tc-shopping.tc-selecting') ||
            (room.contains(active) && active.matches('input:not([readonly]),select,textarea') && !active.matches('form.tc-progress input:valid[data-confirmed]')) ||
            !!one('#tc-adjust[open],#tc-add[open],#tc-import[open],#tc-copy[open],.tc-progress[data-sending]');
    }
    function localWork(){
        const pending=!!meta() && pendingLocalEdits()(listId);
        recovery.hidden=!pending;
        return pending;
    }
    function abandonEditors(){
        one('#tc-add')?.close();
        all('dialog[open]',room).forEach(dialog=>dialog.close());
        edited.clear();
    }
    function lostAccess(){
        abandonEditors();
        const menu=one('.tc-dock');
        if(menu) menu.open=false;
        one('#tc-lists')?.replaceChildren();
        one('#tc-add select[name=destination]')?.replaceChildren();
        room.replaceChildren();
        room.dispatchEvent(new Event('ultros:list-access'));
        back.href='/list';
        back.textContent='← Lists';
        status.textContent='Account or list access changed. Reload to check access.';
        status.classList.remove('tc-online');
        document.title='Shopping list • Ultros';
        recovery.hidden=true;
        reload.hidden=false;
    }

    // An access check can fail or be overtaken by another notification.
    // Only acknowledge the version actually checked after a valid response.
    let catchup=true, accessVersion=1, verified=0, last;
    const endpoint=new URL(location.href);
    endpoint.searchParams.delete('status');
    endpoint.hash='';
    const refresh=watchMarkets({
        subscriptions, status, toggle, initial:true, rejected:lostAccess,
        resync(){ catchup=false; accessVersion++; },
        relevant(event){
            // Let a shopper finish comparing the same whole stacks. The list
            // subscription remains active for progress and permission changes.
            if(event?.Listings){
                const warning=one('#tc-quote-change',room);
                if(warning){warning.hidden=false; return false;}
            }
            if(event?.ListUpdate || event?.Listings){
                catchup=false;
                if(event.ListUpdate) accessVersion++;
                return true;
            }
            return false;
        },
        async update(signal){
            // Unsynced edits in the full editor can block replacement of
            // this view. They must never stop access invalidations.
            const checking=accessVersion;
            if(verified===checking){
                if(localWork()) return 'held';
                if(busy()) return 'busy';
            }
            const headers={'X-Ultros-Viewer':viewer,'X-Ultros-List':'snapshot'};
            if(catchup && !one('.tc-log',room)) headers['X-Ultros-List-Version']=meta().version;
            const response=await fetch(endpoint,{signal,cache:'no-store',headers,redirect:'error'});
            if(signal.aborted) return;
            catchup=false;
            if([401,403,409].includes(response.status)){
                lostAccess();
                return 'stop';
            }
            if(response.status===204) {
                verified=checking;
                // A pending-count check may have finished before we
                // subscribed. This version also confirms the current totals.
                room.dispatchEvent(new Event('ultros:list-access'));
                if(localWork())return 'held';
                return;
            }
            if(!response.ok || !response.headers.get('content-type')?.startsWith('text/plain')) throw new Error();
            const html=await response.text();
            if(signal.aborted)return;
            if(html===last){
                verified=checking;
                if(localWork())return 'held';
                return;
            }
            const fragment=document.createElement('template');
            fragment.innerHTML=html;
            const next=fragment.content;
            const data=one('#tc-list-watch',next);
            const header=one('#tc-shopping,#tc-project',next);
            if(!data || header?.dataset.list!==listId || one('script,iframe',next)) throw new Error();
            verified=checking;
            // Preserve drafts during ordinary price and row updates. A
            // downgrade must remove obsolete controls even mid-edit.
            const downgrade=(meta().editable==='true' && data.dataset.editable!=='true') ||
                (meta().access==='Owner' && data.dataset.access!=='Owner');
            const held=localWork();
            if(downgrade) abandonEditors();
            else if(held) return 'held';
            else if(busy()) return 'busy';
            const different=data.dataset.prices!==meta().prices;
            const details=all('details[open]',room).map(d=>one('summary',d)?.textContent);
            for(const d of all('details',next)){
                if(details.includes(one('summary',d)?.textContent))d.open=true;
            }
            const scroll=all('.tc-scroll',room).map(e=>e.scrollLeft);
            const focus=document.activeElement;
            const hadFocus=room.contains(focus);
            const title=one('h1',header)?.textContent;
            room.replaceChildren(next);
            if(title && header.id==='tc-project') document.title=title+' · '+
                (one('.tc-log',room)?'Activity':'Crafting project')+' • Ultros';
            last=html;
            subscribe();
            attachEditors();
            room.dispatchEvent(new Event('ultros:list-access'));
            all('.tc-tabs',room).forEach(tabStrip);
            all('.tc-scroll',room).forEach((e,i)=>{e.scrollLeft=scroll[i]||0;});
            room.dispatchEvent(new Event('ultros:offers',{bubbles:true}));
            if(hadFocus){
                const row=focus.closest('form.tc-progress')?.dataset.row;
                // Different qualities can link to the same item. Keep the
                // exact shopping row, including focus restored after review.
                const line=focus.closest('tr[id^="tc-line-"]')?.id;
                const scope=line ? document.getElementById(line) : room;
                const match=focus.id==='tc-shopping-rows' ? one('#tc-shopping-rows',room) :
                    row ? one('form.tc-progress[data-row="'+row+'"] '+focus.tagName,room) :
                    scope && all('a,button,summary',scope).find(node=>
                    node.tagName===focus.tagName && node.textContent===focus.textContent &&
                    node.href===focus.href && node.dataset.row===focus.dataset.row &&
                    node.getAttribute('aria-label')===focus.getAttribute('aria-label'));
                (match||toggle).focus({preventScroll:true});
            }
            if(different) return 'changed';
            if(held) return 'held';
        }
    });
    if (!refresh) return;
    room.addEventListener('ultros:list-refresh',event=>{
        last=undefined;
        if(refresh())event.preventDefault();
    });
    addEventListener('storage',event=>{
        if(!meta() || event.key && !event.key.startsWith('ultros.listdoc.'))return;
        const wasHeld=!recovery.hidden;
        if(localWork()===wasHeld)return;
        last=undefined;
        refresh();
    });
}
