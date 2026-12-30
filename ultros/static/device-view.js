// Mounted after IndexedDB and the document are ready. The template is
// static. List names, search matches, worlds and all edits are text nodes.
import {remember,savedNames} from './editor.js';

const template=`
    <div class="tc-title">
        <div><small>DEVICE LIST · <span id="tc-offline-state">Saved in this browser</span><span id="dl-feedback" role="status"></span></small><h1></h1></div>
        <nav class="tc-controls" aria-label="List tools">
            <a href="/list">All lists</a>
            <button type="button" id="dl-undo" title="Undo (Ctrl or Command + Z)">Undo</button>
            <button type="button" id="dl-redo" title="Redo (Ctrl or Command + Shift + Z)">Redo</button>
            <button type="button" id="dl-import" aria-haspopup="dialog" aria-label="Import items" hidden>Import</button>
            <button type="button" id="dl-backup">Backup</button>
        </nav>
    </div>
    <div id="dl-status" role="status"></div>
    <div id="dl-working">
        <details class="dl-options">
            <summary>List settings and sharing</summary>
            <form class="tc-controls" id="dl-rename">
                <label>List name<input name="title" required maxlength="100"></label>
                <button>Rename</button>
                <a id="dl-online">Full editor →</a>
            </form>
            <p class="tc-dim">Only this browser has your list. Download a backup before clearing site data.</p>
            <details id="dl-connect">
                <summary>Make online</summary>
                <p class="tc-dim">Send this list, including its history and crafting progress, to your private account. A backup stays in this browser. Sharing is a separate step.</p>
                <p role="status"></p>
                <form id="dl-sync" class="tc-controls" hidden>
                    <label>Market<select name="market" required><option value="">Choose market</option></select></label>
                    <button disabled type="submit">Connect this list</button>
                </form>
            </details>
            <details id="dl-trash">
                <summary>Delete this device list</summary>
                <p>This removes your saved copy from this browser. Download a backup to keep it.</p>
                <button id="dl-delete" type="button">Confirm deletion</button>
            </details>
        </details>
        <dl class="tc-stats">
            <div><dt>Items complete</dt><dd id="dl-complete"></dd></div>
            <div><dt>Units acquired</dt><dd id="dl-progress"></dd></div>
            <div><dt>Units left</dt><dd id="dl-left"></dd></div>
            <div><dt>Cost left · from</dt><dd id="dl-total"></dd></div>
        </dl>
        <details id="dl-tools" open>
            <summary>Add items, recipes and prices</summary>
            <div class="dl-toolbar">
                <form id="dl-search" class="tc-controls">
                    <label>Add<select name="kind"><option value="item">Item</option><option value="craft">Recipe</option></select></label>
                    <label>Search items<input name="item" type="search" autocomplete="off" maxlength="150" placeholder="Item name or ID" required></label>
                    <button>Search</button>
                </form>
                <form id="dl-price" class="tc-controls">
                    <label>Market<select name="scope" required><option value="">Choose market</option></select></label>
                    <button disabled>Load prices</button>
                </form>
            </div>
            <div id="dl-results"></div>
            <p class="tc-dim" id="dl-price-note">Item names are looked up by ID. Load prices for an estimate at the lowest unit price.</p>
        </details>
        <section id="dl-trips" class="tc-project" aria-label="Compare shopping trips" hidden></section>
        <section id="dl-project" hidden></section>
        <div id="dl-shopping" class="tc-controls dl-filters">
            <label>Filter this list<input id="dl-filter" type="search" placeholder="Name or ID" autocomplete="off"></label>
            <label class="dl-check"><input type="checkbox" id="dl-remaining"> Still needed</label>
            <button type="button" id="dl-compare" hidden>Compare trips</button>
            <button type="button" id="dl-done">Finish visible items</button>
            <button type="button" id="dl-reset">Reset progress</button>
        </div>
        <div id="dl-empty" class="tc-note"></div>
        <div class="tc-scroll"><table class="tc-compact" id="dl-table">
            <thead><tr><th>Item</th><th>Acquired / needed</th><th>Unit price</th><th>Target</th><th>Remaining</th><th>Actions</th></tr></thead>
            <tbody></tbody>
        </table></div>
    </div>
    <dialog id="dl-dialog" aria-labelledby="dl-heading">
        <div class="tc-title"><h2 id="dl-heading">Edit item</h2><form method="dialog"><button>Close</button></form></div>
        <form id="dl-change" class="tc-controls">
            <label>Quantity<input type="number" name="quantity" min="1" max="2147483647" required></label>
            <label>Acquired<input type="number" name="acquired" min="0" max="2147483647" required></label>
            <label>Quality<select name="quality"><option value="">Any</option><option value="nq">NQ</option><option value="hq">HQ</option></select></label>
            <label>Target per unit<input type="number" name="target_price" placeholder="Optional" min="0" max="9007199254740991"></label>
            <span id="dl-merge" role="status"></span>
            <button type="submit">Save item</button>
            <button type="button" id="dl-remove">Remove item</button>
        </form>
    </dialog>`;

const i18n = () => globalThis.__ultrosI18n;
const loc = () => i18n()?.locale?.() || (typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en';
const bcp = () => i18n()?.bcp47?.() || (loc() === 'cn' ? 'zh-Hans' : loc() === 'tc' ? 'zh-Hant' : loc());
const fmtNum = (n, opts) => i18n()?.fmtNum ? i18n().fmtNum(n, opts) : new Intl.NumberFormat(bcp(), opts).format(n);
const fmtDate = (d, opts) => {
    if (i18n()?.fmtDate) return i18n().fmtDate(d, opts);
    const v = d instanceof Date ? d : new Date(d);
    return Number.isNaN(v.getTime()) ? '' : new Intl.DateTimeFormat(bcp(), opts).format(v);
};
const t = (key, fallback, vars) => i18n()?.t ? i18n().t(key, vars, fallback) : fallback;
const number=n=>fmtNum(n);
function el(tag,text,className) {
    const node=document.createElement(tag);
    if(text!==undefined) node.textContent=text;
    if(className) node.className=className;
    return node;
}
function button(text,label,action){
    const b=el('button',text);
    b.type='button';
    b.setAttribute('aria-label',label);
    b.addEventListener('click',action);
    return b;
}
const left=r=>Math.max(0,r.quantity-r.acquired);
const grade=r=>r.hq==null?t('any','Any'):(r.hq?t('hq','HQ'):t('nq','NQ'));
const itemLabel=(names,id)=>names.get(id)?.name||t('item','Item')+' #'+id;
const worldCache='ultros.device.worlds.v1';
const allNames=savedNames();

// A Classic price target can exceed Number.MAX_SAFE_INTEGER. A purchase
// must only write the counter, even on a list without a crafting project.
export function progress({id},acquired){
    return {action:'progress',rows:[[id,acquired]]};
}

export function editedItem(row,fields,hq){
    const {quantity,acquired,target_price}=fields;
    return {...row,quantity:quantity.valueAsNumber,acquired:acquired.valueAsNumber,hq,
        target_price:target_price.value===''?null:target_price.valueAsNumber};
}

export function mount(root,session){
    const one=s=>root.querySelector(s);
    const offline=root.hasAttribute('data-offline-editor');
    root.innerHTML=template;
    if(loc()!=='en'){
        const set=(sel,text)=>{const n=one(sel);if(n)n.textContent=text;};
        set('#tc-offline-state',t('device_saved','Saved on this device'));
        set('nav.tc-controls a[href="/list"]',t('lists','Lists'));
        set('#dl-undo',t('undo','Undo'));
        set('#dl-redo',t('redo','Redo'));
        set('#dl-backup',t('export_backup','Export backup'));
        set('.dl-options > summary',t('settings','Settings'));
        set('#dl-delete',t('delete','Delete'));
        set('#dl-search button',t('search','Search'));
        set('#dl-dialog form[method=dialog] button',t('close','Close'));
        set('#dl-remove',t('remove','Remove'));
        const heads=root.querySelectorAll('#dl-table thead th');
        if(heads[0])heads[0].textContent=t('item','Item');
        if(heads[2])heads[2].textContent=t('unit_price','Unit price');
        if(heads[4])heads[4].textContent=t('remaining','Remaining');
        const qOpts=root.querySelectorAll('#dl-change select[name=quality] option');
        if(qOpts[0])qOpts[0].textContent=t('any','Any');
        if(qOpts[1])qOpts[1].textContent=t('nq','NQ');
        if(qOpts[2])qOpts[2].textContent=t('hq','HQ');
    }
    const tools=one('#dl-tools');
    if(offline) tools.querySelector('summary').textContent='Add items';
    if(session.current.items.length && matchMedia('(max-width: 720px)').matches) tools.open=false;
    const table=one('#dl-table');
    const filter=one('#dl-filter');
    const remaining=one('#dl-remaining');
    const status=one('#dl-status');
    const feedback=one('#dl-feedback');
    const undo=one('#dl-undo'),redo=one('#dl-redo');
    const rename=one('#dl-rename');
    const dialog=one('#dl-dialog'),form=one('#dl-change');
    const scope=one('#dl-price select');
    const priceButton=one('#dl-price button');
    const note=one('#dl-price-note');
    const search=one('#dl-search'),hits=one('#dl-results');
    const worlds=new Map(),quotes=new Map();
    let state=session.current, saving=false, stopped=false, shown=[],editing,trips,geography;
    let refreshPending=false,refreshing=false;
    let searchSeq=0,priceSeq=0,priced=null;
    const nameOf=r=>itemLabel(allNames,r.item_id);
    const priceOf=r=>{
        const row=quotes.get(r.item_id);
        if(r.hq===true)return row?.hq;
        const market=r.hq===false?row?.nq:
            !row?.nq||row.hq?.price<row.nq.price?row?.hq:row.nq;
        const vendor=state.plan?.vendors&&state.ingredients[r.item_id]?.vendor;
        if(priced&&vendor>0&&(!market||vendor<=market.price))return {price:vendor,shop:true};
        return market;
    };
    async function renderProject(){
        const panel=one('#dl-project');
        panel.hidden=!state.project;
        if(!state.project){panel.replaceChildren();return;}
        for(const [id,item] of Object.entries(state.ingredients||{})){
            allNames.set(Number(id),{name:item.name,canHq:item.hq});
        }
        try{
            const {render}=await import('./device-crafting.js');
            render(root,state,{el,button,apply,number,price:()=>{
                const market=scope.selectedOptions[0]?.dataset.name;
                if(!market)throw Error('Choose a market');
                return session.price(state,market);
            }});
        }catch{
            panel.textContent='Reconnect and reload to use the crafting tools. The saved project is still available.';
        }
    }
    function historyLink(link) {
        // Only the selected market and public comparison parameters
        // belong in this URL. Keep device and list identities private.
        const {item,goal,quality}=link.dataset;
        const market=scope.selectedOptions[0]?.dataset.name;
        const query=new URLSearchParams({view:'overlay',goal});
        if(quality)query.set('quality',quality);
        link.href='/item/'+(market?encodeURIComponent(market)+'/':'')+item+'?'+query+'#market-history';
    }
    function render(){
        if(table.isConnected===false)return;
        const focus=document.activeElement;
        const activeRow=focus.closest('tr')?.dataset.id;
        const label=focus.getAttribute('aria-label');
        const needle=filter.value.trim().toLowerCase();
        const rows=state.items;
        const empty=!rows.length&&!state.project;
        one('#dl-working > .tc-stats').hidden=empty;
        one('#dl-shopping').hidden=empty;
        shown=rows.filter(r=>(!remaining.checked||left(r))&&
            (!needle || String(r.item_id).includes(needle) || nameOf(r).toLowerCase().includes(needle)));
        one('h1').textContent=state.name;
        undo.disabled=stopped||saving||!state.canUndo;
        redo.disabled=stopped||saving||!state.canRedo;
        one('#dl-done').disabled=!shown.some(left);
        one('#dl-reset').disabled=!rows.some(r=>r.acquired>0)&&
            !state.targets.some(t=>t[2])&&!state.plan?.steps.some(s=>s.crafted);
        const needed=rows.reduce((n,r)=>n+r.quantity,0);
        const count=rows.reduce((n,r)=>n+left(r),0);
        const missing=rows.filter(r=>left(r)&&!priceOf(r)).length;
        const cost=rows.reduce((n,r)=>n+BigInt(left(r))*BigInt(priceOf(r)?.price||0),0n);
        one('#dl-complete').textContent=number(rows.filter(r=>!left(r)).length)+' / '+number(rows.length);
        one('#dl-progress').textContent=number(needed-count)+' / '+number(needed);
        one('#dl-left').textContent=number(count);
        one('#dl-total').textContent=missing?'—':number(cost);
        one('#dl-total').classList.toggle('tc-gil',!missing);
        if(priced) note.textContent='Lowest unit prices · '+priced+(state.plan?.vendors?' · NPC shops included for project materials':'')+'. Stack size and available quantity can raise the cost.'+
            (missing?' No current price for '+missing+(missing===1?' item.':' items.'):'');
        table.hidden=!shown.length;
        one('#dl-empty').hidden=!!shown.length;
        one('#dl-empty').textContent=!rows.length?'Search above or use Add to list from an item, recipe or analyzer.':
            !count&&remaining.checked?'Everything acquired. Clear Still needed to see the full list.':'No items match these filters.';
        const body=table.tBodies[0],fragment=document.createDocumentFragment();
        for(const row of shown){
            const tr=el('tr');
            const id=row.item_id;
            const label=nameOf(row)+' · '+grade(row);
            tr.dataset.id=row.id;
            const th=el('th');
            th.scope='row';
            const a=el('a');
            a.href='/item/'+id+(row.hq==null?'':'?quality='+(row.hq?'hq':'nq'));
            if(!offline && navigator.onLine){
                const img=el('img');
                img.src='/static/itemicon/'+id+'?size=Small';
                img.alt='';
                img.loading='lazy';
                img.width=img.height=28;
                a.append(img);
            }
            a.append(el('span',label));
            th.append(a);
            tr.append(th);
            function cell(title){
                const td=tr.insertCell();
                td.dataset.column=title;
                return td;
            }
            const progress=cell('Acquired / needed');
            const group=el('div',undefined,'dl-quantity');
            const minus=button('−','Remove one acquired '+label,()=>adjust(row.id,-1));
            minus.disabled=row.acquired<1;
            const plus=button('+','Acquire one '+label,()=>adjust(row.id,1));
            plus.disabled=!left(row);
            group.append(minus,el('span',number(row.acquired)+' / '+number(row.quantity),!left(row)?'tc-gain':''),plus);
            progress.append(group);
            const price=priceOf(row);
            const unit=cell('Unit price');
            if(price){
                unit.append(el('span',number(price.price),'tc-gil'),el('small',price.shop?'NPC shop':worlds.get(price.world_id)||''));
            }else unit.textContent='—';
            const target=cell('Target');
            if(row.target_price!=null){
                const amount=el('span',number(row.target_price),'tc-gil'+(price && price.price<=row.target_price?' tc-gain':''));
                if(!offline && row.target_price>0 && row.target_price<=2147483647){
                    const link=el('a',undefined,'tc-target-chart');
                    Object.assign(link.dataset,{item:id,goal:row.target_price,quality:row.hq==null?'':row.hq?'hq':'nq'});
                    historyLink(link);
                    const history=el('span','History →');
                    history.append(el('span',' for '+label,'tc-sr'));
                    link.append(el('span','Target ','tc-sr'),amount,el('span',' '+t('gil','gil')+' · ','tc-sr'),history);
                    target.append(link);
                }else target.append(amount);
            }else target.textContent='—';
            const subtotal=cell('Remaining');
            if(!left(row)) subtotal.append(el('span','Done','tc-gain'));
            else if(price) subtotal.append(el('span',number(BigInt(left(row))*BigInt(price.price)),'tc-gil'));
            else subtotal.textContent=number(left(row))+' left';
            const actions=cell('Actions');
            const buttons=el('div',undefined,'dl-actions');
            const done=left(row)>0;
            const text=done?'Finish':'Reset';
            buttons.append(button(text,text+' '+label,()=>finish([row.id],done)));
            const manual=state.project?state.manual.find(r=>r.id===row.id):row;
            if(manual){
                const merged=manual.quantity!==row.quantity;
                if(merged)th.append(el('small',number(manual.quantity)+' manual · '+number(row.quantity-manual.quantity)+' project'));
                const edit=button('Edit','Edit '+label,()=>open(manual,merged));
                edit.className='dl-edit';
                edit.disabled=saving;
                buttons.append(edit);
            }else{
                const project=el('a','Project');
                project.href='#dl-project';
                buttons.append(project);
            }
            actions.append(buttons);
            fragment.append(tr);
        }
        body.replaceChildren(fragment);
        if(activeRow && !dialog.open){
            const tr=[...body.rows].find(r=>r.dataset.id===activeRow);
            const match=tr && [...tr.querySelectorAll('button:enabled')].find(b=>b.getAttribute('aria-label')===label);
            (match||tr?.querySelector('.dl-actions button')||filter).focus({preventScroll:true});
        }
    }
    function adjust(id,delta){
        return apply(()=>{
            const row=state.items.find(r=>r.id===id);
            if(!row || (delta>0 ? !left(row) : row.acquired<1))return;
            return progress(row,row.acquired+delta);
        });
    }
    function finish(ids,done){
        // Keep the selection and intent from the click, even if filters change.
        const selected=new Set(ids);
        return apply(()=>{
            const rows=state.items.filter(r=>selected.has(r.id) && (done?left(r):r.acquired>0));
            if(!rows.length)return;
            return state.project?{action:'progress',rows:rows.map(r=>[r.id,done?r.quantity:0])}:
                {action:'acquired',ids:rows.map(r=>r.id),acquired:done};
        });
    }
    function preserveDraft(error) {
        stopped=true;
        trips?.close();
        feedback.textContent='';
        one('#dl-working').inert=true;
        undo.disabled=redo.disabled=true;
        const message=error?.code==='conflict'?'Another tab changed this list. Your edit was not saved.':
            'Couldn’t save this edit. Your previous copy is unchanged.';
        status.replaceChildren(message+' ',button('Back up this edit','Back up this unsaved edit',session.exportDraft),
            button('Reload','Reload latest saved copy',()=>location.reload()));
        if(error?.retryable)status.append(button(t('retry','Retry'),'Retry saving this edit',()=>{
            if(stopped && !saving)void saveEdits(true);
        }));
        status.scrollIntoView({block:'nearest'});
        status.querySelector('button').focus();
    }
    async function display(next){
        const scopeChanged=JSON.stringify(state.scope)!==JSON.stringify(next.scope);
        if(state.name!==next.name) rename.elements.title.value=next.name;
        // A confirmation offered for the previous revision is no longer valid.
        connect.open=one('#dl-trash').open=false;
        state=next;
        await renderProject();
        if(scopeChanged && !offline)chooseScope();
        if(!state.items.length)tools.open=true;
    }
    // Keep the in-flight edit at the head until its revision check commits.
    // Delete and connect own the session exclusively when the queue is empty.
    const edits=[];
    function apply(edit) {
        if(stopped || (saving && !edits.length))return;
        return new Promise(resolve=>{
            edits.push({edit,resolve});
            if(edits.length===1)void saveEdits();
        });
    }
    async function saveEdits(retry=false) {
        saving=true;
        undo.disabled=redo.disabled=true;
        // An edit dialog opened on an old count could write it back on submit.
        for(const edit of table.querySelectorAll('.dl-edit'))edit.disabled=true;
        status.textContent='';
        feedback.textContent=' · '+(loc()==='en'?'Saving…':t('device_saving','Saving on this device…'));
        root.setAttribute('aria-busy','true');
        try{
            while(edits.length){
                const {edit,resolve}=edits[0];
                if(!retry)edits[0].change=typeof edit==='function'?edit():edit;
                const {change}=edits[0];
                if(change){
                    const next=retry?await session.retry():await session.change(change);
                    await display(next);
                    if(retry){
                        retry=stopped=false;
                        one('#dl-working').inert=false;
                    }
                    if(change.action==='add') void identify(false);
                }
                saving=edits.length>1;
                if(!saving)feedback.textContent=' · '+t('saved','Saved');
                render();
                trips?.update();
                edits.shift();
                resolve(!!change);
            }
        }catch(error){
            // Release any modal waiting on the failed save so recovery stays
            // reachable. A retry persists the same draft before later clicks.
            if(error?.retryable)edits[0].resolve(false);
            else for(const edit of edits.splice(0))edit.resolve(false);
            preserveDraft(error);
        }finally{
            saving=false;
            root.removeAttribute('aria-busy');
            checkPending();
        }
    }
    function open(row,merged=false){
        editing=row;
        const fields=form.elements;
        one('#dl-heading').textContent=nameOf(row);
        fields.quantity.parentElement.firstChild.textContent=merged?'Manual quantity':'Quantity';
        fields.acquired.parentElement.firstChild.textContent=merged?'Acquired in total':'Acquired';
        fields.quality.disabled=merged;
        fields.quantity.value=row.quantity;
        fields.acquired.value=row.acquired;
        fields.quality.value=row.hq==null?'':row.hq?'hq':'nq';
        const hq=fields.quality.querySelector('[value=hq]');
        hq.hidden=hq.disabled=row.hq!==true&&allNames.get(row.item_id)?.canHq===false;
        fields.target_price.value=row.target_price??'';
        one('#dl-remove').hidden=!row.id||merged;
        one('#dl-change [type=submit]').textContent=row.id?(loc()==='en'?'Save changes':t('save','Save')):(loc()==='en'?'Add item':t('add','Add'));
        mergeHint();
        dialog.showModal();
        fields.quantity.select();
    }
    const quality=()=>form.elements.quality.value?form.elements.quality.value==='hq':null;
    function mergeHint(){
        const merge=state.items.some(r=>r.id!==editing.id && r.item_id===editing.item_id && r.hq===quality());
        one('#dl-merge').textContent=merge?'This will combine quantities with the existing row.':'';
    }
    form.elements.quality.addEventListener('change',mergeHint);
    form.addEventListener('submit',event=>{
        event.preventDefault();
        const item=editedItem(editing,form.elements,quality());
        dialog.close();
        if(item.id) void apply({action:'edit',item});
        else {
            filter.value='';
            hits.replaceChildren();
            search.reset();
            void apply({action:'add',items:[item]});
        }
    });
    one('#dl-remove').onclick=()=>{
        dialog.close();
        void apply({action:'remove',ids:[editing.id]});
    };
    rename.elements.title.value=state.name;
    rename.onsubmit=e=>{
        e.preventDefault();
        const name=rename.elements.title.value.trim();
        if(!name){status.textContent=loc()==='en'?'Enter a list name.':t('device_name','Give this list a name.');return;}
        if(name!==state.name) void apply({action:'rename',name});
    };
    one('#dl-backup').onclick=session.exportSaved;
    if(!offline && window.HTMLDialogElement){
        const importer=one('#dl-import');
        importer.hidden=false;
        importer.onclick=async()=>{
            if(saving||stopped)return;
            importer.disabled=true;
            try{
                const version=new URL(import.meta.url).pathname.split('/').at(-3);
                const {openImport}=await import('/static/workspace-import.js?v='+encodeURIComponent(version));
                await openImport(importer,async(items,labels)=>{
                    if(saving||stopped)throw Error('The list changed. Check it before importing.');
                    remember(labels);
                    for(const {id,name,canHq} of labels)allNames.set(id,{name,canHq});
                    filter.value='';
                    hits.replaceChildren();
                    await apply({action:'add',items});
                });
            }catch{importer.textContent=loc()==='en'?'Retry import':t('retry','Retry');}
            finally{importer.disabled=false;}
        };
    }
    one('#dl-delete').onclick=async()=>{
        if(saving||stopped) return;
        saving=true;
        try{await session.remove();}catch(error){preserveDraft(error);return;}finally{saving=false;}
        location.replace(session.directory);
    };
    one('#dl-online').href=session.full;
    const connect=one('#dl-connect'),sync=one('#dl-sync'),connectNote=one('#dl-connect [role=status]');
    const onlineScope=sync.elements.market;
    connect.hidden=offline;
    if(!offline){
        connect.ontoggle=async()=>{
            if(!connect.open||saving||stopped)return;
            sync.hidden=true;
            if(!session.viewer){
                const link=el('a','Sign in with Discord');
                link.href=session.login;
                connectNote.replaceChildren(link,' to connect this list.');
                return;
            }
            connectNote.textContent='Checking account…';
            try{
                const username=await session.destination();
                connectNote.textContent='Connect to '+username+' · '+session.viewer;
                sync.hidden=false;
                if(scope.value){
                    onlineScope.value=scope.value;
                    onlineScope.dispatchEvent(new Event('ultros:place-reset'));
                }
                sync.querySelector('button').disabled=false;
            }catch{connectNote.textContent='Couldn’t verify the signed-in account. Reconnect or reload this page.';}
        };
        sync.onsubmit=async e=>{
            e.preventDefault();
            if(saving||stopped||!onlineScope.value)return;
            saving=true;
            one('#dl-working').inert=true;
            undo.disabled=redo.disabled=true;
            connectNote.textContent='Connecting this list…';
            try{
                const url=await session.connect(onlineScope.value);
                stopped=true;
                saving=false;
                if(url)location.replace(url);
            }catch(error){
                if(error?.code==='conflict'){preserveDraft(error);return;}
                one('#dl-working').inert=false;
                saving=false;
                render();
                connectNote.textContent=error==='Invalid document size'?'This list is too large to sync. Download a backup to keep a copy.':
                    'Couldn’t connect. Check your account and connection, then reopen Make online. The list is still on this device.';
                sync.hidden=true;
            }finally{saving=false;}
        };
        if(new URL(location.href).searchParams.get('make_online')==='1'){
            one('.dl-options').open=connect.open=true;
        }
    }
    one('#dl-done').onclick=()=>finish(shown.map(r=>r.id),true);
    one('#dl-reset').onclick=()=>apply({action:'reset'});
    undo.onclick=()=>apply({action:'undo'});
    redo.onclick=()=>apply({action:'redo'});
    document.addEventListener('keydown',event=>{
        if(dialog.open||event.isComposing||event.target.closest('dialog,input,textarea,select,[contenteditable]'))return;
        if(!(event.ctrlKey||event.metaKey)||event.altKey)return;
        const key=event.key.toLowerCase();
        if(key!=='z'&&key!=='y')return;
        const next=key==='y'||event.shiftKey ? redo:undo;
        if(next.disabled)return;
        event.preventDefault();
        next.click();
    });
    window.addEventListener('beforeunload',event=>{
        if(saving && !refreshing){event.preventDefault();event.returnValue=true;}
    });
    filter.oninput=remaining.onchange=render;
    function chooseScope() {
        priceSeq++;
        quotes.clear();
        priced=null;
        const choices=[...scope.options];
        scope.value=choices.find(o=>state.scope?o.value===JSON.stringify(state.scope):o.dataset.name===root.dataset.zone)?.value||'';
        scope.dispatchEvent(new Event('ultros:place-reset'));
        priceButton.disabled=!scope.value;
        note.textContent='Estimates use the lowest unit price. Lists stay local.';
    }
    function showWorlds(regions) {
        geography=regions;
        one('#dl-compare').hidden=offline;
        const add=(kind,data,label)=>{
            const option=new Option(label,JSON.stringify({[kind]:data.id}));
            option.dataset.name=data.name;
            scope.add(option);
            if(kind==='World')worlds.set(data.id,data.name);
        };
        for(const r of regions){
            add('Region',r,r.name+' · '+t('region','Region'));
            for(const dc of r.datacenters){
                add('Datacenter',dc,dc.name+' · '+(loc()==='en'?'DC':t('datacenter','Datacenter')));
                for(const w of dc.worlds)add('World',w,w.name);
            }
        }
        chooseScope();
        table.querySelectorAll('.tc-target-chart').forEach(historyLink);
        if(!offline && session.viewer){
            for(const option of [...scope.options].slice(1)) onlineScope.add(option.cloneNode(true));
            onlineScope.value=scope.value;
            onlineScope.dataset.place='true';
        }
        // The offline editor hides price and account controls. Reuse the
        // directory already loaded for this list when those tools are live.
        scope.dataset.place='true';
        const revision=new URL(import.meta.url).pathname.split('/')[2];
        import('/static/workspace-locations.js?v='+encodeURIComponent(revision))
            .then(({locations})=>locations(root,()=>regions)).catch(()=>{});
    }
    async function loadWorlds() {
        try{
            const response=await fetch('/api/v1/world_data');
            if(!response.ok)throw new Error();
            const {regions}=await response.json();
            showWorlds(regions);
            try{localStorage.setItem(worldCache,JSON.stringify(regions));}catch{}
        }catch{
            try{showWorlds(JSON.parse(localStorage.getItem(worldCache)));}catch{
                note.textContent='Reconnect to choose a market and check prices.';
            }
        }
    }
    scope.onchange=()=>{
        if(scope.value) void apply({action:'scope',scope:JSON.parse(scope.value)});
        else chooseScope();
    };
    one('#dl-compare').onclick=async event=>{
        const trigger=event.currentTarget;
        if(!scope.value){
            tools.open=true;
            note.textContent='Choose the market to compare trips in.';
            (scope.closest('.tc-place')||scope).focus();
            return;
        }
        if(saving || stopped)return;
        trigger.disabled=true;
        try{
            if(!trips){
                const revision=new URL(import.meta.url).pathname.split('/')[2];
                const {deviceTrips}=await import('/static/workspace-device-trip.js?v='+encodeURIComponent(revision));
                if(stopped)return;
                trips=await deviceTrips({
                    room:one('#dl-trips'),trigger,scope,geography,home:root.dataset.home,el,nameOf,
                    bundle:new URL('device_trips.js',import.meta.url).href,
                    state:()=>state,blocked:()=>saving||stopped,set:(row,to)=>apply(progress(row,to))
                });
            }
            await trips.compare();
        }catch{
            status.textContent='Couldn’t open shopping trips. Reconnect and try again.';
        }finally{trigger.disabled=false;}
    };
    one('#dl-price').onsubmit=event=>{
        event.preventDefault();
        if(scope.value && !saving)void identify(true);
    };
    async function identify(includePrices,customIds) {
        const missing=state.items.map(r=>r.item_id).filter(id=>!allNames.has(id));
        const ids=customIds||[...new Set(includePrices?state.items.map(r=>r.item_id):missing)];
        if(!ids.length || offline)return;
        const sequence=includePrices?++priceSeq:priceSeq;
        const market=includePrices?scope.selectedOptions[0]?.dataset.name:undefined;
        const received=[];
        if(includePrices){
            priceButton.disabled=true;
            note.textContent='Looking up unit prices…';
        }
        try{
            for(let i=0;i<ids.length;i+=512){
                const itemsUrl='/market-beta/device-items'+(loc()!=='en'?'?lang='+encodeURIComponent(loc()):'');
                const result=await fetch(itemsUrl,{
                    method:'POST',headers:{'Content-Type':'application/json'},
                    body:JSON.stringify({market,ids:ids.slice(i,i+512)})
                });
                if(!result.ok) throw new Error();
                received.push(...await result.json());
                if(includePrices && sequence!==priceSeq) return;
            }
            remember(received);
            for(const row of received)allNames.set(row.id,{name:row.name,canHq:row.canHq});
            if(includePrices){
                quotes.clear();
                for(const row of received)quotes.set(row.id,row);
                priced=market+' · '+fmtDate(new Date(),{timeStyle:'medium'});
            }
            render();
        }catch{
            if(includePrices && sequence===priceSeq){
                quotes.clear();
                priced=null;
                render();
                note.textContent='Unit prices are unavailable. Reconnect and try again.';
            }
        }finally{if(includePrices && sequence===priceSeq) priceButton.disabled=!scope.value;}
    }
    search.onsubmit=async event=>{
        event.preventDefault();
        const seq=++searchSeq;
        const q=search.elements.namedItem('item').value.trim();
        if(!q)return;
        hits.textContent=loc()==='en'?'Searching…':t('loading','Loading…');
        const matches=new Map();
        try {
            if(/^\d{1,8}$/.test(q)){
                if(!allNames.has(+q)) await identify(false,[+q]);
                if(allNames.has(+q))matches.set(+q,allNames.get(+q).name);
            }else if(!offline && navigator.onLine){
                const searchUrl='/api/v1/search?q='+encodeURIComponent(q)+(loc()!=='en'?'&lang='+encodeURIComponent(loc()):'');
                const result=await fetch(searchUrl);
                if(!result.ok)throw new Error();
                for(const hit of await result.json()){
                    const path=new URL(hit.url,location.origin).pathname;
                    const id=path.match(/^\/item\/(?:[^/]+\/)?(\d+)\/?$/)?.[1];
                    if(id)matches.set(+id,hit.title);
                }
            }
        }catch{ /* Offline searches still find previously seen names. */ }
        if(seq!==searchSeq)return;
        for(const [id,{name}] of allNames){
            if(matches.size>=12)break;
            if(typeof name==='string' && name.toLowerCase().includes(q.toLowerCase()))matches.set(id,name);
        }
        hits.replaceChildren();
        for(const [id,name] of [...matches].slice(0,12)){
            if(search.elements.kind.value==='craft'){
                hits.append(button(name,'Find recipes for '+name,async()=>{
                    const container=el('div',undefined,'dl-recipes');
                    hits.replaceChildren(container);
                    try{
                        await (await import('./device-crafting.js')).searchTarget(container,id,name,{button,apply,el});
                    }catch{container.textContent='Reconnect to load these recipes.';}
                }));
                continue;
            }
            hits.append(button(name,'Add '+name,async()=>{
                if(!allNames.has(id)) await identify(false,[id]);
                if(seq!==searchSeq)return;
                if(!allNames.has(id))allNames.set(id,{name});
                open({id:0,list_id:0,item_id:id,quantity:1,acquired:0,hq:null});
            }));
        }
        if(!matches.size)hits.textContent=(!offline && navigator.onLine)?'No matching items.':'Offline search covers previously viewed items.';
        hits.append(button(t('close','Close'),'Close results',()=>{hits.replaceChildren();search.elements.namedItem('item').focus();}));
    };
    search.addEventListener('input',()=>{searchSeq++;hits.replaceChildren();});
    function checkPending(){
        if(!refreshPending || stopped || saving)return;
        refreshPending=false;
        void check();
    }
    const check=session.watch?.(async latest=>{
        // Don't replace a form being edited or advance consent behind a
        // confirmation. A subsequent edit still checks the old revision.
        if(stopped)return;
        if(saving || one('dialog[open]') || connect.open || one('#dl-trash').open ||
            rename.elements.title.value!==state.name || document.activeElement.closest('#dl-project form')){
            refreshPending=true;
            return;
        }
        refreshPending=false;
        const working=one('#dl-working');
        refreshing=saving=working.inert=true;
        undo.disabled=redo.disabled=true;
        try{
            const next=await session.refresh(latest);
            if(!next){stopped=true;trips?.close();return;}
            await display(next);
            saving=working.inert=false;
            render();
            trips?.update();
            void identify(false);
        }catch(error){
            preserveDraft(error);
        }finally{
            refreshing=saving=false;
            checkPending();
        }
    });
    dialog.addEventListener('close',checkPending);
    connect.addEventListener('toggle',checkPending);
    one('#dl-trash').addEventListener('toggle',checkPending);
    void renderProject();
    if(offline){
        one('#tc-offline-state').textContent=t('offline','Offline');
        one('#dl-price').hidden=true;
        note.textContent='Edits save to this browser. Reconnect for market prices.';
    }else{
        void loadWorlds();
        void identify(false);
    }
    render();
}
