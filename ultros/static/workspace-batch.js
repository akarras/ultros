// Loaded only when a shopper starts selecting rows. The server derives
// quantities and quality from those row ids under the reviewed document version.
export function selectRows({one,all,el},start,form){
    if(!start.isConnected || !form.isConnected)return;
    const dialog=one('dialog',form);
    const master=one('#tc-select-page',form);
    const output=one('output',form);
    const action=form.elements.operation;
    const review=one('#tc-multi-review',form);
    const apply=one('[type=submit]',form);
    const hq=one('option[value=hq]',action);
    const list=one('#tc-shopping');
    const rows=all('.tc-shopping-items tbody tr[id^=tc-line-]',list).map(row=>{
        const header=one('th',row);
        const label=one('a',header).textContent.trim()+' · '+one('td',row).textContent.trim();
        const choice=el('label','','tc-line-check');
        const box=el('input','');
        box.type='checkbox';
        box.setAttribute('aria-label','Select '+label);
        choice.append(box);
        header.prepend(choice);
        box.addEventListener('change',update);
        return {row,box,label,id:row.id.slice('tc-line-'.length)};
    });

    const selected=()=>rows.filter(({box})=>box.checked);
    function update(){
        const items=selected();
        if(hq)hq.disabled=items.some(({row})=>row.dataset.canHq!=='true');
        const unavailable=action.selectedOptions[0]?.disabled;
        output.textContent=items.length+' selected'+(unavailable?' · Some items cannot be HQ.':'');
        master.checked=items.length===rows.length;
        master.indeterminate=items.length>0 && !master.checked;
        review.disabled=!items.length || unavailable;
    }
    master.addEventListener('change',()=>{
        for(const {box} of rows)box.checked=master.checked;
        update();
    });
    action.addEventListener('change',update);
    const toggle=()=>{
        const open=form.hidden;
        list.classList.toggle('tc-selecting',open);
        start.setAttribute('aria-expanded',String(open));
        start.textContent=open?'Stop selecting':'Select';
        start.setAttribute('aria-label',open?'Stop selecting':'Select items');
        form.hidden=!open;
        for(const {box} of rows)box.checked=false;
        if(open){
            action.selectedIndex=0;
            update();
            master.focus();
        }else start.focus();
    };
    start.addEventListener('click',toggle);
    one('#tc-multi-cancel',form).addEventListener('click',toggle);
    const hints={
        done:'Set each selected row to the requested amount. Extra purchases are kept.',
        clear:'Reset the purchased amount to zero on each selected row. This affects everyone on the list.',
        remove:'Remove these items, including their targets and purchase progress, for everyone on this list.'
    };
    review.addEventListener('click',()=>{
        const items=selected();
        if(!items.length || review.disabled)return;
        const operation=action.selectedOptions[0].textContent;
        one('h2',dialog).textContent=operation+' · '+items.length+(items.length===1?' item':' items');
        one('p',dialog).textContent=hints[action.value]||
            'Update the quality of these items. Matching entries will merge their quantities and purchases.';
        one('ul',dialog).replaceChildren(...items.map(item=>el('li',item.label)));
        form.elements.selected.value=items.map(item=>item.id).join(',');
        apply.textContent=operation;
        apply.classList.toggle('tc-loss',action.value==='remove');
        dialog.showModal();
    });
    one('#tc-multi-back',dialog).addEventListener('click',()=>dialog.close());
    form.addEventListener('submit',e=>{
        if(!dialog.open || e.submitter!==apply || apply.disabled ||
            form.elements.selected.value!==selected().map(i=>i.id).join(',')){
            e.preventDefault();
            return;
        }
        apply.disabled=true;
    });
    dialog.addEventListener('close',()=>{apply.disabled=false;});
    toggle();
}
