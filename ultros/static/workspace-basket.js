// Shareable links always describe the complete shopping target. Only this
// open document knows how many units the player chose to use from stock.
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

export function basketPricingPath(href, zone, item, target) {
    const page = new URL(href).searchParams;
    const params = new URLSearchParams();
    const lang = page.getAll('lang').at(-1);
    if (/^(en|ja|fr|de|cn|tc|ko)$/.test(lang)) params.set('lang', lang);
    for (const key of ['quality','period','against','compare-buy-from','pick','page']) {
        if (page.has(key)) params.set(key, page.getAll(key).at(-1));
    }
    // Checkbox forms repeat the key. Pager links already use a comma-separated list.
    const hidden = page.getAll('exclude-worlds').join(',');
    if (hidden) params.set('exclude-worlds', hidden);
    params.set('view', 'basket');
    params.set('zone', zone);
    params.set('item', item);
    params.set('need', String(target));
    return '/market-beta/inventory/basket?' + params;
}

export function enableBasket(panel,{read},{signal,effect,flush,snapshot},lifetime) {
    const options = {signal:lifetime};
    const {item,zone} = panel.dataset;
    const target = Number(panel.dataset.goal);
    const original = document.getElementById('tc-basket-results');
    const order = document.querySelector('.tc-basket-form [name=need]');
    const form = panel.querySelector('form');
    const count = form.querySelector('input');
    const apply = form.querySelector('button');
    const restore = panel.querySelector('[data-restore]');
    const note = panel.querySelector('[role=status]');
    const quantity = n => fmtNum(n);
    let visible = original;
    const saved = signal(0);
    const sameOrder = signal(true);
    const entered = signal(null);
    const used = signal(0);
    const request = signal(null);
    const message = signal('');

    effect(()=>{
        panel.hidden = !saved() || !sameOrder();
        panel.querySelector('strong').textContent = loc() === 'en'
            ? quantity(saved())+' on hand'
            : quantity(saved())+' · '+t('on_hand', 'on hand');
    },lifetime);
    effect(()=>{
        const amount = entered();
        apply.textContent = loc() === 'en'
            ? (amount===null ? 'Apply stock' : amount===target ? 'Cover with stock' : 'Find '+quantity(target-amount)+' more')
            : (amount===null ? t('apply_filter', 'Apply stock') : amount===target ? t('confirm', 'Cover with stock') : t('remaining', 'Remaining')+': '+quantity(target-amount));
        apply.disabled = !!request() || used()===amount;
        restore.hidden = !used();
    },lifetime);
    effect(()=>{
        if (request()) panel.setAttribute('aria-busy','true');
        else panel.removeAttribute('aria-busy');
        note.textContent = request() ? t('loading', 'Checking current stacks…') : message();
    },lifetime);
    lifetime.addEventListener('abort',()=>{
        request()?.abort();
        request.set(null);
    },{once:true});

    function reset(reason='') {
        request()?.abort();
        request.set(null);
        used.set(0);
        if(visible!==original) visible.replaceWith(original);
        visible=original;
        message.set(reason);
    }
    function readAmount(){
        entered.set(count.validity.valid ? count.valueAsNumber : null);
    }
    function refresh(){
        let next;
        try { next=read()[item]||0; } catch { next=0; }
        sameOrder.set(order.valueAsNumber===target);
        if (next!==saved() || !sameOrder()) {
            reset(used()?'Stock changed. Review the full order before applying it again.':'');
            saved.set(next);
            count.max=String(Math.min(target,next));
            count.value=count.max;
        }
        readAmount();
    }
    function show(child,amount) {
        visible.replaceWith(child);
        visible=child;
        used.set(amount);
        const plan=child.querySelector('#tc-basket');
        const full=original.querySelector('#tc-basket');
        if (loc() === 'en') {
            let result=quantity(amount)+' from stock · '+quantity(target-amount)+' to buy.';
            if(amount===target) result+=' No purchase needed.';
            if(plan?.dataset.complete==='true' && full?.dataset.complete==='true'){
                const change=Number(full.dataset.cost)-Number(plan.dataset.cost);
                if(Number.isSafeInteger(change) && change!==0) {
                    result+=' '+quantity(Math.abs(change))+' gil '+(change>0?'less':'more')+' than the original plan.';
                }
            }
            message.set(result+' Shared links keep the full target.');
        } else {
            let result=t('on_hand', 'On hand')+': '+quantity(amount)+' · '+t('remaining', 'Remaining')+': '+quantity(target-amount);
            if(plan?.dataset.complete==='true' && full?.dataset.complete==='true'){
                const change=Number(full.dataset.cost)-Number(plan.dataset.cost);
                if(Number.isSafeInteger(change) && change!==0) {
                    result+=' · '+(change>0?'−':'+')+quantity(Math.abs(change))+' '+t('gil', 'gil');
                }
            }
            message.set(result);
        }
    }
    async function recalculate(amount,link) {
        request()?.abort();
        if(amount===target) {
            request.set(null);
            const empty=document.createElement('div');
            empty.id=original.id;
            show(empty,amount);
            return;
        }
        const controller=new AbortController();
        request.set(controller);
        try {
            const path=basketPricingPath(link?.href||location.href,zone,item,target);
            const doc=await snapshot('tc-pricing',path,JSON.stringify({[item]:amount}),controller.signal);
            if(request()!==controller) return;
            if(read()[item]!==saved() || order.valueAsNumber!==target) return refresh();
            const next=doc.firstElementChild;
            if(next?.id!==original.id || next.nextElementSibling)throw new Error();
            const plan=next.querySelector('#tc-basket');
            if(!plan || Number(plan.dataset.needed)!==target-amount) {
                reset(next.querySelector('.tc-note')?.textContent || t('error', 'No plan available. Showing the original order.'));
                return;
            }
            show(next,amount);
            if (link) {
                const active=next.querySelector(link.closest('.tc-pager')?'.tc-basket-stacks':'.tc-basket-plans [aria-current=true]');
                if(active){
                    active.tabIndex=active.matches('a')?0:-1;
                    active.focus({preventScroll:true});
                    active.scrollIntoView({block:'nearest'});
                }
            }
        } catch {
            if(request()===controller) reset(t('error', 'Could not check these stacks. Showing the original order. Try again.'));
        } finally {
            if(request()===controller) request.set(null);
        }
    }
    form.addEventListener('submit',event=>{
        event.preventDefault();
        const amount=count.valueAsNumber;
        if(!panel.hidden && count.validity.valid && amount>0 && amount<=Math.min(saved(),target)) {
            void recalculate(amount);
        }
    },options);
    count.addEventListener('input',()=>{reset();readAmount();},options);
    restore.addEventListener('click',()=>{reset(loc() === 'en' ? 'Showing the full order.' : t('total', 'Total')+': '+quantity(target));flush();apply.focus();},options);
    order.addEventListener('input',refresh,options);
    const presets = document.querySelector('.tc-basket-presets');
    presets?.addEventListener('click',event=>{
        const link = event.target.closest('a[data-basket-preset]');
        if (!link || Number(link.dataset.basketPreset)!==target) return;
        if (order.valueAsNumber!==target) {
            order.value = String(target);
            refresh();
        }
        if (used()) {
            event.preventDefault();
            reset(loc() === 'en' ? 'Showing the full order.' : t('total', 'Total')+': '+quantity(target));
        }
    },options);
    // Handle deductions before the document router sees the full-order
    // link. The results themselves are replaced after every calculation.
    original.parentElement.addEventListener('click',event=>{
        if (!used() || event.defaultPrevented || event.button!==0 ||
            event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
        const link=event.target.closest('#tc-basket .tc-basket-plans a, #tc-basket .tc-pager a');
        if (!link || !visible.contains(link)) return;
        event.preventDefault();
        void recalculate(used(),link);
    },options);
    addEventListener('ultros:stock',refresh,options);
    addEventListener('storage',event=>{
        if(!event.key || event.key==='ultros.craft.on_hand.v1') refresh();
    },options);
    addEventListener('pageshow',refresh,options);
    refresh();
}
