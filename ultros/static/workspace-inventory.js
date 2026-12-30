// The classic editor owns this format. Never replace unreadable data with
// an empty object. A saved count is shared by NQ and HQ ingredients.
const i18n = () => globalThis.__ultrosI18n;
const loc = () => i18n()?.locale?.() || (typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en';
const bcp = () => i18n()?.bcp47?.() || (loc() === 'cn' ? 'zh-Hans' : loc() === 'tc' ? 'zh-Hant' : loc());
const fmtNum = (n, opts) => i18n()?.fmtNum ? i18n().fmtNum(n, opts) : new Intl.NumberFormat(bcp(), opts).format(n);
const t = (key, fallback, vars) => i18n()?.t ? i18n().t(key, vars, fallback) : fallback;
const key = 'ultros.craft.on_hand.v1';
const permission = 'ultros.stock.pricing.v1';
const max = 2147483647;
const pageSize = 40;
const one = (selector,root=document) => root.querySelector(selector);
function el(tag,text,cls) {
    const node=document.createElement(tag);
    if(text!==undefined)node.textContent=text;
    if(cls)node.className=cls;
    return node;
}
function control(text,action) {
    const node=el('button',text);
    node.type='button';
    node.addEventListener('click',action);
    return node;
}

export function counts(raw) {
    const data=JSON.parse(raw??'{}');
    if(!data || typeof data!=='object' || Array.isArray(data))throw new Error('Bad inventory');
    for(const [item,qty] of Object.entries(data)){
        if(!/^[1-9]\d*$/.test(item)||Number(item)>max||!Number.isInteger(qty)||qty<0||qty>max){
            throw new Error('Bad inventory');
        }
        if(!qty)delete data[item];
    }
    return data;
}

// A different tab can adjust another material while this dialog is open.
// Compare only the rows that this user actually changed.
export function mergeChanges(saved,initial,changes) {
    const next={...saved};
    for(const [id,qty] of changes){
        if((saved[id]||0)!==(initial[id]||0)&&(saved[id]||0)!==qty)return null;
        if(qty)next[id]=qty;
        else delete next[id];
    }
    return next;
}

export function read(){return counts(localStorage.getItem(key));}
export function allowed(){try{return sessionStorage.getItem(permission)==='1';}catch{return false;}}
function permit(value){
    try{
        if(value)sessionStorage.setItem(permission,'1');
        else sessionStorage.removeItem(permission);
    }catch{/* A single calculation remains available. */}
}

let ready;
function loadStyles() {
    if (!one('link[data-stock-style]')) {
        const css=el('link');
        css.rel='stylesheet';
        css.dataset.stockStyle='true';
        css.href=new URL('./workspace-inventory.css'+new URL(import.meta.url).search,import.meta.url);
        ready=new Promise(resolve=>{css.onload=css.onerror=resolve;});
        document.head.append(css);
    }
    return ready;
}
let stockControls, stockLocale;
async function stockDialog(){
    const lang = loc();
    if (stockLocale !== lang) stockControls = null;
    if (stockControls) await loadStyles();
    const rev = new URL(import.meta.url).search;
    const controlUrl = new URL('./workspace-controls/stock.html' + rev, import.meta.url);
    if (lang !== 'en') controlUrl.searchParams.set('lang', lang);
    stockLocale = lang;
    stockControls ??= Promise.all([
        import('./workspace-runtime.js'+rev),
        fetch(controlUrl,{redirect:'error'}),
        loadStyles(),
    ]).then(async ([runtime,response])=>({
        runtime, template:await runtime.template(response,'tc-stock-dialog'),
    })).catch(error=>{ stockControls = null; throw error; });
    const {runtime,template} = await stockControls;
    if(one('.tc-stock-dialog'))return;
    const dialog=document.importNode(template,true);
    const life=new AbortController();
    runtime.mount(dialog,life.signal);
    dialog.addEventListener('click',event=>{
        if(event.target.closest('[data-close]'))dialog.close();
    });
    dialog.addEventListener('close',()=>{life.abort();dialog.remove();},{once:true});
    one('#ultros-workspace').append(dialog);
    return {dialog,runtime};
}

const unavailable='Could not read the quantities saved in this browser. Nothing was changed.';
export async function edit(button) {
    const panel=await stockDialog();
    if(!panel)return;
    const {dialog,runtime:{send}}=panel;
    const menu=button.closest('.tc-dock');
    if (menu) {
        menu.open=false;
        one('summary',menu).focus();
    }
    const form=one('form',dialog);
    let data;
    try {data=read();} catch {form.replaceWith(el('p',unavailable));dialog.showModal();return;}
    const ids=Object.keys(data);
    const changes=new Map(),known=new Map();
    const item=Number(button.dataset.stockOpen);
    const hasItem=Number.isInteger(item)&&item>0;
    if (hasItem) {
        const pos=ids.indexOf(String(item));
        if(pos>=0)ids.splice(pos,1);
        ids.unshift(String(item));
        const overview=one('#overview');
        if(overview?.dataset.item===String(item))known.set(String(item),overview.dataset.name);
        if(button.dataset.label)known.set(String(item),button.dataset.label);
    }
    const status=one('[role=status]',form);
    const search=one('input[type=search]',form);
    const list=one('.tc-stock-rows',form);
    const pager=one('nav',form);
    const rowTemplate=one('#tc-stock-row',dialog).content.firstElementChild;
    send(form,'permitted',allowed());
    one('[data-stop]',form).addEventListener('click',()=>{
        permit(false);
        if(one('#tc-stock-results')){
            location.assign(one('#tc-stock-scan a:not([data-stock-start])').href);
        }else{
            resetEstimate();
            dialog.close();
        }
    });
    dialog.showModal();
    let page=0, serial=0, request, timer;
    const labelFor=id=>known.get(id)||t('item','Item')+' #'+id;
    function row(id){
        const label=document.importNode(rowTemplate,true);
        one('img',label).src='/static/itemicon/'+id+'?size=Small';
        one('span',label).textContent=labelFor(id);
        const field=one('input',label);
        field.dataset.item=id;
        field.value=String(changes.get(id)??data[id]??'');
        field.addEventListener('input',()=>{
            const amount=field.validity.valid?Number(field.value):NaN;
            if(amount===(data[id]||0))changes.delete(id);
            else changes.set(id,amount);
            send(status,'changes',changes.size||'');
        });
        return label;
    }
    async function render(focus=false) {
        const index=++serial;
        request?.abort();
        request=new AbortController();
        const signal=request.signal;
        const query=search.value.trim().toLowerCase();
        send(pager,'pages','');
        const visible=ids.slice(page*pageSize,(page+1)*pageSize);
        try{
            if(query.length>=2){
                const searchUrl='/api/v1/search?q='+encodeURIComponent(query)+(loc()!=='en'?'&lang='+encodeURIComponent(loc()):'');
                const res=await fetch(searchUrl,{signal});
                if(!res.ok)throw new Error();
                const matches=await res.json();
                const found=new Set();
                for(const hit of matches){
                    if(hit.result_type!=='item')continue;
                    const id=/^\/item\/(\d+)$/.exec(hit.url)?.[1];
                    if(id){known.set(id,hit.title);found.add(id);}
                }
                for(const id of Object.keys(data))if(known.get(id)?.toLowerCase().includes(query))found.add(id);
                visible.splice(0,visible.length,...[...found].slice(0,pageSize));
            }else{
                const missing=visible.filter(id=>!known.has(id));
                if(missing.length){
                    const itemsUrl='/market-beta/device-items'+(loc()!=='en'?'?lang='+encodeURIComponent(loc()):'');
                    const res=await fetch(itemsUrl,{method:'POST',headers:{'Content-Type':'application/json'},
                        signal,body:JSON.stringify({ids:missing.map(Number)})});
                    if(res.ok)for(const r of await res.json())known.set(String(r.id),r.name);
                }
            }
        }catch{
            if(signal.aborted)return;
            if(query.length>=2){list.replaceChildren(el('p','Search unavailable. Try again or clear the search.'));return;}
        }
        if(signal.aborted||serial!==index||!dialog.open)return;
        list.replaceChildren(...visible.map(row));
        if(!visible.length)list.append(el('p',query?'No matching materials.':'Search for an item to add your first quantity.'));
        if(query.length<2&&ids.length>pageSize) {
            send(pager,'page',page+1);
            send(pager,'pages',Math.ceil(ids.length/pageSize));
        }
        if(focus&&hasItem) {
            const input=one('input',list);
            input?.focus();
            input?.select();
        }
    }
    pager.addEventListener('click',event=>{
        const button=event.target.closest('button');
        if(!button || button.hidden || pager.hidden || search.value.trim().length>=2)return;
        page+=button.value==='next'?1:-1;
        void render();
    });
    dialog.addEventListener('close',()=>{clearTimeout(timer);request?.abort();},{once:true});
    search.addEventListener('input',()=>{
        clearTimeout(timer);request?.abort();page=0;
        timer=setTimeout(()=>render(),180);
    });
    search.addEventListener('keydown',e=>{if(e.key==='Enter'){e.preventDefault();clearTimeout(timer);void render();}});
    form.addEventListener('submit',e=>{
        e.preventDefault();
        if(!changes.size){dialog.close();return;}
        if([...changes.values()].some(v=>!Number.isInteger(v)||v<0||v>max)){
            send(status,'problem','Enter whole quantities between 0 and '+fmtNum(max)+'.');
            return;
        }
        try {
            const next=mergeChanges(read(),data,changes);
            if(!next){send(status,'problem','Another tab changed these quantities. Close and reopen to review the latest counts.');return;}
            localStorage.setItem(key,JSON.stringify(next));
        }catch{send(status,'problem','Could not save changes. Check browser storage.');return;}
        dialog.close();
        window.dispatchEvent(new Event('ultros:stock'));
    });
    if(!hasItem)search.focus();
    void render(true);
}

let resetEstimate=()=>{};
export async function consent(data,run,notice) {
    if(allowed()){run();return;}
    let panel;
    try { panel=await stockDialog(); }
    catch {
        notice('Could not open stock permissions. Retry or refresh the page.');
        return;
    }
    if(!panel)return;
    const {dialog,runtime}=panel;
    runtime.send(one('h2',dialog),'consent',Object.keys(data).length);
    runtime.flush();
    one('[data-allow]',dialog).addEventListener('click',()=>{permit(true);dialog.close();run();},{once:true});
    dialog.showModal();
}

function csvDownload(button,endpoint,body,output) {
    button.addEventListener('click',async e=>{
        e.preventDefault();
        if(button.getAttribute('aria-disabled')==='true')return;
        button.setAttribute('aria-disabled','true');
        const url=new URL(endpoint,location.origin);
        url.pathname+='.csv';
        try{
            if(url.origin!==location.origin || !url.pathname.startsWith('/market-beta/inventory/'))throw new Error();
            const response=await fetch(url,{method:'POST',body,redirect:'error',cache:'no-store',
                headers:{'Content-Type':'application/json'}});
            if(!response.ok)throw new Error();
            if(!response.headers.get('content-type')?.startsWith('text/csv'))throw new Error();
            const href=URL.createObjectURL(await response.blob());
            const a=el('a');
            a.href=href;
            a.download=button.download;
            a.click();
            setTimeout(()=>URL.revokeObjectURL(href),30000);
        }catch{output.textContent='Could not export with these quantities. Try again shortly.';}
        finally{button.removeAttribute('aria-disabled');}
    });
}

export function pricing(signal) {
    const scan=one('#tc-stock-scan');
    const craft=one('#tc-stock-craft');
    const panel=scan||craft;
    const note=one('#tc-stock-note',panel);
    const editButton=one('[data-stock-open]',panel);
    const results=one('#tc-stock-results');
    const original=one('#tc-craft-quote');
    const endpoint=panel.dataset.endpoint;
    let updated=false,request=0;
    let start=one('[data-stock-start]',panel);
    if(results){
        start=el('button',loc()==='en'?'Apply on-hand items':t('on_hand','On-hand items'));
        start.type='button';
        start.dataset.stockStart='true';
        editButton.after(start);
    }
    function refresh() {
        if(!start)return;
        const data=read();
        const n=Object.keys(data).length;
        // A private analyzer has no server-rendered table to fall back to
        // after the last saved material is removed.
        const auto=results&&allowed();
        editButton.textContent=(loc()==='en'?'On hand':t('on_hand','On-hand items'))+(n?' · '+fmtNum(n):'');
        if(!n&&!auto){
            start.hidden=true;
            note.textContent='Add materials to deduct them from crafting costs.';
            return;
        }
        if(n>4096){
            start.hidden=true;
            note.textContent='Apply up to '+fmtNum(4096)+' materials per calculation.';
            return;
        }
        start.hidden=false;
        note.textContent=results?'Use your saved stock to finish this calculation.':'On-hand items excluded.';
        if(auto)void run(data);
    }
    function reset(){
        ++request;
        const visible=one('#tc-craft-quote');
        if(original&&visible&&original!==visible)visible.replaceWith(original);
        if(start)start.textContent=loc()==='en'?'Apply on-hand items':t('on_hand','On-hand items');
        updated=false;
    }
    async function run(data){
        const index=++request;
        const body=JSON.stringify(data);
        start.disabled=true;
        note.textContent='Applying on-hand quantities…';
        try{
            const {snapshot}=await import('./workspace-runtime.js'+new URL(import.meta.url).search);
            const doc=await snapshot('tc-pricing',endpoint,body,signal);
            if(index!==request)return;
            const child=doc.querySelector(scan?'#tc-results':'#tc-craft-quote');
            if(!child)throw new Error();
            if(scan){
                const all=one('.tc-export-all',child);
                if(all)csvDownload(all,endpoint,body,note);
                results.replaceChildren(child);
                start.hidden=true;
                child.dispatchEvent(new CustomEvent('ultros:offers',{bubbles:true}));
            }else{
                one('#tc-craft-quote').replaceWith(child);
                start.textContent='Use market prices only';
            }
            updated=true;
            note.textContent='On-hand quantities applied. Your saved counts are unchanged.';
        }catch{
            if(index===request)note.textContent='Could not price with these quantities. Try again or use market prices only.';
        }finally{start.disabled=false;}
    }
    start?.addEventListener('click',e=>{
        e.preventDefault();
        if(craft&&updated){
            reset();
            note.textContent='On-hand items excluded.';
            return;
        }
        let data;
        try{data=read();}catch{note.textContent=unavailable;return;}
        consent(data,()=>{
            if(scan&&!results)location.assign(start.href);
            else void run(data);
        },message=>{note.textContent=message;});
    }, {signal});
    resetEstimate=()=>{
        reset();
        if(results){location.reload();return;}
        try{refresh();}catch{note.textContent=unavailable;}
    };
    signal?.addEventListener('abort',()=>{ ++request; resetEstimate=()=>{}; },{once:true});
    addEventListener('ultros:stock',resetEstimate,{signal});
    addEventListener('storage',e=>{
        if(e.key===key||!e.key){
            if(updated||start?.disabled){
                note.textContent='Stock changed in another tab. ';
                note.append(control(loc()==='en'?'Refresh estimates':t('refresh','Refresh'),resetEstimate));
            }else resetEstimate();
        }
    },{signal});
    try{refresh();}catch{note.textContent=unavailable;}
}
