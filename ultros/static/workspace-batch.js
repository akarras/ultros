// Only the browser can set indeterminate, move focus or open a modal.
// Topcoat binds the selection summary, quality rules and review controls.
export function selectRows({one,all,el},start,form,{send,flush}) {
    if (!start.isConnected || !form.isConnected) return;
    const dialog = one('dialog',form);
    const master = one('#tc-select-page',form);
    const action = form.elements.operation;
    const review = one('#tc-multi-review',form);
    const apply = one('[type=submit]',form);
    const rows = all('#tc-shopping .tc-line-check input');
    const checked = () => rows.filter(box=>box.checked);
    const ids = items => items.map(box=>box.value).join(',');
    function update() {
        const items = checked();
        send(form,'selection',items.length);
        send(form,'blocked',items.some(box=>box.closest('tr').dataset.canHq!=='true'));
        master.checked = items.length === rows.length;
        master.indeterminate = items.length > 0 && !master.checked;
    }
    function toggle() {
        for (const box of rows) box.checked=false;
        master.indeterminate=master.checked=false;
        action.selectedIndex=0;
        send(start,'selecting','');
        flush();
        (form.hidden ? start : master).focus();
    }
    for (const box of rows) box.addEventListener('change',update);
    master.addEventListener('change',()=>{
        for (const box of rows) box.checked=master.checked;
        update();
    });
    start.addEventListener('click',toggle);
    one('#tc-multi-cancel',form).addEventListener('click',toggle);
    let reviewed;
    review.addEventListener('click',()=>{
        const items = checked();
        if (!items.length || review.disabled) return;
        one('ul',dialog).replaceChildren(...items.map(box=>el('li',one('.tc-sr span',box.parentElement).textContent)));
        reviewed = {ids:ids(items),operation:action.value};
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
