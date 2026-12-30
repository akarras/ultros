// Server links and forms cover public planning. Only paid listing snapshots
// and on-hand stock need a private POST. The clipboard gets a public URL.
const i18n = () => globalThis.__ultrosI18n;
const loc = () => {
    const fn = i18n()?.locale;
    if (fn) return fn();
    const raw = ((typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en').trim().toLowerCase().replace(/_/g, '-');
    if (raw === 'zh-hans' || raw.startsWith('zh-cn') || raw === 'zh') return 'cn';
    if (raw === 'zh-hant' || raw.startsWith('zh-tw') || raw.startsWith('zh-hk') || raw.startsWith('zh-mo')) return 'tc';
    const base = raw.split('-')[0];
    return ['en', 'ja', 'de', 'fr', 'cn', 'ko', 'tc'].includes(base) ? base : 'en';
};
const bcp = () => i18n()?.bcp47?.() || (loc() === 'cn' ? 'zh-Hans' : loc() === 'tc' ? 'zh-Hant' : loc());
const _nf = new Map();
const fmtNum = (n, opts) => {
    if (i18n()?.fmtNum) return i18n().fmtNum(n, opts);
    const tag = bcp(), k = opts ? tag + '|' + JSON.stringify(opts) : tag;
    let f = _nf.get(k);
    if (!f) { if (_nf.size > 16) _nf.clear(); _nf.set(k, f = new Intl.NumberFormat(tag, opts)); }
    return f.format(n);
};
const t = (key, fallback, vars) => (i18n()?.t && i18n().locale?.() !== 'en') ? i18n().t(key, vars, fallback) : fallback;

const pair=row=>row.item+':'+row.id;
const positive=n=>Number.isInteger(n)&&n>0&&n<=2147483647;
function readRows(raw){
    if(raw===null)return [];
    const rows=JSON.parse(raw);
    if(!Array.isArray(rows)||rows.length>512)throw new Error();
    return rows.map(({id,item,world,quantity,price,hq=false})=>{
        // Never round a listing ID or send unrelated browser data to pricing.
        if(typeof id!=='string'||!/^[1-9]\d{0,18}$/.test(id)||BigInt(id)>9223372036854775807n||
            !positive(item)||!positive(world)||!positive(quantity)||quantity>9999||
            !positive(price)||typeof hq!=='boolean')throw new Error();
        return {id,item,world,quantity,price,hq};
    });
}

// Use the quoted starting world, even if the form already has unsaved edits.
// Changing the search for remaining materials doesn't change what was paid.
export function purchaseStore({recipe,world,buy,inputHq,outputHq}) {
    const quality=buy==='true'?outputHq:inputHq;
    const key=['ultros.recipe.purchases.v2',recipe,world,buy,quality].join('.');
    const legacy=['world','datacenter','region'].map(scope=>
        ['ultros.recipe.purchases.v1',recipe,world+'-'+scope,buy,quality].join('.'));
    return {
        read(storage){
            // A saved edit (even an empty array) supersedes all scope-specific
            // receipts. Keep exact listing IDs so overlapping snapshots count once.
            const saved=storage.getItem(key);
            const rows=saved===null?legacy.flatMap(k=>readRows(storage.getItem(k))):readRows(saved);
            const paid=new Map(rows.map(row=>[pair(row),row]));
            if(paid.size>512)throw new Error();
            return paid;
        },
        save(storage,rows){
            if(rows.size>512)throw new Error();
            storage.setItem(key,JSON.stringify([...rows.values()]));
        },
        clear(storage){
            for(const k of [...legacy,key])storage.removeItem(k);
        }
    };
}

export function enable({one,all,el,revision,lifetime},{signal,effect,snapshot}) {
    const panel=one('#tc-plan');
    const note=one('#tc-plan-message');
    const options=one('#tc-plan-options');
    const privateTarget=one('#tc-plan-private');
    const share=one('#tc-plan-share');
    const {stock,purchases,buy,endpoint}=panel.dataset;
    const receipts=purchaseStore(panel.dataset);
    const useStock=stock==='true';
    const held=signal(new Map());
    if(purchases==='true'){
        try{
            held.set(receipts.read(sessionStorage));
        }catch{
            // An empty replacement quote could send the player to buy these again.
            notice(t('error', 'Unable to read saved purchases. Check tab storage or reset private inputs to continue.'));
            return;
        }
    }
    function planUrl(changes,anchor='tc-plan-results'){
        const url=new URL(location.href);
        // A bare recipe URL can rely on a home-world cookie. Keep its quoted
        // market when a private reload follows a change in another tab.
        if(changes.purchases||changes.stock){
            const market=new URL(share.href).searchParams;
            for(const key of ['world','buy-scope'])url.searchParams.set(key,market.get(key));
        }
        url.hash=anchor;
        for(const [k,v] of Object.entries(changes)){
            if(v)url.searchParams.set(k,v);
            else url.searchParams.delete(k);
        }
        return url;
    }
    function notice(text){note.textContent=text;}
    function committed() {return held().size?'1':'';}

    // These are two independent server forms. A draft in either field group
    // has not changed the quote, share URL or materials sent to a list yet.
    function watchDraft(form) {
        const box=form && one('.tc-plan-pending',form);
        if(!box)return;
        const fields=all('input[type=number],select',form);
        const applied=fields.map(field=>field.tagName==='SELECT'
            ? [...field.options].find(option=>option.defaultSelected)?.value??field.options[0]?.value
            : field.defaultValue);
        const first=signal(null);
        const refresh=()=>first.set(fields.find((field,i)=>field.value!==applied[i]));
        effect(()=>{box.hidden=!first();});
        one('button',box).addEventListener('click',()=>{
            const target=first()?.closest('.tc-place') || first();
            form.reset();
            refresh();
            (target?.checkVisibility()?target:one('button[type=submit]',form))?.focus();
        });
        form.addEventListener('input',refresh);
        form.addEventListener('change',refresh);
        refresh();
    }
    watchDraft(options);
    // A changed source, starting world or relevant quality opens a different
    // receipt. Let the player choose to resume it, as on the comparison links.
    options?.addEventListener('formdata',({formData:data})=>{
        if(!data.has('purchases'))return;
        const finished=buy==='true';
        const quality=data.get(finished?'output-hq':'require-hq')??'false';
        if(data.get('world')!==panel.dataset.world||(data.get('output-source')==='buy')!==finished||
            quality!==(finished?panel.dataset.outputHq:panel.dataset.inputHq))data.delete('purchases');
    },{signal:lifetime});

    function replan(changes,anchor) {
        // Changing just the fragment navigates in-page, skipping the quote.
        // Store the desired scroll target first so reload always reprices.
        const url=planUrl(changes,anchor);
        history.replaceState(history.state,'',url);
        location.reload();
    }
    one('#tc-plan-refresh')?.addEventListener('click',e=>{
        if(e.ctrlKey||e.metaKey||e.altKey||e.shiftKey)return;
        e.preventDefault();
        replan({purchases:committed(),project:'',save:''},'tc-plan-results');
    });

    if(navigator.clipboard?.writeText) {
        share.addEventListener('click',async e=>{
            if(e.ctrlKey||e.metaKey||e.altKey||e.shiftKey)return;
            e.preventDefault();
            try {
                await navigator.clipboard.writeText(share.href);
                notice(t('copied_toast', 'Plan link copied. Private stock and purchase checkmarks stay here.'));
            }catch{notice('Use Copy link on Share to copy the public plan.');}
        });
    }
    function bind() {
        const report=one('#tc-plan-results');
        const status=one('#tc-purchase-message');
        if(!report||!status)return;
        const adjust=one('#tc-plan-materials form',report);
        watchDraft(adjust);
        const refresh=one('#tc-refresh-stops');
        const clear=one('#tc-unlock');
        const text=one('[data-plan-copy]');
        const checks=all('[data-listing] input[type=checkbox]',report);
        clear?.addEventListener('click',()=>{
            try{receipts.clear(sessionStorage);}catch{notice('Could not clear saved purchases.');return;}
            replan({purchases:''},'tc-stops');
        });
        // A public quote must not silently send an older receipt, or replace
        // it with the first stack checked after returning to this plan.
        const marker=options?.elements.purchases;
        if(marker){
            const refreshLabel=refresh?.textContent;
            const pending=signal(0);
            function syncReceipt(){
                try{
                    const saved=receipts.read(sessionStorage);
                    if(held().size){
                        held.set(saved);
                        pending.set(0);
                    }else pending.set(saved.size);
                }catch{pending.set(-1);}
            }
            if(purchases!=='true')syncReceipt();
            // Back can restore a quote frozen before a later purchase or undo
            // in this tab. The next edit must use the latest paid snapshots.
            addEventListener('pageshow',event=>{
                if(event.persisted)syncReceipt();
            },{signal:lifetime});
            const summary=one('#tc-paid-balance',report);
            const missing=purchases==='true'&&!held().size;
            const problem=signal('');
            const entries=new Map(checks.map(check=>{
                const {listing,item,stop,quantity,price,hq}=check.closest('[data-listing]').dataset;
                const row={id:listing,item:Number(item),world:Number(stop),quantity:Number(quantity),price:Number(price),hq:hq==='true'};
                return [check,row];
            }));
            report.addEventListener('change',({target:check})=>{
                const row=entries.get(check);
                if(!row||pending())return;
                const id=pair(row);
                const next=new Map(held());
                if(check.checked)next.set(id,row);
                else next.delete(id);
                try {
                    receipts.save(sessionStorage,next);
                } catch {
                    check.checked=held().has(id);
                    problem.set('Could not save this stack. Check tab storage or reduce the number of purchases.');
                    return;
                }
                problem.set('');
                held.set(next);
            });
            effect(()=>{
                const paid=held(),waiting=pending();
                // Use the stacks actually included in the displayed quote.
                let spent=0n,count=0;
                for(const [check,row] of entries){
                    check.hidden=!!waiting;
                    check.checked=!waiting&&paid.has(pair(row));
                    if(check.checked){
                        count++;
                        const {quantity,price}=check.closest('[data-listing]').dataset;
                        spent+=BigInt(quantity)*BigInt(price);
                    }
                }
                if(refresh){
                    refresh.hidden=waiting<0||(!waiting&&!paid.size&&purchases!=='true');
                    refresh.textContent=waiting>0?t('resume','Resume purchases')+' ('+fmtNum(waiting)+')':refreshLabel;
                }
                if(clear)clear.hidden=!waiting&&!paid.size;
                if(waiting)status.textContent=waiting>0
                    ? 'Saved purchases for this plan are not included. Resume or clear them before marking new stacks.'
                    : 'Unable to read saved purchases. Check tab storage or clear purchases to start again.';
                else if(problem())status.textContent=problem();
                else if(paid.size!==count)status.textContent=loc()==='en'
                    ? 'Applied '+fmtNum(count)+' of '+fmtNum(paid.size)+' saved '+(paid.size===1?'stack.':'stacks.')+' Other purchases stay saved in this tab.'
                    : t('bought','Bought')+' '+fmtNum(count)+' / '+fmtNum(paid.size);
                else if(count)status.textContent=loc()==='en'
                    ? fmtNum(count)+(count===1?' stack':' stacks')+' marked bought. Saved in this tab at the price paid.'
                    : t('bought','Bought')+': '+fmtNum(count);
                else if(missing)status.textContent='No saved purchases found in this tab. This quote assumes nothing has been bought.';
                else status.textContent=checks.length&&loc()==='en'?'Check a stack when you buy it to keep its price while replanning.':'';
                if(summary){
                    summary.hidden=!spent;
                    if(spent){
                        const [used,left]=all('strong',summary);
                        used.textContent=fmtNum(spent);
                        left.textContent=fmtNum(BigInt(summary.dataset.total)-spent);
                    }
                }
                // Public links never receive a price or stack ID. Updating
                // the marker once covers all later purchases on this plan.
                const value=committed();
                if(marker.disabled===!value)return;
                marker.disabled=!value;
                history.replaceState(history.state,'',planUrl({purchases:value},location.hash));
                function mark(url){
                    if(value)url.searchParams.set('purchases',value);
                    else url.searchParams.delete('purchases');
                    return url;
                }
                for(const a of all('#tc-plan a[href^="?"],#tc-plan-results a[href^="?"]')){
                    const url=new URL(a.href);
                    if((url.searchParams.get('output-source')==='buy')!==(buy==='true'))continue;
                    a.setAttribute('href',mark(url).search+url.hash);
                }
                if(adjust)adjust.action=mark(new URL(adjust.action)).href;
            });
            refresh?.addEventListener('click',()=>{
                if(pending()>0)replan({purchases:'1'},'tc-stops');
                else if(!pending())replan({purchases:committed(),route:'',visits:''},'tc-stops');
            });
        }
        if(text&&navigator.clipboard?.writeText){
            text.hidden=false;
            // The itinerary status can be several screens below Copy steps.
            // Keep payment guidance there and report this action at the button.
            const copied=one('.tc-steps-feedback',report);
            text.addEventListener('click',async()=>{
                copied.textContent='';
                const lines=[one('h1',panel).innerText];
                for(const stop of all('.tc-stop',report)){
                    lines.push(one('h3',stop).innerText);
                    for(const row of all('li',stop)) {
                        lines.push([one('input:checked',row)?'✓':'•',one('a',row)?.innerText,one('span',row)?.innerText,one('strong',row)?.innerText].filter(Boolean).join(' '));
                    }
                }
                for(const li of all('.tc-craft-order li',report))lines.push(li.innerText);
                try{await navigator.clipboard.writeText(lines.join('\n'));copied.textContent=t('copied_toast', 'Shopping steps copied.');}
                catch{copied.textContent='Clipboard unavailable. Select the steps to copy manually.';}
            });
        }
    }

    if (privateTarget) {
        let stockChanged=false;
        function refreshStock(){
            // A reload would discard an unfinished allocation or stock edit.
            if(!one('dialog[open],.tc-plan-pending:not([hidden])')){
                location.reload();
                return;
            }
            if(stockChanged)return;
            stockChanged=true;
            notice('');
            const warning=el('p','Stock changed. Refresh prices to use the latest quantities.','tc-note');
            warning.setAttribute('role','status');
            privateTarget.before(warning);
        }
        async function load(saved) {
            if(stockChanged||lifetime.aborted)return;
            notice(t('refreshing', 'Recalculating purchases…'));
            try{
                const doc=await snapshot('tc-pricing',endpoint,JSON.stringify({
                    purchases:[...held().values()],stock:saved
                }),lifetime);
                if(stockChanged||lifetime.aborted)return;
                const section=doc.querySelector('#tc-plan-results');
                if(!section)throw new Error();
                privateTarget.replaceChildren(section);
                bind();
                notice(useStock?(loc() === 'en' ? 'Saved stock applied. Shared allocations take priority.' : t('on_hand', 'On hand')+' · '+t('saved', 'Saved')):'');
                const hash=location.hash.slice(1);
                if(hash)document.getElementById(hash)?.scrollIntoView();
            }catch{notice(t('error', 'Unable to apply saved quantities. Refresh or reset private inputs to continue.'));}
        }
        if(!useStock)void load({});
        else import('./workspace-inventory.js'+revision).then(api=>{
            if(lifetime.aborted)return;
            const data=api.read();
            addEventListener('ultros:stock',refreshStock,{signal:lifetime});
            addEventListener('storage',event=>{
                if(event.key===null||event.key==='ultros.craft.on_hand.v1')refreshStock();
            },{signal:lifetime});
            // Back can restore a frozen quote after stock was edited in this
            // same tab, where the browser doesn't deliver a storage event.
            addEventListener('pageshow',event=>{
                if(!event.persisted)return;
                try{if(JSON.stringify(api.read())===JSON.stringify(data))return;}catch{}
                refreshStock();
            },{signal:lifetime});
            if(api.allowed())void load(data);
            else{
                const action=el('button',t('on_hand', 'Review on-hand items'),'tc-button');
                action.type='button';
                action.addEventListener('click',()=>api.consent(data,()=>load(data),notice));
                privateTarget.append(action);
            }
        }).catch(()=>notice(t('error', 'Could not read your saved materials. Reset private inputs to continue.')));
    }else bind();

    const stockStart=one('#tc-plan-stock');
    if(stockStart){
        stockStart.hidden=false;
        stockStart.addEventListener('click',()=>import('./workspace-inventory.js'+revision).then(api=>{
            const data=api.read();
            if(!Object.keys(data).length){notice('Add a material from On hand first.');return;}
            api.consent(data,()=>location.assign(planUrl({stock:'1',purchases:committed()})),notice);
        }).catch(()=>notice('Could not read your saved materials.')));
    }
}
