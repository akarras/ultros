// Shared by the online and device editors. Only names are sent to the
// catalog. Quantities and the pasted text stay in the browser until Save.
const i18n = () => globalThis.__ultrosI18n;
const loc = () => i18n()?.locale?.() || (typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en';
const bcp = () => i18n()?.bcp47?.() || (loc() === 'cn' ? 'zh-Hans' : loc() === 'tc' ? 'zh-Hant' : loc());
const fmtNum = (n, opts) => i18n()?.fmtNum ? i18n().fmtNum(n, opts) : new Intl.NumberFormat(bcp(), opts).format(n);
const t = (key, fallback, vars) => i18n()?.t ? i18n().t(key, vars, fallback) : fallback;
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
        // Localized item names can include a colon, e.g. カララント:ルビーレッド.
        // Only the final separator introduces the requested count.
        const match=line.match(/^(.+):\s*(\d+)$/);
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

export function confirmedRow({item,qty}){
    // Match Classic MakePlace. Both editors merge by item and quality.
    return {id:0,list_id:0,item_id:item.id,quantity:qty.valueAsNumber,acquired:0,hq:false,target_price:null};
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
    const revision=new URL(import.meta.url).search;
    const controlUrl=new URL('./workspace-controls/import.html'+revision,import.meta.url);
    if(loc()!=='en')controlUrl.searchParams.set('lang',loc());
    const [runtime,response]=await Promise.all([
        import('./workspace-runtime.js'+revision),
        fetch(controlUrl,{redirect:'error'}),
        loadStyles(),
    ]);
    const dialog=document.importNode(await runtime.template(response,'tc-import'),true);
    if(!trigger.isConnected)return;
    const host=trigger.closest('#tc-shopping,#tc-device');
    const controller=new AbortController();
    runtime.mount(dialog,controller.signal);
    host.append(dialog);
    const one=s=>dialog.querySelector(s);
    const source=one('[data-source]'),preview=one('[data-preview]');
    const close=one('[data-close]'),back=one('[data-back]');
    const submit=one('[data-preview] [type=submit]');
    const text=one('textarea'),status=one('output');
    const container=one('.tc-preview-rows');
    let entries=[],skipped=0,saving=false;
    const rowTemplate=one('#tc-import-row').content.firstElementChild;
    let rows;
    function phase(value) {
        runtime.send(source,'phase',value);
        runtime.flush();
    }
    function update(){
        const selected=entries.filter(e=>e.include.checked);
        runtime.send(preview,'selection',selected.length);
        const total=selected.reduce((sum,e)=>sum+(e.qty.valueAsNumber||0),0);
        const unitLabel=loc()==='en'?'units':t('units','Units');
        status.textContent=fmtNum(selected.length)+' selected · '+fmtNum(total)+' '+unitLabel+
            (skipped?' · Skipped '+fmtNum(skipped)+' breakdown lines.':'');
    }
    source.onsubmit=async event=>{
        event.preventDefault();
        const button=one('[data-source] button');
        if(button.disabled)return;
        phase('checking');
        status.textContent=loc()==='en'?'Checking names…':t('loading','Loading…');
        try{
            const parsed=parse(text.value);
            const matchUrl='/market-beta/list/matches'+(loc()!=='en'?'?lang='+encodeURIComponent(loc()):'');
            const result=await fetch(matchUrl,{
                method:'POST',cache:'no-store',redirect:'error',signal:controller.signal,
                headers:{'Content-Type':'application/json'},body:JSON.stringify(parsed.rows.map(row=>row.name))
            }).catch(()=>null);
            if(!result?.ok)throw Error('Couldn’t check names. Check your connection or split the list into smaller parts.');
            const items=combine(parsed.rows,await result.json());
            if(!dialog.open)return;
            skipped=parsed.skipped;
            rows?.abort();
            rows=new AbortController();
            container.replaceChildren();
            entries=items.map(item=>{
                const line=document.importNode(rowTemplate,true);
                runtime.mount(line,rows.signal);
                const [include,qty]=line.querySelectorAll('input');
                const name=line.querySelector('span');
                name.textContent=item.name;
                if(!item.market)name.append(el('small','Not on the market board'));
                qty.value=String(item.quantity);
                qty.setAttribute('aria-label','Quantity of '+item.name);
                include.onchange=update;
                qty.oninput=update;
                container.append(line);
                return {item,include,qty};
            });
            update();
            phase('review');
            entries[0].include.focus();
        }catch(error){
            phase('paste');
            status.textContent=error.message;
            text.focus();
        }
    };
    back.onclick=()=>{
        runtime.flush();
        status.textContent='';
        text.focus();
    };
    preview.onsubmit=async event=>{
        event.preventDefault();
        if(saving || submit.disabled || preview.hidden)return;
        const selected=entries.filter(e=>e.include.checked);
        if(!selected.length)return;
        saving=true;
        phase('saving');
        status.textContent=loc()==='en'?'Adding items…':t('adding','adding…');
        try{
            await save(selected.map(confirmedRow),selected.map(e=>e.item));
            dialog.close();
        }catch(error){
            // An interrupted write may have committed. Never blindly repeat it.
            status.textContent=error.message;
            phase('failed');
            close.focus();
        }finally{saving=false;}
    };
    close.onclick=()=>dialog.close();
    dialog.oncancel=e=>{if(saving)e.preventDefault();};
    dialog.onclose=()=>{rows?.abort();controller.abort();dialog.remove();if(trigger.isConnected)trigger.focus();};
    dialog.showModal();
    text.focus();
}
