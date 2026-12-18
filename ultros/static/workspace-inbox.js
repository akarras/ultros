// Signed-in pages load a count, not the full event history. Anonymous visits
// with no local rules or inbox skip this module entirely.
const guestKey='ultros.guest_alerts.v1';
const historyKey='ultros.inbox.local.v1';

// Keep explicit deep links useful without scripting. When someone changes
// the form, carry the draft into sign-in or another alert for the same item.
function itemDraft({one,all,signal}){
    const form=one('#tc-new-rule[data-item=true]');
    if(!form)return;
    const f=form.elements;
    const login=one('#tc-alert-login'),item=one('#tc-alert-item');
    const links=all('.tc-alert-kinds a,#tc-alert-change');
    function apply(url){
        const q=url.searchParams;
        q.set('market',f.market.value);
        q.set('cooldown',f.cooldown.value);
        if(f.hq?.checked)q.set('hq','1');
        else q.delete('hq');
        if(f.price&&q.has('item')){
            if(f.price.validity.valid)q.set('price',String(f.price.valueAsNumber));
            else q.delete('price');
        }
        return url.pathname+url.search;
    }
    function sync(){
        item.href='/item/'+encodeURIComponent(f.market.value)+'/'+f.namedItem('item').value+(f.hq?.checked?'?quality=hq':'');
        for(const a of links)a.href=apply(new URL(a.href));
        if(login){
            const url=new URL(login.href);
            url.searchParams.set('next',apply(new URL(url.searchParams.get('next'),location.href)));
            login.href=url;
        }
    }
    form.addEventListener('input',sync, {signal});
    form.addEventListener('change',sync, {signal});
    sync();
}

export function notifications(ctx) {
    const {one,all,el,link,viewer,read,revision}=ctx;
    const page=one('#tc-alerts');
    const account=!!viewer;
    let socket,timer,stopped=false,suspended=false,delay=1000,serverUnread=Number(page?.dataset.unread)||0;
    let sequence=0,subscription,checkCount;
    const badges=all('[data-badge]');
    const nav=one('.side-nav-item[href="/alerts"]');
    if(nav && !one('.tc-unread', nav)){
        const badge=el('span','','tc-unread');
        nav.append(badge);
        badges.push(badge);
    }
    function counts(){
        const local=read(historyKey);
        const unread=serverUnread+(Array.isArray(local)?local.filter(i=>i&&!i.read).length:0);
        for(const badge of badges){
            badge.textContent=unread?(unread>99?'99+':String(unread)):'';
            if(unread)badge.setAttribute('aria-label',unread+' unread notifications');
            else badge.removeAttribute('aria-label');
        }
    }
    counts();
    function announce(title,body){
        if(document.hidden && window.Notification?.permission==='granted'){
            try{new Notification(title,{body});}catch{ /* mobile requires push */ }
        }
        if(page){
            const message=one('#tc-alert-message');
            message.replaceChildren(title+' ',link('/alerts?tab=inbox','View inbox'));
        }else if(!document.hidden){
            const notice=one('#tc-toast')||el('div','','tc-notice');
            notice.id='tc-toast';
            notice.role='status';
            notice.replaceChildren(link('/alerts?tab=inbox',title));
            if(!notice.isConnected)one('#ultros-workspace').append(notice);
            clearTimeout(notice.expiry);
            notice.expiry=setTimeout(()=>{if(!notice.matches(':focus-within'))notice.remove();},8000);
        }
    }
    function disconnect(){
        clearTimeout(timer);
        const previous=socket;
        socket=null;
        previous?.close();
    }
    function retry(){
        disconnect();
        if(stopped||suspended||!navigator.onLine)return;
        timer=setTimeout(account?refresh:connect,delay);
        delay=Math.min(delay*2,60000);
    }
    function connect(){
        if(stopped||suspended||socket||!subscription||!navigator.onLine)return;
        const url=new URL('/api/v1/realtime/events',location.href);
        url.protocol=location.protocol==='https:'?'wss:':'ws:';
        try{socket=new WebSocket(url);}catch{retry();return;}
        const channel=socket;
        timer=setTimeout(retry,15000);
        channel.onopen=()=>{if(socket===channel)channel.send(JSON.stringify(subscription.message));};
        channel.onclose=()=>{if(socket===channel)retry();};
        channel.onmessage=({data})=>{
            if(socket!==channel)return;
            let payload;
            try{payload=JSON.parse(data);}catch{return;}
            if(payload.Subscribed){
                clearTimeout(timer);
                delay=1000;
            }
            const event=payload.SubscriptionEvent?.event;
            if(payload.Error||event?.Error){retry();return;}
            if(payload.Stale||event?.Stale){retry();return;}
            if(event)subscription.receive(event);
        };
    }
    function subscribe(message,receive){
        disconnect();
        subscription=message?{message,receive}:null;
        connect();
    }
    function accountEvent({Notification:row}){
        if(!row)return;
        announce(row.title||'New Ultros notification',row.body||'');
        clearTimeout(checkCount);
        checkCount=setTimeout(refresh,350);
    }
    async function refresh(){
        if(!account||stopped||suspended)return;
        const current=++sequence;
        try{
            const {notificationCount}=await ctx.state();
            const [count,active]=await notificationCount(viewer);
            if(current!==sequence||stopped||suspended)return;
            if(count==='changed'){
                stopped=true;
                disconnect();
                serverUnread=0;
                counts();
                if(page)one('#tc-alert-message').textContent='Account changed. Refresh before continuing.';
                return;
            }
            if(count==='retry')throw new Error();
            serverUnread=Number(count);
            counts();
            if(active&&!socket){
                subscribe({SubscribeNotifications:{subscription_id:1,expected_user_id:viewer}},accountEvent);
            }else if(!active)disconnect();
        }catch(error){if(current===sequence&&error.name!=='AbortError'&&!socket)retry();}
    }
    const services={...ctx,page,counts,announce,subscribe,guestKey,historyKey};
    if(page)itemDraft(ctx);
    if(account)void refresh();
    if(page&&account)import('./workspace-alerts.js'+revision).then(({enable})=>enable(services)).catch(()=>{});
    if((page&&!account)||read(guestKey)?.length||read(historyKey)?.length){
        import('./workspace-guest-alerts.js'+revision).then(({enable})=>enable(services)).catch(()=>{
            if(page)one('#tc-alert-message').textContent='Couldn’t load browser alerts. Your saved data has not been changed.';
        });
    }
    function resume(){
        if(account)void refresh();
        else connect();
    }
    // Keep listening for alerts in a hidden tab until the browser freezes it.
    // Waking must never undo an account-change stop.
    function suspend(){
        if(suspended)return;
        suspended=true;
        ++sequence;
        clearTimeout(checkCount);
        disconnect();
    }
    function wake(){
        if(!suspended)return;
        suspended=false;
        resume();
    }
    const {signal} = ctx;
    signal?.addEventListener('abort',suspend,{once:true});
    addEventListener('pagehide',suspend, {signal});
    addEventListener('pageshow',wake, {signal});
    document.addEventListener('freeze',suspend, {signal});
    document.addEventListener('resume',wake, {signal});
    addEventListener('online',resume, {signal});
    addEventListener('offline',disconnect, {signal});
    document.addEventListener('visibilitychange',()=>{if(!document.hidden)resume();}, {signal});
    addEventListener('storage',e=>{if(e.key===historyKey||!e.key)counts();}, {signal});
}
