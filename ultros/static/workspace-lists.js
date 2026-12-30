// Optional account and device list UI. Loaded on the first opening of the
// drawer or on pages that actually have a list form. Reads and writes stay
// bound to the account rendered into the page.
const i18n = () => globalThis.__ultrosI18n;
const loc = () => i18n()?.locale?.() || (typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en';
const bcp = () => i18n()?.bcp47?.() || (loc() === 'cn' ? 'zh-Hans' : loc() === 'tc' ? 'zh-Hant' : loc());
const fmtNum = (n, opts) => i18n()?.fmtNum ? i18n().fmtNum(n, opts) : new Intl.NumberFormat(bcp(), opts).format(n);
const t = (key, fallback, vars) => i18n()?.t ? i18n().t(key, vars, fallback) : fallback;
export async function enableLists(helpers) {
    const {one, all, el, link, read, storageSet, pendingLocalEdits, navHref = href => href} = helpers;
    const menu = one('.tc-dock');
    const container = one('#tc-lists');
    const viewer = one('.tc-tools').dataset.viewer;
    const key = 'ultros.workspace.active.' + (viewer || 'device');
    const devices = one('#tc-devices');
    async function deviceLists(continuations=false) {
        const store = await import('/static/guest-list-store.mjs');
        return JSON.parse(await store.guestListRecords()).filter(record =>
            !record.error && (!record.online || (continuations && viewer && record.online.owner===viewer &&
                (!record.online.list_id || record.online.acknowledged < record.revision))));
    }
    if (devices) {
        const active=read(key);
        for(const entry of all('#tc-directory [data-account-list]')){
            if(active==='/list/'+entry.dataset.accountList){
                one('small',entry).prepend(el('strong','Active','tc-active-list'));
            }
        }
        const jump=one('#tc-account-create');
        if(jump){
            jump.addEventListener('click',e=>{
                e.preventDefault();
                const name=one('#tc-create-list [name=title]');
                name.scrollIntoView({block:'center'});
                name.focus({preventScroll:true});
            });
        }
        const actions=one('#tc-device-actions');
        if(actions){
            actions.hidden=false;
            const form=one('#tc-create-device');
            const status=one('[role=status]',actions);
            let busy=false;
            async function create(file){
                if(busy) return;
                busy=true;
                status.textContent=loc()==='en'?(file?'Checking backup…':'Creating list…'):t('loading','Loading…');
                try{
                    const {createDevice}=await import(one('.tc-tools').dataset.device);
                    const id=await createDevice(form.elements.title.value.trim(),file);
                    if(form.isConnected)location.assign(navHref('/list/device/'+encodeURIComponent(id)));
                }catch{
                    status.textContent=file?'Couldn’t restore this file. Check the backup and your browser storage.':
                        'Couldn’t create a list. Check its name and your browser storage.';
                    form.elements.backup.value='';
                }finally{busy=false;}
            }
            form.addEventListener('submit',e=>{e.preventDefault();create();});
            form.elements.backup.addEventListener('change',e=>{
                const file=e.target.files[0];
                if(file) create(file);
            });
        }
        function renderDevices(records){
            if (!records.length) devices.replaceChildren(el('p','No lists saved on this device yet.','tc-dim'));
            else devices.replaceChildren(...records.map(record =>{
                const path='/list/device/'+encodeURIComponent(record.id);
                const item=link(path,record.name+(record.online?' · Finish sync':''));
                if(path===active)item.prepend(el('strong','Active','tc-active-list'));
                return item;
            }));
        }
        const {signal}=helpers;
        const recovery=devices.firstElementChild;
        let generation=0;
        async function refresh(){
            const request=++generation;
            const current=()=>!signal.aborted && request===generation;
            // Another tab can connect an independent list without changing
            // its revision. Discard stale links and reread the bindings.
            devices.replaceChildren(recovery);
            if(document.hidden)return;
            let records;
            try{records=await deviceLists(true);}
            catch{return;} // Leave the full editor recovery link available.
            if(!current())return;
            const local=records.filter(record=>!record.online);
            renderDevices(local);
            // Never block independent lists on a network request.
            if(local.length===records.length || navigator.onLine===false)return;
            try{
                const response=await fetch('/api/v1/current_user',{cache:'no-store',redirect:'error',signal});
                if(!response.ok || response.redirected || (await response.json()).id!==viewer)return;
                if(current() && navigator.onLine!==false && one('.tc-tools')?.dataset.viewer===viewer)renderDevices(records);
            }catch{ /* Signed out or offline. Keep only independent device lists. */ }
        }
        for(const event of ['online','offline','focus'])window.addEventListener(event,refresh,{signal});
        document.addEventListener('visibilitychange',refresh,{signal});
        void refresh();
    }
    const page = one('#tc-shopping, #tc-project')?.dataset;
    const listId = page?.list;
    const trip = page?.trip || '';
    if (listId) {
        // A classic editor can acquire a local draft after this page loads.
        document.addEventListener('submit',event=>{
            if(event.target.getAttribute('action')==='/market-beta/list/'+listId+'/project' && pendingLocalEdits()(listId)){
                event.preventDefault();
                location.assign(navHref('/list/'+listId+'?full=1'+trip));
            }
        },{signal:helpers.signal});
        if (pendingLocalEdits()(listId)) {
            await helpers.checkCopies([listId],one('#tc-list-watch')?.dataset.doc);
            if (helpers.signal.aborted) return;
            if (pendingLocalEdits()(listId)) {
                location.replace(navHref('/list/' + listId + '?full=1'+trip));
                return;
            }
        }
    }
    const runtime = viewer
        ? await import('./workspace-runtime.js'+helpers.revision).catch(()=>null) : null;
    if (helpers.signal.aborted) return;
    let queued;
    if (viewer && (one('#tc-shopping') || devices)) {
        try {
            const drafts=await import('./workspace-progress.js'+helpers.revision);
            if (helpers.signal.aborted) return;
            if(listId) queued=drafts.enableProgress(helpers,viewer,listId,runtime);
            else drafts.progressDirectory(helpers,viewer);
        } catch { /* Network-only edits still work if the optional module is unavailable. */ }
    }
    // A collaborative refresh replaces the entire authorized snapshot,
    // including signal declarations. Dispose the old bindings before reuse.
    let bindings;
    function attachEditors() {
        if (!viewer) return;
        bindings?.abort();
        const shopping=one('#tc-shopping');
        let mounted=false;
        if (runtime && shopping) {
            bindings=new AbortController();
            try {
                runtime.mount(shopping.parentElement,bindings.signal);
                mounted=true;
            } catch { bindings.abort(); }
        }
        queued?.attachCopy();
        for(const form of all('form.tc-progress,form.tc-doc-progress')) enableCountShortcut(helpers,form);
        if (mounted && one('#tc-adjust')) enableRowEditing(helpers,viewer,listId,runtime);
        const importer=one('#tc-import-start');
        if(importer && listId && window.HTMLDialogElement){
            importer.hidden=false;
            importer.addEventListener('click',async()=>{
                importer.disabled=true;
                try{
                    const {openImport}=await import('./workspace-import.js'+helpers.revision);
                    await openImport(importer,async rows=>{
                        if(pendingLocalEdits()(listId))throw Error('Sync the local copy in the full editor before importing.');
                        const url='/api/v1/list/'+listId+'/add/items?viewer='+encodeURIComponent(viewer);
                        const response=await fetch(url,{
                            method:'POST',headers:{'Content-Type':'application/json'},redirect:'error',
                            body:JSON.stringify(rows.map(row=>({...row,list_id:Number(listId)})))
                        }).catch(()=>null);
                        if(!response?.ok)throw Error('Save unconfirmed. Check the list before trying again.');
                        if(!importer.isConnected)return;
                        const next=new URL(location.href);
                        next.searchParams.set('status','saved');
                        helpers.visit(next.href);
                    });
                }catch{importer.textContent=loc()==='en'?'Retry import':t('retry','Retry');}
                finally{importer.disabled=false;}
            });
        }
        const select=one('#tc-select-rows');
        const batch=one('#tc-multi');
        if (mounted && select && batch && one('dialog',batch)?.showModal) {
            select.hidden=false;
            const start=async()=>{
                select.disabled=true;
                try{
                    const {selectRows} = await import('./workspace-batch.js'+helpers.revision);
                    selectRows(helpers,select,batch,runtime);
                    select.removeEventListener('click',start);
                }catch{
                    select.textContent=loc()==='en'?'Retry selection':t('retry','Retry');
                }finally{select.disabled=false;}
            };
            select.addEventListener('click',start);
        }
        for (const form of all('form.tc-write')) {
            const progress = form.classList.contains('tc-progress');
            form.hidden = false;
            if (progress) form.previousElementSibling.hidden = true;
            form.addEventListener('submit', async event => {
                event.preventDefault();
                const submit = one('button', form);
                if (submit.disabled) return;
                const output = one('output', form);
                const input = one('input', form);
                const viewerQuery = '?viewer=' + encodeURIComponent(viewer);
                let url, body;
                if (progress) {
                    if (pendingLocalEdits()(listId)) {
                        output.replaceChildren(link('/list/'+listId+'?full=1'+trip,'Sync saved changes before editing.'));
                        return;
                    }
                    url = '/api/v1/list/item/edit' + viewerQuery + '&shopping_only=true&expected_acquired=' + input.defaultValue;
                    body = {
                        id:Number(form.dataset.row), list_id:Number(listId), item_id:Number(form.dataset.item),
                        hq:form.dataset.quality ? form.dataset.quality === 'HQ' : null,
                        acquired:input.valueAsNumber, quantity:Number(input.dataset.requested)
                    };
                    if (queued?.offline(form,body)) return;
                } else {
                    const [kind,id] = form.elements.scope.value.split('-');
                    if (!input.value.trim()) { output.textContent = loc()==='en'?'Enter a list name.':t('device_name','Give this list a name.'); input.focus(); return; }
                    url = '/api/v1/list/create' + viewerQuery;
                    body = {name:input.value.trim(), wdr_filter:{[kind]:Number(id)}};
                }
                submit.disabled = true;
                form.dataset.sending = 'true';
                output.textContent = loc()==='en'?'Saving…':t('loading','Loading…');
                try {
                    const response = await fetch(url,{method:'POST',redirect:'error',
                        headers:{'Content-Type':'application/json'},body:JSON.stringify(body)});
                    if (progress && [400,401,403,404,409,422].includes(response.status)) {
                        output.replaceChildren('List or access changed. ',link(location.href,'Reload before saving.'));
                        one('#tc-list-room')?.dispatchEvent(new Event('ultros:list-refresh'));
                        return;
                    }
                    if (!response.ok || response.redirected) throw new Error();
                    if (!progress) {
                        // A name filter, later page or previous deletion
                        // review can hide the newly created account list.
                        if(form.isConnected)helpers.visit('/list?status=created');
                    } else if (queued) {
                        if(await response.json()!==null)throw new Error();
                        queued.confirm(form,body);
                    } else if(form.isConnected)helpers.visit();
                } catch {
                    output.replaceChildren('Save unconfirmed. ',link(location.href,'Reload to check changes.'));
                    if (progress) queued?.unconfirmed(form,body);
                } finally {
                    delete form.dataset.sending;
                    submit.disabled=false;
                    if(progress)queued?.render();
                }
            });
        }
        queued?.render();
    }
    attachEditors();
    if (viewer && listId && one('#tc-list-room')) {
        let trip;
        if (queued && one('#tc-trip-data')) {
            try {
                const {enableTrips}=await import('./workspace-trip.js'+helpers.revision);
                if (helpers.signal.aborted) return;
                trip=enableTrips({...helpers,runtime},viewer,listId,queued);
            } catch { /* The server comparison and full trip editor remain usable. */ }
        }
        import('./workspace-collaboration.js'+helpers.revision)
            .then(({followList})=>followList(helpers,viewer,listId,attachEditors,trip))
            .catch(()=>{ /* The original snapshot and account forms stay usable. */ });
    }
    let drawer;
    helpers.signal.addEventListener('abort',()=>{drawer?.abort();bindings?.abort();},{once:true});
    container.addEventListener('click',event=>{
        const a=event.target.closest('a');
        if (a) storageSet(key,a.pathname);
    },{signal:helpers.signal});
    const update = async () => {
        drawer?.abort();
        container.replaceChildren();
        if (!menu.open) return;
        drawer = new AbortController();
        const {signal} = drawer;
        const active = read(key);
        const local = el('div');
        container.append(local);
        const empty = el('p','Create a list to track purchases on this device or across worlds.');
        function count() {
            const total=all('a',container).length;
            one('#tc-count').textContent=total?fmtNum(total):'';
            empty.hidden=!!total || !!one('[role=status]',container);
        }
        if (viewer) {
            const account=el('div');
            const id=/^\/list\/(\d+)$/.exec(active)?.[1];
            if (id) container.prepend(account);
            else container.append(account);
            try {
                account.append(one('#tc-account-panel').content.cloneNode(true));
                runtime.mount(account,signal);
                const observer=new MutationObserver(count);
                observer.observe(account,{childList:true,subtree:true});
                signal.addEventListener('abort',()=>observer.disconnect(),{once:true});
                runtime.send(account.firstElementChild,'opened',id||'0');
            } catch { account.replaceChildren(el('p','Account lists unavailable. Open Manage lists to retry.')); }
        }
        try {
            const records=await deviceLists();
            if (signal.aborted) return;
            for (const record of records) {
                const path='/list/device/'+encodeURIComponent(record.id);
                const a=link(path,record.name);
                a.append(el('small',path===active?'Active · Device':'Device'));
                if (path===active) local.prepend(a);
                else local.append(a);
            }
            container.append(empty);
        } catch {
            if (signal.aborted) return;
            local.append(el('p','Device lists unavailable. Open Manage lists to retry.'));
        }
        count();
    };
    menu.addEventListener('toggle', update, {signal:helpers.signal});
    if (menu.open) update();
}

// Only change the input. Keep the same explicit Save, validation, draft
// protection and offline/conflict handling as a count typed by the shopper.
function enableCountShortcut({one,el},form) {
    const input=one('input[type=number]',form);
    const requested=input.dataset.requested;
    const complete=()=>Number(input.defaultValue)>=Number(requested);
    const item=one('th a',form.closest('tr')).textContent.trim();
    const name=item+(form.dataset.quality?' '+form.dataset.quality:'');
    const button=el('button','','tc-count-shortcut');
    button.type='button';
    const update=()=>{
        const dirty=input.value!==input.defaultValue;
        const done=complete();
        form.classList.toggle('tc-count-edited',dirty);
        button.textContent=dirty?t('undo','Undo'):done?'Reset':'Fill';
        const action=dirty?'Undo count edit for '+name:
            done?'Reset '+name+' to zero':'Fill '+name+' to '+requested;
        button.title=action+(dirty?'':'. Press Save to confirm.');
        button.setAttribute('aria-label',button.title);
    };
    button.addEventListener('click',()=>{
        if(input.readOnly || form.dataset.sending || form.dataset.queued)return;
        input.value=input.value!==input.defaultValue ? input.defaultValue : complete()?'0':requested;
        input.dispatchEvent(new Event('input',{bubbles:true}));
    });
    input.addEventListener('input',update);
    one('output',form).before(button);
    update();
}

// A price target is an i64. Passing it through valueAsNumber would silently
// round some valid Classic targets when editing an unrelated field.
export function rowEditPayload(fields,target) {
    const body=JSON.stringify({...fields,target_price:null});
    if(target==='')return body;
    const digits=target.replace(/^0+(?=\d)/,'');
    if(!/^\d{1,19}$/.test(digits) || BigInt(digits)>9223372036854775807n)return null;
    return body.replace('"target_price":null','"target_price":'+digits);
}

// The row and account rendered in this tab must still match on submit.
function enableRowEditing({one,all,link,pendingLocalEdits,visit},viewer,listId,{send,flush}) {
    const dialog = one('#tc-adjust');
    if (!dialog.showModal) return;
    const form = one('#tc-adjust-form');
    const confirm = one('#tc-confirm-remove');
    const status = one('#tc-adjust-status');
    const {quantity, acquired, quality, target} = form.elements;
    const [keep,remove] = all('button',confirm);
    let row;
    let pending = false;
    for (const edit of all('.tc-edit-row')) {
        edit.hidden = false;
        edit.addEventListener('click',()=>{
            if (pending) { dialog.showModal(); return; }
            row = edit.dataset;
            one('#tc-adjust-title').textContent = edit.getAttribute('aria-label');
            send(dialog,'edit',row.need);
            send(dialog,'quality',!['plain','nq-only'].includes(row.quality));
            flush();
            quantity.value = row.need;
            acquired.value = row.have;
            target.value = row.target;
            quality.value = row.quality === 'plain' ? '' : row.quality.split('-')[0];
            status.textContent = '';
            dialog.showModal();
            quantity.focus();
        });
    }
    const ask = one('#tc-remove-row');
    ask.addEventListener('click',()=>{ flush(); keep.focus(); });
    keep.addEventListener('click',()=>{ flush(); ask.focus(); });
    async function save(deleting) {
        if (pending || !row || (!deleting && !form.reportValidity())) return;
        if (pendingLocalEdits()(listId)) {
            status.replaceChildren(link('/list/'+listId+'?full=1'+(one('#tc-shopping')?.dataset.trip||''),'Sync saved changes before editing.'));
            return;
        }
        const query = new URLSearchParams({viewer,expected_row:row.version});
        const path = deleting ? row.row+'/delete' : 'edit';
        const options = deleting ? {method:'DELETE'} : {
            method:'POST', headers:{'Content-Type':'application/json'},
            body:rowEditPayload({
                id:Number(row.row), list_id:Number(listId), item_id:Number(row.item),
                quantity:quantity.valueAsNumber, acquired:acquired.valueAsNumber,
                hq:quality.value ? quality.value === 'hq' : null
            },target.value)
        };
        if (!deleting && options.body===null) {
            status.textContent=target.dataset.invalid;
            target.focus();
            return;
        }
        pending = true;
        send(dialog,'saving','');
        status.textContent = deleting ? (loc()==='en'?'Removing…':t('remove','Remove')+'…') : (loc()==='en'?'Saving…':t('loading','Loading…'));
        try {
            const response = await fetch('/api/v1/list/item/'+path+'?'+query,options);
            if (response.status === 400) {
                status.replaceChildren('The row changed or requires the live workspace. ',link(location.href,'Reload and review.'));
                return;
            }
            if (!response.ok || response.redirected) throw new Error();
            if (dialog.isConnected) visit();
        } catch {
            status.replaceChildren('Save unconfirmed. ',link(location.href,'Check the list before retrying.'));
        } finally {
            if (dialog.open) one('a',status)?.focus();
            pending = false;
        }
    }
    form.addEventListener('submit',event=>{ event.preventDefault(); save(false); });
    remove.addEventListener('click',()=>save(true));
}
