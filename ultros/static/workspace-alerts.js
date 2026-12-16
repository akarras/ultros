// Account rule controls. Normal form submissions remain available if the
// browser cannot install a worker or get permission to deliver Web Push.
export function enable({one,all,viewer}){
    const filter=one('.tc-rule-filter');
    if(filter){
        filter.hidden=false;
        const rows=all('[data-rule]').map(row=>[row,row.innerText.toLowerCase()]);
        const input=one('input',filter);
        input.oninput=()=>{
            const needle=input.value.trim().toLowerCase();
            let matched=0;
            for(const [row,text] of rows){
                row.hidden=!text.includes(needle);
                if(!row.hidden)matched++;
            }
            one('.tc-filtered').textContent=needle?matched+' of '+rows.length+' rules':'';
        };
    }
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
