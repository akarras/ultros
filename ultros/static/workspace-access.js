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
const notice=document.querySelector('#tc-sync');
if(notice){
    const url=new URL(location.href);
    url.searchParams.delete('status');
    history.replaceState(null,'',url);
    import('./workspace-runtime.js'+new URL(import.meta.url).search).then(({mount})=>{
        mount(notice.parentElement);
        let attempts=0;
        const timer=setInterval(()=>{
            if (notice.dataset.done === 'true' || !notice.isConnected) return clearInterval(timer);
            if (document.hidden) return;
            notice.dispatchEvent(new Event(++attempts <= 10 ? 'poll' : 'expire'));
            if (attempts > 10) clearInterval(timer);
        },3000);
    }).catch(()=>{ /* The original status and manual refresh still work. */ });
}

// Save appears once there is something to save.
for (const form of document.querySelectorAll('form[data-quiet]')) {
    const save=form.querySelector('button[name=action]');
    const start=new URLSearchParams(new FormData(form)).toString();
    const sync=()=>{ save.hidden=new URLSearchParams(new FormData(form)).toString()===start; };
    form.addEventListener('input',sync);
    sync();
}
