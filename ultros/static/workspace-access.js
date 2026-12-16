// The HTML forms work before this small enhancement runs. Do not embed any
// account content in local storage, timers or analytics.
for (const btn of document.querySelectorAll('.tc-copy-access')) {
    const link=btn.closest('li').querySelector('a.tc-invite-link');
    const status=btn.closest('section').querySelector('.tc-copy-status');
    btn.hidden=false;
    btn.addEventListener('click',async()=>{
        try{
            await navigator.clipboard.writeText(link.href);
            status.textContent='Invite link copied.';
            btn.textContent='Copied';
            setTimeout(()=>{btn.textContent='Copy link';},2000);
        }catch{
            link.textContent=link.href;
            window.getSelection()?.selectAllChildren(link);
            status.textContent='Use Copy on the selected link.';
        }
    });
}

// Do not reload over a name typed while reconciliation is running.
const root=document.querySelector('#tc-group[data-watch=true]');
if(root){
    const notice=root.querySelector('.tc-notice');
    const url=new URL(location.href);
    url.searchParams.delete('status');
    history.replaceState(null,'',url);
    const latest=Date.parse(root.dataset.sync)||0;
    let attempts=0;
    async function refresh(){
        if(document.hidden)return;
        try{
            const response=await fetch('/api/v1/group/'+root.dataset.group,{cache:'no-store'});
            if(response.status===401||response.status===403)return;
            if(response.ok){
                const {roles}=await response.json();
                if(roles.some(role=>Date.parse(role.last_synced_at)>latest)){
                    notice.textContent='Discord sync complete. ';
                    const a=document.createElement('a');
                    a.href=url;
                    a.textContent='Refresh roles';
                    notice.append(a);
                    return;
                }
            }
        }catch{ /* A temporary outage can recover on the next check. */ }
        if(++attempts<10) setTimeout(refresh,3000);
        else notice.textContent='No new sync time yet. Refresh this page later to check.';
    }
    setTimeout(refresh,3000);
}
