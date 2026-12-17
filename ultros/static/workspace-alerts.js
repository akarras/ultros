// Account rule controls. Normal form submissions remain available if the
// browser cannot install a worker or get permission to deliver Web Push.
// The preview mirrors baseline_is_usable and the inclusive integer check in
// is_below_median. Never substitute NQ history for missing HQ sales.
export function medianPreview(variants,hq,percent,minSales){
    const row=variants.find(v=>v.hq===hq);
    if(!row || row.confidence_band==='unusable' || !(row.cleaned_sample_size_30d>=minSales)
        || !Number.isSafeInteger(row.p50_30d) || row.p50_30d<=0)return;
    return {median:row.p50_30d,cap:Math.floor(row.p50_30d*(100-percent)/100)};
}

function showMedians(output,el,{signal,effect}){
    const form=output.form, f=form.elements, min=Number(output.dataset.minSales);
    const item=f.namedItem('item').value;
    const readPercent=()=>f.percent.validity.valid?f.percent.valueAsNumber:null;
    const market=signal(f.market.value);
    const percent=signal(readPercent());
    const hqOnly=signal(!!f.hq?.checked);
    const report=signal(null);
    const gil=n=>el('span',n.toLocaleString('en'),'tc-gil');
    let request;
    async function load(scope,signal){
        try{
            const res=await fetch('/api/v1/item_stats/'+encodeURIComponent(scope)+'/'+item,{signal});
            if(!res.ok)throw new Error();
            const data=await res.json();
            if(signal.aborted)return;
            if(data.item_id!==Number(item)||!Array.isArray(data.variants))throw new Error();
            report.set({variants:data.variants});
        }catch{
            if(!signal.aborted)report.set({error:'Median preview unavailable. You can still save the alert.'});
        }
    }
    // Only a market change needs a new quote. Edits made while it is
    // pending are read when the response arrives, including a form reset.
    effect(()=>{
        request?.abort();
        request=new AbortController();
        report.set(null);
        void load(market(),request.signal);
    });
    effect(()=>{
        const data=report();
        if(!data || data.error){
            output.textContent=data?.error||'Checking 30-day sales…';
            return;
        }
        const discount=percent();
        if(discount===null){
            output.textContent='Enter a whole percentage from '+f.percent.min+' to '+f.percent.max+'.';
            return;
        }
        output.replaceChildren();
        for(const hq of (hqOnly()?[true]:f.hq?[false,true]:[false])){
            const row=el('span',hq?'HQ · ':'NQ · ');
            const preview=medianPreview(data.variants,hq,discount,min);
            if(!preview)row.append('Waiting for reliable sales');
            else{
                row.append('Median ',gil(preview.median));
                if(preview.cap)row.append(' · Alert up to ',gil(preview.cap));
                else row.append(' · No positive price qualifies');
            }
            output.append(row);
        }
    });
    const sync=()=>{
        market.set(f.market.value);
        percent.set(readPercent());
        hqOnly.set(!!f.hq?.checked);
    };
    f.percent.addEventListener('input',sync);
    f.hq?.addEventListener('change',sync);
    f.market.addEventListener('change',sync);
    form.addEventListener('reset',()=>queueMicrotask(sync));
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
        one('.tc-filtered').textContent=needle?matched+' of '+rows.length+' rules':'';
    });
    input.addEventListener('input',()=>query.set(input.value));
    filter.hidden=false;
}

export function enable(ctx){
    const {one,all,viewer,el,state}=ctx;
    const preview=one('#tc-alert-median');
    const filter=one('.tc-rule-filter');
    if(preview||filter)state().then(runtime=>{
        if(preview)showMedians(preview,el,runtime);
        if(filter)filterRules(filter,ctx,runtime);
    }).catch(()=>{ /* The saved rules and native form are already visible. */ });
    function bind(form){
        const toggles=all('input[name=endpoint]',form);
        if(!toggles.length)return;
        const change=()=>toggles[0].setCustomValidity(toggles.some(t=>t.checked)?'':'Choose at least one destination.');
        for(const input of toggles)input.onchange=change;
        change();
    }
    all('.tc-rule-form').forEach(bind);
    const push=one('#tc-push-enable');
    if(!push)return;
    const feedback=one('.tc-push-status');
    if(isSecureContext&&'serviceWorker' in navigator&&'PushManager' in window&&'Notification' in window){
        push.hidden=false;
        push.addEventListener('click',async()=>{
            push.disabled=true;
            feedback.textContent='Preparing browser notifications…';
            try{
                if(await Notification.requestPermission()!=='granted'){
                    feedback.textContent='Notifications are blocked. Change permission in this browser’s site settings to enable push.';
                    return;
                }
                const res=await fetch('/api/v1/push/vapid-public-key');
                if(!res.ok){
                    feedback.textContent='Push delivery is currently unavailable. You can still use the inbox.';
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
                location.assign('/alerts?tab=destinations&status=saved');
            }catch{
                feedback.textContent='This browser couldn’t subscribe. Check your connection and signed-in account.';
            }finally{push.disabled=false;}
        });
    }
    // Unsubscribe only this browser, and only after successful deletion of
    // the exact server-owned push endpoint. Other devices stay registered.
    for(const form of all('#tc-destinations [data-push=true]')){
        form.addEventListener('submit',async e=>{
            e.preventDefault();
            const fields=new FormData(form,e.submitter);
            e.submitter.disabled=true;
            try{
                const res=await fetch(form.action,{method:'POST',body:new URLSearchParams(fields),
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
                location.assign('/alerts?tab=destinations&status=removed');
            }catch{
                e.submitter.disabled=false;
                one('#tc-alert-message').textContent='Couldn’t confirm removal. Refresh the page to check your account.';
            }
        });
    }
}
