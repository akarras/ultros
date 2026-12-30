// The table is authoritative for the item, quality
// and calculated quantity. Server permissions are rechecked for each write.
const i18n = () => globalThis.__ultrosI18n;
const loc = () => i18n()?.locale?.() || (typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en';
const bcp = () => i18n()?.bcp47?.() || (loc() === 'cn' ? 'zh-Hans' : loc() === 'tc' ? 'zh-Hant' : loc());
const fmtNum = (n, opts) => i18n()?.fmtNum ? i18n().fmtNum(n, opts) : new Intl.NumberFormat(bcp(), opts).format(n);
const t = (key, fallback, vars) => i18n()?.t ? i18n().t(key, vars, fallback) : fallback;
export function enablePicker({one, link, read, storageSet, pendingLocalEdits, checkCopies, slot, template, runtime}) {
    const dialog = document.importNode(template, true);
    const {viewer, readonly, device} = one('.tc-tools').dataset;
    if (!dialog.showModal || readonly === 'true') throw new Error('Picker unavailable');
    const {mount, send, flush} = runtime;
    mount(dialog);
    // The slot also marks every server-rendered add button as ready.
    slot.after(dialog);
    const form = one('#tc-add-form', dialog);
    const status = one('#tc-add-status', dialog);
    const editor = one('#tc-editor', dialog);
    const editorLabel = editor.textContent;
    const english = loc() === 'en';
    const title = one('#tc-add-title', dialog);
    const submit = one('button', form);
    const {destination, quantity, quality} = form.elements;
    const localName = form.elements['local-name'];
    const batch = one('#tc-batch', dialog);
    const entries = one('.tc-batch-items', batch);
    const rowTemplate = one('#tc-add-row-template', dialog).content.firstElementChild;
    const key = 'ultros.workspace.active.' + (viewer || 'device');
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

    let rows;
    dialog.addEventListener('close',()=>{
        if (!dialog.open) rows?.abort();
    });
    batch.addEventListener('change', event => {
        if (event.target.type === 'checkbox') send(batch, 'selection', one('input:checked', batch) ? 1 : 0);
    });
    function review(items, bulk) {
        rows?.abort();
        entries.replaceChildren();
        if (!bulk) {
            quantity.value = String(items[0].quantity);
            configure(quality,items[0]);
            return [{item:items[0], count:quantity, grade:quality}];
        }
        rows = new AbortController();
        // Only Scrip Sources supplies per-craft amounts. Other batches already
        // include their requested output quantity or workshop shortfall.
        const scrip = one('#tc-scrip-crafts');
        let crafts;
        if (scrip) {
            const label = document.importNode(scrip.content.firstElementChild, true);
            entries.append(label);
            crafts = one('input', label);
        }
        return items.map(item=>{
            const row = document.importNode(rowTemplate, true);
            mount(row, rows.signal);
            one('span', row).textContent = item.name;
            const count = one('input[type=number]', row);
            count.value = String(item.quantity);
            count.setAttribute('aria-label',(english ? 'Quantity of ' : batch.dataset.quantity + ' · ') + item.name);
            if (crafts) {
                const included = one('input[type=checkbox]', row);
                const {signal} = rows;
                count.max = crafts.max;
                let overridden = false;
                const scale = () => {
                    const n = crafts.valueAsNumber;
                    if (!overridden && included.checked && Number.isInteger(n) && n >= 1 && n <= crafts.max) {
                        count.value = String(Math.min(count.max, item.quantity * n));
                    }
                };
                count.addEventListener('input', () => { overridden = true; }, {signal, once:true});
                crafts.addEventListener('input', scale, {signal});
                included.addEventListener('change', scale, {signal});
            }
            const grade = one('select', row);
            configure(grade,item);
            grade.setAttribute('aria-label',(english ? 'Quality of ' : batch.dataset.quality + ' · ') + item.name);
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
        send(form, 'mode', '');
        flush();
        title.textContent = heading || t('add','Add') + ' ' + items[0].name;
        editor.href = heading ? '/list' : items[0].href;
        editor.textContent = heading && english ? 'Create or manage lists →' : editorLabel;
        selected = review(items,!!heading);
        status.textContent = loc()==='en' ? 'Loading your lists…' : t('loading','Loading…');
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
                row.name+' · '+(english ? 'Device' : destination.dataset.deviceSaved), row.id, false, active===localPath(row.id)
            ));
            if(device && devices.status==='fulfilled') destination.add(new Option(
                english ? '＋ New device list…' : '＋ '+destination.dataset.deviceNew+'…','new-device'
            ));
            if (!destination.options.length) {
                status.textContent = 'Use the full editor to create a list or sync saved changes.';
                return;
            }
            localName.value='';
            destination.dispatchEvent(new Event('change'));
            status.textContent=online.status==='rejected' ? 'Account lists unavailable. Check your sign-in.' :
                devices.status==='rejected' ? 'Device storage unavailable. Only online lists are shown.' :
                viewer ? 'Lists with pending edits open in the full editor.' :
                english ? 'Saved in this browser. No account needed.' : destination.dataset.deviceSaved;
            send(form, 'mode', heading ? 'batch' : 'single');
            flush();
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
        pending = true;
        send(form, 'mode', '');
        status.textContent = loc()==='en' ? 'Saving…' : t('adding','adding…');
        try {
            if(local){
                const {addToDevice}=await import(device);
                if (destination.value!=='new-device') path=localPath(destination.value);
                const id=await addToDevice(destination.value,localName.value.trim(),rows,selected.map(({item})=>item));
                path=localPath(id);
                editor.href=path;
                editor.textContent=t('open_device','Open device list')+' →';
            }else{
                const response = await fetch('/api/v1' + path + (bulk ? '/add/items' : '/add/item') + check, {
                    method:'POST', headers:{'Content-Type':'application/json'}, body:JSON.stringify(bulk ? rows : rows[0])
                });
                if (!response.ok || response.redirected) throw new Error();
            }
            storageSet(key, path);
            if (location.pathname === path) {
                // The cart's Clear link also resolves legacy buy bookmarks.
                const url = new URL(one('#tc-clear-item-search')?.href || location.href);
                url.searchParams.delete('q');
                url.hash = 'tc-shopping';
                location.replace(url);
                return;
            }
            const what = bulk ? fmtNum(rows.length) + (rows.length === 1 ? ' item' : ' items') :
                fmtNum(rows[0].quantity) + ' × ' + selected[0].item.name;
            status.replaceChildren(
                loc()==='en' ? 'Added ' + what + '. ' : t('added_toast','Added to list!') + ' ' + what + ' · ',
                link(path, loc()==='en' ? 'View list →' : t('lists','Lists') + ' →')
            );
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
