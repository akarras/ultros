// Shared by the online and device editors. Only names are sent to the
// catalog. Quantities and the pasted text stay in the browser until Save.
const limit=2147483647;

export function parse(text){
    if(text.length>65536)throw Error('Split this text into smaller imports.');
    let skipped=0,breakdown=false;
    const needs=new Map();
    for(const [index,raw] of text.split(/\r?\n/).entries()){
        const line=raw.trim();
        if(!line || /^[=\-]+$/.test(line))continue;
        if(/^(furniture|dyes):?$/i.test(line)){breakdown=false;continue;}
        // Undyed furniture also repeats in this block, without parentheses.
        if(/^furniture\s*\(with dye\):?$/i.test(line)){breakdown=true;continue;}
        if(breakdown || line.includes('(')){skipped++;continue;}
        const match=line.match(/^([^:]+):\s*(\d+)$/);
        const name=match?.[1].trim();
        const count=Number(match?.[2]);
        if(!name || name.length>160 || !Number.isSafeInteger(count) || count<1 || count>limit)
            throw Error('Check line '+(index+1)+'. Use an item name, a colon and a positive whole number.');
        const key=name.toLowerCase();
        const row=needs.get(key)||{name,quantity:0};
        row.quantity+=count;
        if(row.quantity>limit)throw Error('Quantity too large on line '+(index+1)+'.');
        needs.set(key,row);
        if(needs.size>512)throw Error('Import up to 512 different names at a time.');
    }
    if(!needs.size)throw Error('No items found. Paste the furniture and dye sections above the combined breakdown.');
    return {rows:[...needs.values()],skipped};
}

export function combine(rows,matches){
    if(!Array.isArray(matches) || matches.length!==rows.length)throw Error('The catalog response was incomplete.');
    const items=new Map(),unknown=[];
    for(const [i,item] of matches.entries()){
        if(!item || !Number.isSafeInteger(item.id) || item.id<=0){
            unknown.push(rows[i].name);
            continue;
        }
        const next=items.get(item.id)||{...item,quantity:0};
        next.quantity+=rows[i].quantity;
        if(next.quantity>limit)throw Error('Reduce the total quantity of '+next.name+'.');
        items.set(next.id,next);
    }
    if(unknown.length)throw Error('Check these names before importing — '+unknown.slice(0,5).join(', ')+
        (unknown.length>5?' and '+(unknown.length-5)+' more.':'.'));
    return [...items.values()];
}

const el=(tag,text)=>{
    const node=document.createElement(tag);
    if(text)node.textContent=text;
    return node;
};
let styles;
function loadStyles(){
    if(!styles){
        const css=el('link');
        css.rel='stylesheet';
        css.href=new URL('./workspace-import.css'+new URL(import.meta.url).search,import.meta.url);
        styles=new Promise(resolve=>{css.onload=css.onerror=resolve;});
        document.head.append(css);
    }
    return styles;
}

export async function openImport(trigger,save){
    await loadStyles();
    if(!trigger.isConnected)return;
    const host=trigger.closest('#tc-shopping,#tc-device');
    const dialog=el('dialog');
    dialog.id='tc-import';
    dialog.setAttribute('aria-labelledby','tc-import-label');
    // Fixed template only. Catalog names, paste contents and errors are text.
    dialog.innerHTML=`
        <div class="tc-title"><h2 id="tc-import-label">Import items</h2>
            <button type="button" class="tc-view-button" data-close>Cancel</button>
        </div>
        <form class="tc-controls" data-source>
            <label>Paste a MakePlace list or one item per line
                <textarea required maxlength="65536" rows="7" spellcheck="false"
                    placeholder="Eastern Indoor Pond: 2&#10;Ruby Red Dye: 7"></textarea>
            </label>
            <p>Include Furniture and Dyes. Skip the combined breakdown. Only item names are sent for matching.</p>
            <button type="submit">Preview items</button>
        </form>
        <form class="tc-controls" data-preview hidden>
            <p>Quantities add to existing rows. Review the amounts or uncheck items to leave them out.</p>
            <div class="tc-preview-rows"></div>
            <button type="button" data-back>Back to text</button>
            <button type="submit">Add to list</button>
        </form>
        <output role="status"></output>`;
    host.append(dialog);
    const one=s=>dialog.querySelector(s);
    const source=one('[data-source]'),preview=one('[data-preview]');
    const close=one('[data-close]'),back=one('[data-back]');
    const submit=one('[data-preview] [type=submit]');
    const text=one('textarea'),status=one('output');
    const container=one('.tc-preview-rows');
    let entries=[],skipped=0,saving=false;
    const controller=new AbortController();
    function update(){
        const selected=entries.filter(e=>e.include.checked);
        submit.disabled=!selected.length;
        const total=selected.reduce((sum,e)=>sum+(e.qty.valueAsNumber||0),0);
        status.textContent=selected.length+' selected · '+total.toLocaleString()+' units'+
            (skipped?' · Skipped '+skipped+' breakdown lines.':'');
    }
    source.onsubmit=async event=>{
        event.preventDefault();
        const button=one('[data-source] button');
        if(button.disabled)return;
        text.readOnly=button.disabled=true;
        status.textContent='Checking names…';
        try{
            const parsed=parse(text.value);
            const result=await fetch('/market-beta/list/matches',{
                method:'POST',cache:'no-store',redirect:'error',signal:controller.signal,
                headers:{'Content-Type':'application/json'},body:JSON.stringify(parsed.rows.map(row=>row.name))
            }).catch(()=>null);
            if(!result?.ok)throw Error('Couldn’t check names. Check your connection or split the list into smaller parts.');
            const items=combine(parsed.rows,await result.json());
            if(!dialog.open)return;
            skipped=parsed.skipped;
            container.replaceChildren();
            entries=items.map(item=>{
                const line=el('div'),include=el('input'),label=el('label'),qty=el('input');
                include.type='checkbox';
                include.checked=true;
                const name=el('span',item.name);
                if(!item.market)name.append(el('small','Not on the market board'));
                label.append(include,name);
                qty.type='number';qty.min='1';qty.max=String(limit);qty.required=true;
                qty.value=String(item.quantity);
                qty.setAttribute('aria-label','Quantity of '+item.name);
                include.onchange=()=>{qty.disabled=!include.checked;update();};
                qty.oninput=update;
                line.append(label,qty);
                container.append(line);
                return {item,include,qty};
            });
            preview.hidden=false;
            source.hidden=true;
            update();
            entries[0].include.focus();
        }catch(error){
            status.textContent=error.message;
            text.focus();
        }finally{button.disabled=text.readOnly=false;}
    };
    back.onclick=()=>{
        preview.hidden=true;
        source.hidden=false;
        status.textContent='';
        text.focus();
    };
    preview.onsubmit=async event=>{
        event.preventDefault();
        if(saving || submit.disabled || preview.hidden)return;
        const selected=entries.filter(e=>e.include.checked);
        if(!selected.length)return;
        saving=submit.disabled=back.disabled=close.disabled=true;
        container.inert=true;
        status.textContent='Adding items…';
        try{
            await save(selected.map(({item,qty})=>({
                id:0,list_id:0,item_id:item.id,quantity:qty.valueAsNumber,acquired:0,hq:null,target_price:null
            })),selected.map(e=>e.item));
            dialog.close();
        }catch(error){
            // An interrupted write may have committed. Never blindly repeat it.
            status.textContent=error.message;
            close.disabled=false;
            close.textContent='Close';
            close.focus();
        }finally{saving=false;}
    };
    close.onclick=()=>dialog.close();
    dialog.oncancel=e=>{if(saving)e.preventDefault();};
    dialog.onclose=()=>{controller.abort();dialog.remove();if(trigger.isConnected)trigger.focus();};
    dialog.showModal();
    text.focus();
}
