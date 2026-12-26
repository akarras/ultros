// Use the existing list and market streams as invalidation signals. Never
// put socket payloads into the DOM or infer permission from their presence.
const i18n = () => globalThis.__ultrosI18n;
const t = (key, fallback, vars) => i18n()?.t ? i18n().t(key, vars, fallback) : fallback;
export async function followList(helpers,viewer,listId,attachEditors,trip){
    const {one,all,pendingLocalEdits,tabStrip,revision}=helpers;
    const room=one('#tc-list-room');
    const meta=()=>one('#tc-list-watch',room)?.dataset;
    if(!room || !meta() || (!window.WebSocket && !trip)) return;
    const [{watchMarkets},{snapshot}]=await Promise.all([
        import('./workspace-live.js'+revision),import('./workspace-runtime.js'+revision)
    ]);
    if(helpers.signal?.aborted)return;
    const tools=document.importNode(one('#tc-list-live').content.firstElementChild,true);
    const [back,status,toggle,reload,recovery]=tools.children;
    const shop=one('.tc-back-shop',room);
    if(shop){back.href=shop.href;back.textContent=shop.textContent;}
    reload.href=location.href;
    recovery.href='/list/'+listId+'?full=1'+(one('#tc-shopping,#tc-project',room)?.dataset.trip||'');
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
        field.form.toggleAttribute('data-edited',[...edited].some(other=>other.form===field.form));
    }
    // From here a form knows when it has something to save.
    room.dataset.quiet='';
    room.addEventListener('input',changed);
    room.addEventListener('change',changed);
    // A count typed before this script arrived, or one the browser restored,
    // would otherwise lose its Save button until the next key press.
    for(const field of all(':is(.tc-step-line,.tc-goal) > form :is(input:not([type=hidden]),select)',room))changed({target:field});
    room.addEventListener('ultros:trip-locked',()=>{
        // The selected card represents only the applied filters. Discard
        // hidden form edits so they cannot hold back purchase confirmations.
        for(const field of edited)if(field.closest('#tc-travel'))edited.delete(field);
    });
    function busy(){
        const active=document.activeElement;
        return trip?.saving || edited.size>0 || !!one('#tc-shopping.tc-selecting') ||
            (room.contains(active) && active.matches('input:not([readonly]),select,textarea,.tc-place') && !active.matches('form.tc-progress input:valid[data-confirmed]')) ||
            !!one('.tc-menu[open],#tc-place-dialog[open],#tc-adjust[open],#tc-add[open],#tc-import[open],#tc-copy[open],.tc-progress[data-sending]');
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
    let manual;
    const lifetime=new AbortController();
    helpers.signal?.addEventListener('abort',()=>{lifetime.abort();manual?.abort();},{once:true});
    function lostAccess(){
        if(lifetime.signal.aborted)return;
        lifetime.abort();
        manual?.abort();
        abandonEditors();
        const menu=one('.tc-dock');
        if(menu) menu.open=false;
        one('#tc-lists')?.replaceChildren();
        one('#tc-add select[name=destination]')?.replaceChildren();
        room.replaceChildren();
        room.dispatchEvent(new Event('ultros:list-access'));
        back.href='/list';
        back.textContent='← '+t('lists','Lists');
        status.textContent='Account or list access changed. Reload to check access.';
        status.classList.remove('tc-online');
        document.title=t('shopping_list','Shopping list')+' • Ultros';
        recovery.hidden=true;
        reload.hidden=false;
    }
    room.addEventListener('ultros:trip-revoked',lostAccess);

    // An access check can fail or be overtaken by another notification.
    // Only acknowledge the version actually checked after a valid response.
    let catchup=true, accessVersion=1, verified=0, last;
    const endpoint=new URL(location.href);
    endpoint.searchParams.delete('status');
    endpoint.hash='';
    const live={
        subscriptions, status, toggle, initial:true, rejected:lostAccess, signal:lifetime.signal,
        resync(){ catchup=false; accessVersion++; },
        relevant(event){
            // Let a shopper finish comparing the same whole stacks. The list
            // subscription remains active for progress and permission changes.
            if(event?.Listings){
                const warning=one('#tc-quote-change',room);
                if(warning){warning.hidden=false; trip?.pricesChanged(); return false;}
            }
            if(event?.ListUpdate || event?.Listings){
                catchup=false;
                if(event.ListUpdate) accessVersion++;
                return true;
            }
            return false;
        },
        async update(signal){
            if(!meta())return 'stop';
            if(manual && signal!==manual.signal)manual.abort();
            // Unsynced edits in the full editor can block replacement of
            // this view. They must never stop access invalidations.
            const checking=accessVersion;
            if(verified===checking){
                if(localWork()) return 'held';
                if(busy()) return 'busy';
            }
            const generation=trip?.generation;
            const version=catchup && !one('.tc-log',room) ? meta().version : undefined;
            const next=await snapshot('tc-list-update',endpoint.pathname+endpoint.search,
                JSON.stringify({viewer,counts:!!trip?.active,version}),signal);
            if(signal.aborted) return;
            catchup=false;
            if(!next){
                lostAccess();
                return 'stop';
            }
            if(!next.hasChildNodes()) {
                // A purchase can finish between sending the initial
                // document stamp and receiving its acknowledgement.
                if(trip?.saving || trip?.generation!==generation)return 'busy';
                verified=checking;
                // A pending-count check may have finished before we
                // subscribed. This version also confirms the current totals.
                room.dispatchEvent(new Event('ultros:list-access'));
                if(localWork())return 'held';
                return;
            }
            const html=next.innerHTML;
            if(html===last && !trip?.active){
                verified=checking;
                if(localWork())return 'held';
                return;
            }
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
            else if(busy() || trip?.generation!==generation) return 'busy';
            const different=data.dataset.prices!==meta().prices;
            const details=all('details[open]',room).map(d=>one('summary',d)?.textContent);
            for(const d of all('details',next)){
                if(details.includes(one('summary',d)?.textContent))d.open=true;
            }
            const scroll=all('.tc-scroll',room).map(e=>e.scrollLeft);
            const focus=document.activeElement;
            const hadFocus=room.contains(focus);
            const title=one('h1',header)?.textContent;
            room.replaceChildren(...next.childNodes);
            room.dispatchEvent(new Event('ultros:content',{bubbles:true}));
            if(title && header.id==='tc-project') document.title=title+' · '+
                (one('.tc-log',room)?'Activity':'Crafting project')+' • Ultros';
            last=html;
            subscribe();
            attachEditors();
            room.dispatchEvent(new Event('ultros:list-access'));
            all('.tc-tabs',room).forEach(tabStrip);
            all('.tc-scroll',room).forEach((e,i)=>{e.scrollLeft=scroll[i]||0;});
            if(hadFocus){
                const row=focus.closest('form.tc-progress')?.dataset.row;
                // Different qualities can link to the same item. Keep the
                // exact shopping row, including focus restored after review.
                const line=focus.closest('tr[id^="tc-line-"]')?.id;
                const scope=line ? document.getElementById(line) : room;
                // The shortcut changes from Fill to Reset on completion.
                // Restoring by tag alone would put the next Enter on Save.
                const match=focus.id==='tc-shopping-rows' ? one('#tc-shopping-rows',room) :
                    focus.matches('.tc-count-shortcut') ? scope && one('.tc-count-shortcut',scope) :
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
    };
    const refresh=watchMarkets(live);
    if(!refresh){
        toggle.hidden=true;
        status.textContent='Snapshot';
    }
    // Confirm the shopper's own writes even when live updates are paused
    // or absent. A single count snapshot never reopens the price stream.
    async function confirmCounts(){
        manual?.abort();
        live.resync();
        const job=manual=new AbortController();
        const timeout=setTimeout(()=>job.abort(),15000);
        try {
            const result=await live.update(job.signal);
            if(manual===job && !job.signal.aborted && (result==='busy'||result==='held'))trip.checkFailed();
        }catch{
            if(manual===job && !lifetime.signal.aborted)trip.checkFailed();
        }finally{
            clearTimeout(timeout);
            if(manual===job)manual=null;
        }
    }
    room.addEventListener('ultros:list-refresh',event=>{
        last=undefined;
        if(!meta())return;
        if(refresh?.())event.preventDefault();
        else if(trip?.active && !document.hidden && navigator.onLine){
            event.preventDefault();
            void confirmCounts();
        }
    });
    if (!refresh) return;
    addEventListener('storage',event=>{
        if(!meta() || event.key && !event.key.startsWith('ultros.listdoc.'))return;
        const wasHeld=!recovery.hidden;
        if(localWork()===wasHeld)return;
        last=undefined;
        refresh();
    },{signal:lifetime.signal});
}
