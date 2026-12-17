// Optional account and device list UI. Loaded on the first opening of the
// drawer or on pages that actually have a list form. Reads and writes stay
// bound to the account rendered into the page.
export async function enableLists(helpers) {
    const {one, all, el, link, read, storageSet, pendingLocalEdits} = helpers;
    const menu = one('.tc-dock');
    const container = one('#tc-lists');
    const viewer = one('.tc-tools').dataset.viewer;
    const key = 'ultros.workspace.active.' + (viewer || 'device');
    const devices = one('#tc-devices');
    async function deviceLists(continuations=false) {
        const store = await import('/static/guest-list-store.mjs');
        return JSON.parse(await store.guestListRecords()).filter(record =>
            !record.error && (!record.online || (continuations && record.online.owner===viewer &&
                (!record.online.list_id || record.online.acknowledged < record.revision))));
    }
    if (devices) {
        const active=read(key);
        for(const entry of all('#tc-directory [data-account-list]')){
            if(active==='/list/'+entry.dataset.accountList){
                one('.tc-dim',entry).prepend(el('strong','Active','tc-active-list'));
            }
        }
        const jump=one('#tc-account-create');
        if(jump){
            jump.hidden=false;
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
                status.textContent=file?'Checking backup…':'Creating list…';
                try{
                    const {createDevice}=await import(one('.tc-tools').dataset.device);
                    const id=await createDevice(form.elements.title.value.trim(),file);
                    location.assign('/list/device/'+encodeURIComponent(id));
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
        deviceLists(true).then(records => {
            if (!records.length) devices.replaceChildren(el('p','No lists saved on this device yet.','tc-dim'));
            else devices.replaceChildren(...records.map(record =>{
                const path='/list/device/'+encodeURIComponent(record.id);
                const item=link(path,record.name+(record.online?' · Finish sync':''));
                if(path===active)item.prepend(el('strong','Active','tc-active-list'));
                return item;
            }));
        }).catch(() => { /* Leave the recovery link available. */ });
    }
    const page = one('#tc-shopping, #tc-project')?.dataset;
    const listId = page?.list;
    const trip = page?.trip || '';
    if (listId) {
        // A classic editor can acquire a local draft after this page loads.
        document.addEventListener('submit',event=>{
            if(event.target.getAttribute('action')==='/market-beta/list/'+listId+'/project' && pendingLocalEdits()(listId)){
                event.preventDefault();
                location.assign('/list/'+listId+'?full=1'+trip);
            }
        });
        if (pendingLocalEdits()(listId)) {
            await helpers.checkCopies([listId],one('#tc-list-watch')?.dataset.doc);
            if (pendingLocalEdits()(listId)) {
                location.replace('/list/' + listId + '?full=1'+trip);
                return;
            }
        }
    }
    let queued;
    if (viewer && (one('#tc-shopping') || devices)) {
        try {
            const drafts=await import('./workspace-progress.js'+helpers.revision);
            if(listId) queued=drafts.enableProgress(helpers,viewer,listId);
            else drafts.progressDirectory(helpers,viewer);
        } catch { /* Network-only edits still work if the optional module is unavailable. */ }
    }
    function attachEditors() {
        if (!viewer) return;
        queued?.attachCopy();
        for(const form of all('form.tc-progress,form.tc-doc-progress')) enableCountShortcut(helpers,form);
        if (listId && one('#tc-adjust')) enableRowEditing(helpers,viewer,listId);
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
                        const next=new URL('/list/'+listId+'?status=saved'+trip,location.href);
                        if(location.pathname+location.search===next.pathname+next.search)location.reload();
                        else location.replace(next.href);
                    });
                }catch{importer.textContent='Retry import';}
                finally{importer.disabled=false;}
            });
        }
        const select=one('#tc-select-rows');
        const batch=one('#tc-multi');
        if (select && batch && one('dialog',batch)?.showModal) {
            select.hidden=false;
            const start=async()=>{
                select.disabled=true;
                try{
                    const [{selectRows},runtime] = await Promise.all([
                        import('./workspace-batch.js'+helpers.revision), import('./workspace-state.js'+helpers.revision),
                    ]);
                    selectRows(helpers,select,batch,runtime);
                    select.removeEventListener('click',start);
                }catch{
                    select.textContent='Retry selection';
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
                        acquired:input.valueAsNumber, quantity:Number(input.max)
                    };
                    if (queued?.offline(form,body)) return;
                } else {
                    const [kind,id] = form.elements.scope.value.split('-');
                    if (!input.value.trim()) { output.textContent = 'Enter a list name.'; input.focus(); return; }
                    url = '/api/v1/list/create' + viewerQuery;
                    body = {name:input.value.trim(), wdr_filter:{[kind]:Number(id)}};
                }
                submit.disabled = true;
                form.dataset.sending = 'true';
                output.textContent = 'Saving…';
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
                        location.assign('/list?status=created');
                    } else if (queued) {
                        if(await response.json()!==null)throw new Error();
                        queued.confirm(form,body);
                    } else location.reload();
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
    if (viewer && listId && one('#tc-list-room')) helpers.afterParse(async ()=>{
        let trip;
        if (queued && one('#tc-trip-data')) {
            try {
                const {enableTrips}=await import('./workspace-trip.js'+helpers.revision);
                trip=enableTrips(helpers,viewer,listId,queued);
            } catch { /* The server comparison and full trip editor remain usable. */ }
        }
        import('./workspace-collaboration.js'+helpers.revision)
            .then(({followList})=>followList(helpers,viewer,listId,attachEditors,trip))
            .catch(()=>{ /* The original snapshot and account forms stay usable. */ });
    });
    let revision = 0;
    const update = async () => {
        const version = ++revision;
        container.replaceChildren();
        if (!menu.open) return;
        const active = read(key);
        const links = [];
        const device = deviceLists().then(records => {
            for (const record of records) {
                links.push(['/list/device/' + encodeURIComponent(record.id), record.name, 'Device']);
            }
        });
        const account = async () => {
            if (!viewer) return;
            const response = await fetch('/api/v1/list?viewer=' + encodeURIComponent(viewer), { cache: 'no-store' });
            if (!response.ok) throw new Error('Lists unavailable');
            for (const row of await response.json()) {
                links.push(['/list/' + row.list.id, row.list.name, row.permission === 'Owner' ? 'Account' : 'Shared']);
            }
        };
        const state = await Promise.allSettled([device, account()]);
        if (version !== revision || !menu.open) return;
        links.sort(([a],[b]) => Number(b === active) - Number(a === active));
        for (const [path,title,scope] of links) {
            const a = link(path, title);
            a.append(el('small', path === active ? 'Active · ' + scope : scope));
            a.addEventListener('click', () => storageSet(key, path));
            container.append(a);
        }
        if (state.some(result => result.status === 'rejected')) {
            container.append(el('p','Some lists could not be loaded. Open Manage lists to retry.'));
        } else if (!links.length) {
            container.append(el('p','Create a list to track purchases on this device or across worlds.'));
        }
        one('#tc-count').textContent = links.length || '';
        if (viewer && /^\/list\/\d+$/.test(active) && links.some(([url]) => url === active)) {
            try {
                const response = await fetch('/api/v1' + active + '?viewer=' + encodeURIComponent(viewer), {cache:'no-store'});
                if (!response.ok) return;
                const [, rows] = await response.json();
                if (version !== revision || !menu.open) return;
                let acquired = 0, required = 0;
                for (const row of rows) {
                    const qty = Math.max(1, row.quantity ?? 1);
                    required += qty;
                    acquired += Math.min(qty, Math.max(0, row.acquired ?? 0));
                }
                container.firstElementChild?.after(el('p', acquired.toLocaleString() + ' / ' + required.toLocaleString() + ' units acquired online'));
            } catch { /* Names and editor links still work offline. */ }
        }
    };
    menu.addEventListener('toggle', update);
    if (menu.open) update();
}

// Only change the input. Keep the same explicit Save, validation, draft
// protection and offline/conflict handling as a count typed by the shopper.
function enableCountShortcut({one,el},form) {
    const input=one('input[type=number]',form);
    const item=one('th a',form.closest('tr')).textContent.trim();
    const name=item+(form.dataset.quality?' '+form.dataset.quality:'');
    const button=el('button','','tc-count-shortcut');
    button.type='button';
    const update=()=>{
        const dirty=input.value!==input.defaultValue;
        const done=input.defaultValue===input.max;
        form.classList.toggle('tc-count-edited',dirty);
        button.textContent=dirty?'Undo':done?'Reset':'Fill';
        const action=dirty?'Undo count edit for '+name:
            done?'Reset '+name+' to zero':'Fill '+name+' to '+input.max;
        button.title=action+(dirty?'':'. Press Save to confirm.');
        button.setAttribute('aria-label',button.title);
    };
    button.addEventListener('click',()=>{
        if(input.readOnly || form.dataset.sending || form.dataset.queued)return;
        input.value=input.value!==input.defaultValue ? input.defaultValue : input.defaultValue===input.max?'0':input.max;
        input.dispatchEvent(new Event('input',{bubbles:true}));
    });
    input.addEventListener('input',update);
    one('output',form).before(button);
    update();
}

// The row and account rendered in this tab must still match on submit.
function enableRowEditing({one,all,link,pendingLocalEdits},viewer,listId) {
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
            quantity.value = acquired.max = row.need;
            acquired.value = row.have;
            target.value = row.target;
            const hq = one('option[value=hq]',quality);
            hq.disabled = hq.hidden = ['plain','nq-only'].includes(row.quality);
            quality.value = row.quality === 'plain' ? '' : row.quality.split('-')[0];
            status.textContent = '';
            form.hidden = false;
            confirm.hidden = true;
            dialog.showModal();
            quantity.focus();
        });
    }
    quantity.addEventListener('input',()=>{ acquired.max = quantity.value; });
    const ask = one('#tc-remove-row');
    ask.addEventListener('click',()=>{
        form.hidden = true;
        confirm.hidden = false;
        keep.focus();
    });
    keep.addEventListener('click',()=>{
        form.hidden = false;
        confirm.hidden = true;
        ask.focus();
    });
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
            body:JSON.stringify({
                id:Number(row.row), list_id:Number(listId), item_id:Number(row.item),
                quantity:quantity.valueAsNumber, acquired:acquired.valueAsNumber,
                hq:quality.value ? quality.value === 'hq' : null,
                target_price:target.value ? target.valueAsNumber : null
            })
        };
        form.hidden = confirm.hidden = pending = true;
        status.textContent = deleting ? 'Removing…' : 'Saving…';
        try {
            const response = await fetch('/api/v1/list/item/'+path+'?'+query,options);
            if (response.status === 400) {
                status.replaceChildren('The row changed or requires the live workspace. ',link(location.href,'Reload and review.'));
                return;
            }
            if (!response.ok || response.redirected) throw new Error();
            location.reload();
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
