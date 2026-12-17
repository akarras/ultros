// Row identities and revision checks stay with the native form and server.
// A single Topcoat selection drives the checkboxes and the review dialog.
export function selectRows({one,all,el},start,form,{signal,effect,flush}) {
    if (!start.isConnected || !form.isConnected) return;
    const dialog = one('dialog',form);
    const master = one('#tc-select-page',form);
    const output = one('output',form);
    const action = form.elements.operation;
    const review = one('#tc-multi-review',form);
    const apply = one('[type=submit]',form);
    const hq = one('option[value=hq]',action);
    const list = one('#tc-shopping');
    const choice = one('#tc-line-choice',form).content.firstElementChild;
    const help = one('p',dialog);
    const quality = help.textContent;
    const active = signal(false);
    const selected = signal([]);
    const operation = signal(action.options[0]);
    const rows = all('.tc-shopping-items tbody tr[id^=tc-line-]',list).map(row => {
        const header = one('th',row);
        const label = one('a',header).textContent.trim()+' · '+one('td',row).textContent.trim();
        const check = document.importNode(choice,true);
        const box = one('input',check);
        box.setAttribute('aria-label','Select '+label);
        header.prepend(check);
        box.addEventListener('change',()=>selected.set(checked()));
        return {box,label,id:row.id.slice('tc-line-'.length),canHq:row.dataset.canHq==='true'};
    });
    const checked = () => rows.filter(({box})=>box.checked);
    const ids = items => items.map(item=>item.id).join(',');
    effect(()=>{
        const open = active();
        list.classList.toggle('tc-selecting',open);
        start.setAttribute('aria-expanded',String(open));
        start.textContent = open ? 'Stop selecting' : 'Select';
        start.setAttribute('aria-label',open ? 'Stop selecting' : 'Select items');
        form.hidden = !open;
    });
    effect(()=>{
        const items = selected();
        const option = operation();
        const blocked = items.some(item=>!item.canHq);
        if (hq) hq.disabled = blocked;
        const unavailable = option === hq && blocked;
        output.textContent = items.length+' selected'+(unavailable?' · Some items cannot be HQ.':'');
        master.checked = items.length === rows.length;
        master.indeterminate = items.length > 0 && !master.checked;
        review.disabled = !items.length || unavailable;
        const chosen = new Set(items);
        for (const row of rows) row.box.checked = chosen.has(row);
        one('h2',dialog).textContent = option.textContent+' · '+items.length+(items.length===1?' item':' items');
        help.textContent = option.dataset.help || quality;
        apply.textContent = option.textContent;
        apply.classList.toggle('tc-loss',option.value==='remove');
    });
    function toggle() {
        selected.set([]);
        action.selectedIndex = 0;
        operation.set(action.options[0]);
        active.set(!active());
        flush();
        (active() ? master : start).focus();
    }
    master.addEventListener('change',()=>selected.set(master.checked ? rows : []));
    action.addEventListener('change',()=>operation.set(action.selectedOptions[0]));
    start.addEventListener('click',toggle);
    one('#tc-multi-cancel',form).addEventListener('click',toggle);
    let reviewed;
    review.addEventListener('click',()=>{
        const items = selected();
        if (!items.length || review.disabled) return;
        one('ul',dialog).replaceChildren(...items.map(item=>el('li',item.label)));
        reviewed = {ids:ids(items),operation:operation().value};
        form.elements.selected.value = reviewed.ids;
        dialog.showModal();
    });
    one('#tc-multi-back',dialog).addEventListener('click',()=>dialog.close());
    form.addEventListener('submit',e=>{
        if (!dialog.open || e.submitter!==apply || apply.disabled || review.disabled ||
            !reviewed || reviewed.operation!==action.value || reviewed.ids!==ids(checked()) ||
            form.elements.selected.value!==reviewed.ids) {
            e.preventDefault();
            return;
        }
        apply.disabled = true;
    });
    dialog.addEventListener('close',()=>{
        if (dialog.open) return;
        apply.disabled = false;
        reviewed = null;
    });
    toggle();
}
