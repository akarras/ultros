// Account rule controls. Normal form submissions remain available if the
// browser cannot install a worker or get permission to deliver Web Push.
// Market changes rerun the shard. Percent and quality stay local even
// while the market is loading, so edits never request another baseline.
const i18n = () => globalThis.__ultrosI18n;
const t = (key, fallback, vars) => i18n()?.t?.(key, vars, '') || fallback;
const loc = () => i18n()?.locale?.() || (typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en';
const bcp = () => i18n()?.bcp47?.() || (loc() === 'cn' ? 'zh-Hans' : loc() === 'tc' ? 'zh-Hant' : loc());
const fmtNum = (n, opts) => i18n()?.fmtNum ? i18n().fmtNum(n, opts) : new Intl.NumberFormat(bcp(), opts).format(n);
export const priceCap=(median,percent)=>Math.floor(median*(100-percent)/100);

function showMedians(output,{send,mount},signal){
    const form=output.form, f=form.elements;
    const fragment=document.importNode(document.getElementById('tc-median-panel').content,true);
    mount(fragment,signal);
    const panel=fragment.firstElementChild;
    const invalid=document.createElement('span');
    const {min,max}=f.percent;
    function sync(){
        invalid.textContent=t('below_median_alert_err_percent_range','Enter a whole percentage from '+min+' to '+max+'.',{min,max});
        invalid.hidden=f.percent.validity.valid;
        panel.hidden=!invalid.hidden;
        for(const row of panel.querySelectorAll('[data-hq]')){
            row.hidden=row.dataset.hq==='true'?!f.hq:!!f.hq?.checked;
            const median=row.querySelector('[data-median]')?.dataset.median;
            if(!median||!invalid.hidden)continue;
            const cap=priceCap(Number(median),f.percent.valueAsNumber);
            const [label,amount]=row.querySelector('[data-cap]').children;
            label.textContent=' · '+(cap?t('alert_up_to','Alert up to')+' ':t('alert_no_price','No positive price qualifies'));
            amount.textContent=cap?fmtNum(cap):'';
        }
    }
    const observer=new MutationObserver(sync);
    if(loc()!=='en' && !i18n()?.ready?.())document.addEventListener('ultros:translations',sync,{once:true,signal});
    observer.observe(panel,{childList:true});
    signal?.addEventListener('abort',()=>observer.disconnect(),{once:true});
    const load=()=>{send(panel,'market',f.market.value);sync();};
    f.percent.addEventListener('input',sync,{signal});
    f.hq?.addEventListener('change',sync,{signal});
    f.market.addEventListener('change',load,{signal});
    form.addEventListener('reset',()=>queueMicrotask(load),{signal});
    output.replaceChildren(fragment,invalid);
    load();
}

function filterRules(filter,{one,all},{signal,effect}){
    const rows=all('[data-rule]').map(row=>[row,row.innerText.toLowerCase()]);
    const input=one('input',filter);
    const query=signal(input.value);
    effect(()=>{
        const needle=query().trim().toLowerCase();
        let matched=0;
        for(const [row,text] of rows){
            row.hidden=!text.includes(needle);
            if(!row.hidden)matched++;
        }
        one('.tc-filtered').textContent=needle?fmtNum(matched)+' of '+fmtNum(rows.length)+' rules':'';
    });
    input.addEventListener('input',()=>query.set(input.value));
    filter.hidden=false;
}

export function enable(ctx){
    const {one,all,viewer,signal,state}=ctx;
    const preview=one('#tc-alert-median');
    const filter=one('.tc-rule-filter');
    if(preview||filter)state().then(runtime=>{
        if(preview)showMedians(preview,runtime,signal);
        if(filter)filterRules(filter,ctx,runtime);
    }).catch(()=>{ /* The saved rules and native form are already visible. */ });
    function bind(form){
        const toggles=all('input[name=endpoint]',form);
        if(!toggles.length)return;
        const change=()=>toggles[0].setCustomValidity(toggles.some(t=>t.checked)?'':
            t('alert_drawer_err_endpoint_required','Choose at least one destination.'));
        for(const input of toggles)input.onchange=change;
        // Validate immediately even if loading the dictionary is slow or fails.
        if(loc()!=='en' && !i18n()?.ready?.())document.addEventListener('ultros:translations',change,{once:true,signal});
        change();
    }
    all('.tc-rule-form').forEach(bind);
    const push=one('#tc-push-enable');
    if(!push)return;
    const feedback=one('.tc-push-status');
    function report(node,key,fallback){
        node.textContent=t(key,fallback);
        if(loc()!=='en'&&!i18n()?.ready?.())document.addEventListener('ultros:translations',()=>{
            if(node.textContent===fallback)node.textContent=t(key,fallback);
        },{once:true,signal});
    }
    if(isSecureContext&&'serviceWorker' in navigator&&'PushManager' in window&&'Notification' in window){
        push.hidden=false;
        push.addEventListener('click',async()=>{
            push.disabled=true;
            report(feedback,'alert_push_wait','Preparing browser notifications…');
            try{
                if(await Notification.requestPermission()!=='granted'){
                    report(feedback,'alert_push_blocked','Notifications are blocked. Change permission in this browser’s site settings to enable push.');
                    return;
                }
                const res=await fetch('/api/v1/push/vapid-public-key');
                if(!res.ok){
                    report(feedback,'alert_push_unavailable','Push delivery is currently unavailable. You can still use the inbox.');
                    return;
                }
                const {key}=await res.json();
                const bytes=Uint8Array.from(atob(key.replaceAll('-','+').replaceAll('_','/')),c=>c.charCodeAt(0));
                await navigator.serviceWorker.register('/service-worker.js');
                const worker=await navigator.serviceWorker.ready;
                const subscription=await worker.pushManager.subscribe({applicationServerKey:bytes,userVisibleOnly:true});
                const {endpoint,keys}=subscription.toJSON();
                const saved=await fetch('/market-beta/alerts/'+viewer+'/push',{
                    method:'POST',headers:{'Content-Type':'application/json'},
                    body:JSON.stringify({endpoint,p256dh:keys.p256dh,auth:keys.auth,user_agent:navigator.userAgent})
                });
                if(!saved.ok)throw new Error();
                if(push.isConnected)ctx.visit('/alerts?tab=destinations&status=saved');
            }catch{
                report(feedback,'alert_push_failed','This browser couldn’t subscribe. Check your connection and signed-in account.');
            }finally{push.disabled=false;}
        });
    }
    // Unsubscribe only this browser, and only after successful deletion of
    // the exact server-owned push endpoint. Other devices stay registered.
    for(const form of all('#tc-destinations [data-push=true]')){
        form.addEventListener('submit',async e=>{
            e.preventDefault();
            const button=e.submitter||one('button[value=remove]',form);
            if(!button||button.disabled)return;
            const fields=new FormData(form,button);
            button.disabled=true;
            try{
                const res=await fetch(form.getAttribute('action'),{method:'POST',body:new URLSearchParams(fields),
                    headers:{'X-Ultros-Unsubscribe':'1'},redirect:'error'});
                if(!res.ok)throw new Error();
                const result=await res.json();
                if(result.push_endpoint){
                    try{
                        const worker=await navigator.serviceWorker?.getRegistration();
                        const local=await worker?.pushManager.getSubscription();
                        if(local?.endpoint===result.push_endpoint)await local.unsubscribe();
                    }catch{ /* Removal has already been committed on the server. */ }
                }
                if(form.isConnected&&!signal?.aborted)ctx.visit('/alerts?tab=destinations&status=removed');
            }catch{
                button.disabled=false;
                if(!form.isConnected||signal?.aborted)return;
                const message=one('#tc-alert-message');
                if(message){
                    report(message,'alert_remove_unconfirmed','Couldn’t confirm removal. Refresh the page to check your account.');
                    button.setAttribute('aria-describedby',message.id);
                }
                if(document.activeElement===document.body)button.focus();
            }
        });
    }
}
