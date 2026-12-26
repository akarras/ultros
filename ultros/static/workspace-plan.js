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

export function enable({one,all,el,revision,lifetime},{signal,effect,snapshot}) {
    const panel=one('#tc-plan');
    const note=one('#tc-plan-message');
    const options=one('#tc-plan-options');
    const privateTarget=one('#tc-plan-private');
    const {recipe,stock,purchases,inputHq,outputHq,buy,endpoint}=panel.dataset;
    // Keep purchases tied to the quoted scope even if the player changes
    // a select before this module finishes loading.
    const identity=[recipe,panel.dataset.market,buy,buy==='true'?outputHq:inputHq].join('.');
    const key='ultros.recipe.purchases.v1.'+identity;
    const useStock=stock==='true';
    const held=signal(new Map());
    const pair=row=>row.item+':'+row.id;
    let canStore=true;
    try{
        if(purchases==='true'){
            const previous=JSON.parse(sessionStorage.getItem(key)||'[]');
            held.set(new Map(previous.map(row=>[pair(row),row])));
        }
    }catch{ canStore=false; }
    function planUrl(changes,anchor='tc-plan-results'){
        const url=new URL(location.href);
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

    const share=one('#tc-plan-share');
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
        if((checks.length||held().size)&&canStore){
            const summary=one('#tc-paid-balance',report);
            const marker=options.elements.purchases;
            const problem=signal('');
            const entries=new Map(checks.map(check=>{
                const {listing,item,stop,quantity,price,hq}=check.closest('[data-listing]').dataset;
                const row={id:listing,item:Number(item),world:Number(stop),quantity:Number(quantity),price:Number(price),hq:hq==='true'};
                check.hidden=false;
                return [check,row];
            }));
            report.addEventListener('change',({target:check})=>{
                const row=entries.get(check);
                if(!row)return;
                const id=pair(row);
                const next=new Map(held());
                if(check.checked)next.set(id,row);
                else next.delete(id);
                try {
                    if(next.size>512)throw new Error();
                    sessionStorage.setItem(key,JSON.stringify([...next.values()]));
                } catch {
                    check.checked=held().has(id);
                    problem.set('Could not save this stack. Check tab storage or reduce the number of purchases.');
                    return;
                }
                problem.set('');
                held.set(next);
            });
            effect(()=>{
                const count=held().size;
                if(refresh)refresh.hidden=!count && purchases!=='true';
                if(clear)clear.hidden=!count;
                status.textContent=problem() || (count
                    ? (loc() === 'en'
                        ? fmtNum(count)+(count===1?' stack':' stacks')+' marked bought. Saved in this tab at the price paid.'
                        : t('bought', 'Bought')+': '+fmtNum(count))
                    : checks.length?(loc() === 'en' ? 'Check a stack when you buy it to keep its price while replanning.' : ''):'');
            });
            effect(()=>{
                const paid=held();
                // Use the stacks actually included in the displayed quote.
                let spent=0n;
                for(const [check,row] of entries){
                    check.checked=paid.has(pair(row));
                    if(check.checked){
                        const {quantity,price}=check.closest('[data-listing]').dataset;
                        spent+=BigInt(quantity)*BigInt(price);
                    }
                }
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
            refresh?.addEventListener('click',()=>replan({purchases:committed(),route:'',visits:''},'tc-stops'));
            clear?.addEventListener('click',()=>{
                try{sessionStorage.removeItem(key);}catch{notice('Could not clear saved purchases.');return;}
                replan({purchases:''},'tc-stops');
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
        async function load(saved) {
            notice(t('refreshing', 'Recalculating purchases…'));
            try{
                const doc=await snapshot('tc-pricing',endpoint,JSON.stringify({
                    purchases:[...held().values()],stock:saved
                }),lifetime);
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
            const data=api.read();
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
    addEventListener('ultros:stock',()=>{if(useStock)location.reload();},{signal:lifetime});
}
