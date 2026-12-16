// Loaded only with the Save project section open. Never read or upload
// a document to populate the destination menu.
export async function deviceTarget({one,el},host,editorURL){
    const request=JSON.parse(host.dataset.craftRequest);
    const {guestListRecords}=await import('/static/guest-list-store.mjs');
    const records=JSON.parse(await guestListRecords()).filter(row=>!row.online&&!row.error);
    const form=el('form','','tc-controls');
    form.id='tc-device-save';
    const label=el('label','Device list');
    const list=el('select','');
    list.name='destination';
    list.add(new Option('＋ New device list','new-device'));
    for(const {id,name} of records)list.add(new Option(name,id));
    label.append(list);
    const title=el('label','New list name');
    const name=el('input','');
    name.name='title';
    name.autocomplete='off';
    name.maxLength=100;
    name.value=one('h1',one('#tc-page'))?.textContent.trim().slice(0,100)||'Crafting project';
    title.append(name);
    list.onchange=()=>{
        title.hidden=name.disabled=list.value!=='new-device';
        name.required=!title.hidden;
    };
    list.onchange();
    const save=el('button','Save on device');
    save.type='submit';
    const status=el('output','');
    status.setAttribute('role','status');
    form.append(label,title,save,status);
    form.onsubmit=async event=>{
        event.preventDefault();
        if(save.disabled)return;
        if(!title.hidden&&!name.value.trim()){name.focus();return;}
        save.disabled=list.disabled=name.disabled=true;
        status.textContent='Preparing recipes…';
        try{
            const {addProject}=await import(editorURL);
            const id=await addProject(list.value,name.value.trim(),request);
            status.textContent='Saved';
            location.assign('/list/device/'+encodeURIComponent(id));
        }catch(error){
            status.textContent=error.code==='conflict'?'The list changed in another tab. Reload before adding the project.':
                'Couldn’t save this project. Check the connection and browser storage, then try again.';
            save.disabled=list.disabled=false;
            list.onchange();
        }
    };
    const count=request.targets.reduce((sum,t)=>sum+t.count,0);
    host.replaceChildren(el('p','Save '+count.toLocaleString('en')+' finished '+(count===1?'item':'items')+
        ' in this browser. Recipe options apply to the whole list. Private inventory and purchase checkmarks stay in this tab.','tc-dim'),form);
}
