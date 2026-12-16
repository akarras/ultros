// The table is authoritative for the item, quality
// and calculated quantity. Server permissions are rechecked for each write.
export function enablePicker({one, all, el, link, read, storageSet, pendingLocalEdits, checkCopies}) {
    const dialog = one('#tc-add');
    const {viewer, readonly, device} = one('.tc-tools').dataset;
    if (!dialog?.showModal || readonly === 'true') return;
    const form = one('#tc-add-form');
    const status = one('#tc-add-status');
    const editor = one('#tc-editor');
    const title = one('#tc-add-title');
    const submit = one('button', form);
    const {destination, quantity, quality} = form.elements;
    const batch = one('#tc-batch');
    const entries = one('.tc-batch-items',batch);
    const key = 'ultros.workspace.active.' + (viewer || 'device');
    const localName = el('input','');
    localName.name='local-name';
    localName.maxLength=100;
    localName.placeholder='Shopping list';
    const newLabel=el('label','New device list');
    newLabel.append(localName);
    destination.closest('label').after(newLabel);
    const updateName=()=>{
        const creating=destination.value==='new-device';
        newLabel.hidden = localName.disabled = !creating;
        localName.required=creating;
    };
    destination.addEventListener('change',updateName);
    const localPath=id=>'/list/device/'+encodeURIComponent(id);
    const check = '?viewer=' + encodeURIComponent(viewer);
    let revision = 0;
    let pending = false;
    let selected = [];

    function configure(select, item) {
        const hq = one('option[value=hq]',select);
        const plain = ['plain','nq-only'].includes(item.quality);
        hq.disabled = hq.hidden = plain;
        select.value = item.quality === 'nq-only' ? 'nq' : item.quality === 'plain' ? '' : item.quality;
        if (select.selectedIndex < 0) select.selectedIndex = 0;
    }

    function review(items, bulk) {
        batch.hidden = !bulk;
        dialog.classList.toggle('tc-bulk',bulk);
        entries.replaceChildren();
        for (const control of [quantity,quality]) {
            control.parentElement.hidden = control.disabled = bulk;
        }
        if (!bulk) {
            quantity.value = String(items[0].quantity);
            configure(quality,items[0]);
            return [{item:items[0], count:quantity, grade:quality}];
        }
        return items.map(item=>{
            const row = el('div','','tc-add-row');
            const label = el('label','');
            const included = el('input','');
            included.type = 'checkbox';
            included.checked = true;
            label.append(included, el('span',item.name));
            const count = el('input','');
            count.type = 'number';
            count.min = '1';
            count.max = quantity.max;
            count.required = true;
            count.value = String(item.quantity);
            count.setAttribute('aria-label','Quantity of ' + item.name);
            const grade = quality.cloneNode(true);
            grade.removeAttribute('name');
            grade.disabled = false;
            configure(grade,item);
            grade.setAttribute('aria-label','Quality of ' + item.name);
            included.addEventListener('change',()=>{
                grade.disabled = count.disabled = !included.checked;
                submit.disabled = !one(':checked[type=checkbox]',batch);
            });
            row.append(label, count, grade);
            entries.append(row);
            return {item, count, grade};
        });
    }

    async function open(items, heading) {
        if (pending) {
            if (!dialog.open) dialog.showModal();
            return;
        }
        const version = ++revision;
        form.hidden = submit.disabled = true;
        title.textContent = heading || 'Add ' + items[0].name;
        editor.href = heading ? '/list' : items[0].href;
        editor.textContent = heading ? 'Create or manage lists →' : 'Create a list or use the full editor →';
        selected = review(items,!!heading);
        status.textContent = 'Loading your lists…';
        dialog.showModal();
        try {
            const [online,devices]=await Promise.allSettled([
                viewer ? fetch('/api/v1/list' + check, {cache:'no-store'}).then(r=>{
                    if(!r.ok || r.redirected) throw new Error();
                    return r.json();
                }) : [],
                device ? import('/static/guest-list-store.mjs').then(async store=>
                    JSON.parse(await store.guestListRecords()).filter(r=>!r.online && !r.error)) : []
            ]);
            if (version !== revision || !dialog.open) return;
            const candidates=(online.value||[]).filter(r=>['Owner','Write'].includes(r.permission));
            await checkCopies(candidates.map(r=>r.list.id));
            if (version !== revision || !dialog.open) return;
            const active=read(key);
            const local=pendingLocalEdits();
            const writable=candidates.filter(r=>!local(r.list.id));
            destination.replaceChildren(...writable.map(({list}) => new Option(
                list.name, String(list.id), false, active === '/list/' + list.id
            )));
            for(const row of devices.value||[]) destination.add(new Option(
                row.name+' · Device', row.id, false, active===localPath(row.id)
            ));
            if(device && devices.status==='fulfilled') destination.add(new Option('＋ New device list…','new-device'));
            if (!destination.options.length) {
                status.textContent = 'Use the full editor to create a list or sync saved changes.';
                return;
            }
            localName.value='';
            updateName();
            status.textContent=online.status==='rejected' ? 'Account lists unavailable. Check your sign-in.' :
                devices.status==='rejected' ? 'Device storage unavailable. Only online lists are shown.' :
                viewer ? 'Lists with pending edits open in the full editor.' : 'Saved in this browser. No account needed.';
            form.hidden = submit.disabled = false;
            destination.focus();
        } catch {
            if (version === revision) status.textContent = 'Unable to load lists. Reload the page to check your account.';
        }
    }

    form.addEventListener('submit', async event => {
        event.preventDefault();
        if (pending || submit.disabled || form.hidden) return;
        const local=destination.value.startsWith('device:') || destination.value==='new-device';
        const list = local ? 0 : Number(destination.value);
        let path = local ? '/list' : '/list/' + list;
        if (!local && (!viewer || !Number.isSafeInteger(list) || list<=0)) return;
        if (!local && pendingLocalEdits()(list)) {
            status.replaceChildren('This list now has a local copy. ', link(path,'Open the editor to sync.'));
            return;
        }
        const rows = selected.filter(({count})=>!count.disabled).map(({item,count,grade})=>({
            id:0, item_id:item.id, list_id:list, quantity:count.valueAsNumber,
            hq:grade.value ? grade.value === 'hq' : null, acquired:0, target_price:null
        }));
        if (!rows.length || !form.reportValidity()) return;
        const bulk = !batch.hidden;
        submit.disabled = pending = true;
        form.hidden = true;
        status.textContent = 'Saving…';
        try {
            if(local){
                const {addToDevice}=await import(device);
                if (destination.value!=='new-device') path=localPath(destination.value);
                const id=await addToDevice(destination.value,localName.value.trim(),rows,selected.map(({item})=>item));
                path=localPath(id);
                editor.href=path;
                editor.textContent='Open device list →';
            }else{
                const response = await fetch('/api/v1' + path + (bulk ? '/add/items' : '/add/item') + check, {
                    method:'POST', headers:{'Content-Type':'application/json'}, body:JSON.stringify(bulk ? rows : rows[0])
                });
                if (!response.ok || response.redirected) throw new Error();
            }
            storageSet(key, path);
            if (location.pathname === path) {
                const url = new URL(location.href);
                url.searchParams.delete('q');
                url.hash = 'tc-shopping';
                location.replace(url);
                return;
            }
            const what = bulk ? rows.length + (rows.length === 1 ? ' item' : ' items') :
                rows[0].quantity + ' × ' + selected[0].item.name;
            status.replaceChildren('Added ' + what + '. ', link(path, 'View list →'));
        } catch (error) {
            if (local && error.code==='project') {
                status.replaceChildren('This list includes a crafting project. ', link(path+'?full=1','Open the project editor.'));
                return;
            }
            // An interrupted response may still have committed. Never retry a delta automatically.
            status.replaceChildren('Couldn’t confirm the addition. ', link(path, 'Check your list before retrying.'));
        } finally {
            pending = false;
            if (dialog.open) one('a', status)?.focus();
        }
    });
    return open;
}
