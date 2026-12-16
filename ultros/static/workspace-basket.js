// Shareable links always describe the complete shopping target. Only this
// open document knows how many units the player chose to use from stock.
export function enableBasket(panel,{read,estimate}) {
    const {item,zone} = panel.dataset;
    const target = Number(panel.dataset.goal);
    const original = document.getElementById('tc-basket-results');
    const order = document.querySelector('.tc-basket-form [name=need]');
    const form = panel.querySelector('form');
    const count = form.querySelector('input');
    const apply = form.querySelector('button');
    const restore = panel.querySelector('[data-restore]');
    const note = panel.querySelector('[role=status]');
    const quantity = n=>n.toLocaleString();
    let visible = original, saved = 0, used = 0, request;

    function reset(message='') {
        request?.abort();
        request=undefined;
        used=0;
        if(visible!==original) visible.replaceWith(original);
        visible=original;
        restore.hidden=true;
        apply.disabled=false;
        note.textContent=message;
        panel.removeAttribute('aria-busy');
    }
    function label(){
        const amount=count.valueAsNumber;
        const left=target-amount;
        apply.textContent=!count.validity.valid?'Apply stock':left===0
            ?'Cover with stock':'Find '+quantity(left)+' more';
        apply.disabled=Boolean(request)||used===amount;
    }
    function refresh(){
        let next;
        try { next=read()[item]||0; } catch { next=0; }
        if (next!==saved || order.valueAsNumber!==target) {
            reset(used?'Stock changed. Review the full order before applying it again.':'');
            saved=next;
            count.max=String(Math.min(target,saved));
            count.value=count.max;
        }
        panel.hidden=!saved || order.valueAsNumber!==target;
        panel.querySelector('strong').textContent=quantity(saved)+' on hand';
        label();
    }
    function show(child,amount) {
        visible.replaceWith(child);
        visible=child;
        used=amount;
        restore.hidden=false;
        const plan=child.querySelector('#tc-basket');
        const full=original.querySelector('#tc-basket');
        let result=quantity(used)+' from stock · '+quantity(target-used)+' to buy.';
        if(used===target) result+=' No purchase needed.';
        if(plan?.dataset.complete==='true' && full?.dataset.complete==='true'){
            const change=Number(full.dataset.cost)-Number(plan.dataset.cost);
            if(Number.isSafeInteger(change) && change!==0) {
                result+=' '+quantity(Math.abs(change))+' gil '+(change>0?'less':'more')+' than the original plan.';
            }
        }
        note.textContent=result+' Shared links keep the full target.';
    }
    async function recalculate(amount,link) {
        request?.abort();
        if(amount===target) {
            const empty=document.createElement('div');
            empty.id=original.id;
            show(empty,amount);
            label();
            return;
        }
        const controller=request=new AbortController();
        apply.disabled=true;
        panel.setAttribute('aria-busy','true');
        note.textContent='Checking current stacks…';
        try {
            const endpoint=new URL('/market-beta/inventory/basket',location.origin);
            const params=endpoint.searchParams;
            const page=new URL(link?.href||location.href);
            for (const key of ['quality','exclude-worlds','period','against','compare-buy-from','pick','page']) {
                if(page.searchParams.has(key))params.set(key,page.searchParams.get(key));
            }
            params.set('view','basket');
            params.set('zone',zone);
            params.set('item',item);
            params.set('need',String(target));
            const response=await estimate(endpoint,JSON.stringify({[item]:amount}),controller.signal);
            const doc=new DOMParser().parseFromString(await response.text(),'text/html');
            if(request!==controller) return;
            if(read()[item]!==saved || order.valueAsNumber!==target) return refresh();
            const next=doc.body.firstElementChild;
            if(next?.id!==original.id || next.nextElementSibling)throw new Error();
            const plan=next.querySelector('#tc-basket');
            if(!plan || Number(plan.dataset.needed)!==target-amount) {
                reset(next.querySelector('.tc-note')?.textContent || 'No plan available. Showing the original order.');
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
            if(request===controller) reset('Could not check these stacks. Showing the original order. Try again.');
        } finally {
            if(request===controller) {
                request=undefined;
                panel.removeAttribute('aria-busy');
                label();
            }
        }
    }
    form.addEventListener('submit',event=>{
        event.preventDefault();
        const amount=count.valueAsNumber;
        if(!panel.hidden && count.validity.valid && amount>0 && amount<=Math.min(saved,target)) {
            void recalculate(amount);
        }
    });
    count.addEventListener('input',()=>{reset();label();});
    restore.addEventListener('click',()=>{reset('Showing the full order.');label();apply.focus();});
    order.addEventListener('input',refresh);
    document.addEventListener('click',event=>{
        if (!used || event.defaultPrevented || event.button!==0 ||
            event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
        const link=event.target.closest('#tc-basket .tc-basket-plans a, #tc-basket .tc-pager a');
        if (!link || !visible.contains(link)) return;
        event.preventDefault();
        void recalculate(used,link);
    });
    addEventListener('ultros:stock',refresh);
    addEventListener('storage',event=>{
        if(!event.key || event.key==='ultros.craft.on_hand.v1') refresh();
    });
    addEventListener('pageshow',refresh);
    refresh();
}
