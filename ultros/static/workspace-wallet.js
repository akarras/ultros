// Reuse the account's existing consent and deletion endpoints. Every action
// is confirmed for a named character (or the entire account) before sending.
const i18n = () => globalThis.__ultrosI18n;
const loc = () => i18n()?.locale?.() || (typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en';
const t = (key, fallback, vars) => i18n()?.t ? i18n().t(key, vars, fallback) : fallback;
export function walletControls({one,all}) {
    const dialog = one('#tc-consent');
    const viewer = one('.tc-tools').dataset.viewer;
    if (!viewer || !dialog?.showModal) return;
    const title = one('h2',dialog);
    const message = one('p',dialog);
    const status = one('output',dialog);
    const confirm = one('[value=confirm]',dialog);
    const cancel = one('[value=cancel]',dialog);
    let pending = false;
    let action;

    for (const button of all('#tc-characters [data-consent]')) {
        const row = button.closest('tr[data-character]');
        const id = row?.dataset.character;
        const name = row && one('th a',row).textContent;
        const intent = button.dataset.consent;
        if (intent !== 'all' && (!id || !/^\d+$/.test(id))) continue;
        const isEn = loc() === 'en';
        const info = {
            pause:['Pause uploads for '+name+'?', 'Your existing gil history will be kept.', isEn ? 'Pause uploads' : t('pause', 'Pause')],
            resume:['Resume uploads for '+name+'?', 'This character can send gil balances and transactions again.', isEn ? 'Resume uploads' : t('resume', 'Resume')],
            delete:['Delete gil history for '+name+'?', 'This permanently removes this character’s balances and transactions and pauses gil uploads. It cannot be undone.', isEn ? 'Delete history' : t('delete', 'Delete')],
            all:['Delete all gil history?', 'Permanently remove gil balances and transactions for every character on this account and pause their gil uploads. This cannot be undone.', isEn ? 'Delete all history' : t('delete', 'Delete')],
        }[intent];
        if (!info) continue;
        button.hidden = false;
        button.setAttribute('aria-haspopup','dialog');
        if (name) button.setAttribute('aria-label',button.textContent.trim()+' for '+name);
        button.addEventListener('click',()=>{
            if (pending) return;
            action = {intent,id};
            [title.textContent,message.textContent,confirm.textContent] = info;
            confirm.classList.toggle('tc-destructive',intent === 'delete' || intent === 'all');
            status.textContent = '';
            confirm.disabled = false;
            dialog.showModal();
            cancel.focus();
        });
    }
    one('#tc-consent-fallback').hidden = true;
    dialog.addEventListener('cancel',e=>{if(pending) e.preventDefault();});
    cancel.addEventListener('click',()=>{if(!pending) dialog.close();});
    dialog.addEventListener('close',()=>{action = null;});
    confirm.addEventListener('click',async()=>{
        if (pending || !action || !dialog.open) return;
        const {intent,id} = action;
        pending = confirm.disabled = cancel.disabled = true;
        status.textContent = loc() === 'en' ? 'Saving…' : t('loading', 'Loading…');
        const all = intent === 'all';
        const path = '/api/v1/user/gil' + (all ? '' : '/characters/'+id+'/consent');
        try {
            const response = await fetch(path+'?viewer='+encodeURIComponent(viewer), {
                cache:'no-store', redirect:'error', method:all ? 'DELETE' : 'POST',
                headers:{'Content-Type':'application/json'},
                body:all ? undefined : JSON.stringify({enabled:intent === 'resume',delete_history:intent === 'delete'}),
            });
            if (!response.ok) throw new Error();
            // An expired login must never look like a successful deletion.
            const updated = await response.json();
            if (!Array.isArray(updated?.characters)) throw new Error();
            const url = new URL(location.href);
            if (all || intent === 'delete') {
                url.searchParams.delete('page');
                url.searchParams.delete('hide');
                if (all || url.searchParams.get('character_id') === id) url.searchParams.delete('character_id');
            }
            url.hash = 'tc-characters';
            if (url.pathname+url.search === location.pathname+location.search) {
                history.replaceState(history.state,'',url);
                location.reload();
            } else location.replace(url);
        } catch {
            status.textContent = 'Could not confirm this change. Reload to check your signed-in account and settings.';
            pending = cancel.disabled = false;
            cancel.focus();
        }
    });
}
