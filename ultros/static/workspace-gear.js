// The server has already provided the whole gear bill and both price columns.
// Apply the saved quantities locally. Neither a price round-trip nor an upload
// of the player's inventory is necessary.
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

export function enable({one,all,revision,signal:lifetime},{signal,effect}){
    const materials=one('#tc-set-materials');
    const toggle=one('#tc-set-owned');
    if(!materials||!toggle)return;
    const applyLabel=toggle.textContent.trim() || t('on_hand', 'Apply on-hand items');
    const summary=all('.tc-stats dd',materials);
    const note=one('#tc-gear-note');
    // Leave the original bill alone until the first request. A failed
    // refresh must not leave previously owned units on a new shopping list.
    const quote=signal(null);
    const active=()=>!!quote()?.stock;
    let current=0;
    const blank=()=>summary.map(()=>({total:0,known:0,needed:0}));
    const number=n=>fmtNum(n);
    function amount(cell,value){
        cell.classList.toggle('tc-gil',value!==null);
        cell.classList.toggle('tc-dim',value===null);
        cell.textContent=value===null?'—':number(value);
    }
    function render(cell,{known,total,needed}){
        amount(cell,known||!needed?total:null);
        if(known&&known<needed)cell.append(' ('+number(known)+'/'+number(needed)+')');
    }
    function apply(data){
        const totals=blank();
        let used=0;
        for(const table of all('table[data-list-batch]',materials)){
            const values=blank();
            for(const row of table.tBodies[0].rows){
                const cell=row.cells[0];
                const required=Number(row.dataset.amount);
                const remaining=Math.max(0,required-(data?.[cell.dataset.listItem]||0));
                cell.dataset.listQuantity=String(remaining);
                row.toggleAttribute('data-covered',!remaining);
                one('[data-remaining]',row).textContent=number(remaining);
                const pick=one('.tc-list-pick',row);
                if(pick)pick.disabled=!remaining;
                used+=required-remaining;
                all('[data-price]',row).forEach((unit,index)=>{
                    const sum=values[index];
                    const price=Number(unit.dataset.price);
                    if(remaining)sum.needed++;
                    if(price&&remaining){
                        sum.known++;
                        sum.total+=price*remaining;
                    }
                    amount(unit.nextElementSibling,remaining&&!price?null:price*remaining);
                });
            }
            values.forEach((entry,index)=>{
                const total=totals[index];
                total.known+=entry.known;
                total.total+=entry.total;
                total.needed+=entry.needed;
                render(table.tFoot.rows[0].cells[4+index*2],entry);
            });
            const button=table.closest('.tc-scroll').previousElementSibling;
            if(button?.classList.contains('tc-list-batch'))button.disabled=values[0].needed===0;
        }
        totals.forEach((entry,index)=>render(summary[index],entry));
        return used;
    }
    effect(()=>{
        const value=quote();
        toggle.textContent=active()?t('reset_filters', 'Use full quantities'):applyLabel;
        toggle.setAttribute('aria-pressed',String(active()));
        if(!value)return;
        const used=apply(value.stock);
        note.textContent=value.problem || (active()?(used?
            (loc() === 'en'
                ? number(used)+' units covered by your stock. Only missing materials will be added to shopping lists.'
                : t('on_hand', 'On hand')+': '+number(used)+' '+t('units', 'units')):
            (loc() === 'en'
                ? 'No matching materials saved. Add quantities in On hand to update this estimate.'
                : t('on_hand', 'On hand')+': 0')):'');
    });
    async function change(wanted){
        const request=++current;
        if(!wanted){quote.set({});return;}
        try{
            const inventory=await import('./workspace-inventory.js'+revision);
            if(request===current)quote.set({stock:inventory.read()});
        }catch{
            if(request===current)quote.set({problem:t('error', 'Unable to read saved materials. Showing full quantities.')});
        }
    }
    toggle.hidden=false;
    toggle.addEventListener('click',()=>change(!active()));
    addEventListener('ultros:stock',()=>{if(active())void change(true);},{signal:lifetime});
}
