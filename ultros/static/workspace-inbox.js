// Signed-in pages load a count, not the full event history. Anonymous visits
// with no local rules or inbox skip this module entirely.
const i18n = () => globalThis.__ultrosI18n;
const loc = () => i18n()?.locale?.() || (typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en';
const bcp = () => i18n()?.bcp47?.() || (loc() === 'cn' ? 'zh-Hans' : loc() === 'tc' ? 'zh-Hant' : loc());
const fmtNum = (n, opts) => i18n()?.fmtNum ? i18n().fmtNum(n, opts) : new Intl.NumberFormat(bcp(), opts).format(n);
const t = (key, fallback, vars) => i18n()?.t ? i18n().t(key, vars, fallback) : fallback;
const guestKey='ultros.guest_alerts.v1';
const historyKey='ultros.inbox.local.v1';

// Keep explicit deep links useful without scripting. When someone changes
// the form, carry the draft into sign-in or another alert for the same item.
function itemDraft({one,all,signal,navHref = href => href}){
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
        item.href=navHref('/item/'+encodeURIComponent(f.market.value)+'/'+f.namedItem('item').value+(f.hq?.checked?'?quality=hq':''));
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

// Document-lifetime inbox state so Topcoat soft navigations keep the live
// WebSocket and cached unread count intact instead of closing/re-POSTing
// on every page transition. Page-specific #tc-alerts handlers still bind
// to each navigation's contentScope signal.
let activeSession = null;

function createSession(ctx) {
    const viewerKey = String(ctx.viewer || '');
    const account = !!ctx.viewer;
    const lifecycle = new AbortController();
    const docSignal = lifecycle.signal;
    let socket, timer, stopped = false, suspended = false, delay = 1000;
    let serverUnread = Number(ctx.one('#tc-alerts')?.dataset.unread) || 0;
    let sequence = 0, subscription, checkCount, countDelay = 1000;
    let current = ctx;
    let guestBgLoaded = false;

    function ensureNavBadge() {
        const nav = current.one('.side-nav-item:is([href="/alerts"],[href^="/alerts?"])');
        if (nav && !current.one('.tc-unread', nav)) {
            const badge = current.el('span', '', 'tc-unread');
            badge.dataset.badge = 'true';
            nav.append(badge);
        }
    }
    function counts() {
        ensureNavBadge();
        const badges = current.all('[data-badge]');
        const local = current.read(historyKey);
        const unread = serverUnread + (Array.isArray(local) ? local.filter(i => i && !i.read).length : 0);
        const count = unread ? fmtNum(unread) : '';
        const text = unread > 99 ? fmtNum(99) + '+' : count;
        const label = unread ? t('inbox_unread_sr', count + ' unread notifications', {count}) : '';
        for (const badge of badges) {
            if (badge.textContent !== text) badge.textContent = text;
            if (unread) {
                if (badge.getAttribute('aria-label') !== label) badge.setAttribute('aria-label', label);
            } else if (badge.hasAttribute('aria-label')) {
                badge.removeAttribute('aria-label');
            }
        }
    }
    function announce(title, body) {
        if (document.hidden && window.Notification?.permission === 'granted') {
            try { new Notification(title, {body}); } catch { /* mobile requires push */ }
        }
        const page = current.one('#tc-alerts');
        if (page) {
            const message = current.one('#tc-alert-message');
            message?.replaceChildren(title + ' ', current.link('/alerts?tab=inbox', loc() === 'en' ? 'View inbox' : t('alerts', 'Alerts')));
        } else if (!document.hidden) {
            const notice = current.one('#tc-toast') || current.el('div', '', 'tc-notice');
            notice.id = 'tc-toast';
            notice.role = 'status';
            notice.replaceChildren(current.link('/alerts?tab=inbox', title));
            if (!notice.isConnected) current.one('#ultros-workspace')?.append(notice);
            clearTimeout(notice.expiry);
            notice.expiry = setTimeout(() => { if (!notice.matches(':focus-within')) notice.remove(); }, 8000);
        }
    }
    function disconnect() {
        clearTimeout(checkCount);
        checkCount = null;
        clearTimeout(timer);
        timer = null;
        const previous = socket;
        socket = null;
        previous?.close();
    }
    function teardown(clearActive = true) {
        stopped = true;
        ++sequence;
        disconnect();
        lifecycle.abort();
        if (clearActive && activeSession === session) activeSession = null;
    }
    function retry() {
        disconnect();
        if (stopped || suspended || !navigator.onLine) return;
        timer = setTimeout(account ? refresh : connect, delay);
        delay = Math.min(delay * 2, 60000);
    }
    function connect() {
        if (stopped || suspended || socket || !subscription || !navigator.onLine) return;
        const url = new URL('/api/v1/realtime/events', location.href);
        url.protocol = location.protocol === 'https:' ? 'wss:' : 'ws:';
        try { socket = new WebSocket(url); } catch { retry(); return; }
        const channel = socket;
        timer = setTimeout(retry, 15000);
        channel.onopen = () => { if (socket === channel) channel.send(JSON.stringify(subscription.message)); };
        channel.onclose = () => { if (socket === channel) retry(); };
        channel.onmessage = ({data}) => {
            if (socket !== channel) return;
            let payload;
            try { payload = JSON.parse(data); } catch { return; }
            if (payload.Subscribed) {
                clearTimeout(timer);
                delay = 1000;
            }
            const event = payload.SubscriptionEvent?.event;
            if (payload.Error || event?.Error) { retry(); return; }
            if (payload.Stale || event?.Stale) { retry(); return; }
            if (event) subscription.receive(event);
        };
    }
    function subscribe(message, receive) {
        disconnect();
        subscription = message ? {message, receive} : null;
        connect();
    }
    function accountEvent({Notification: row}) {
        if (!row) return;
        announce(row.title || (loc() === 'en' ? 'New Ultros notification' : t('alerts', 'Alerts')), row.body || '');
        clearTimeout(checkCount);
        checkCount = setTimeout(refresh, 350);
    }
    async function refresh() {
        if (!account || stopped || suspended) return;
        clearTimeout(checkCount);
        const seq = ++sequence;
        try {
            const {notificationCount} = await current.state();
            const [count, active] = await notificationCount(current.viewer);
            if (seq !== sequence || stopped || suspended) return;
            if (count === 'changed') {
                teardown(false);
                serverUnread = 0;
                counts();
                if (current.one('#tc-alerts')) {
                    const msg = current.one('#tc-alert-message');
                    if (msg) msg.textContent = msg.dataset?.accountChanged || 'Account changed. Refresh before continuing.';
                }
                return;
            }
            if (count === 'retry') throw new Error();
            countDelay = 1000;
            serverUnread = Number(count);
            counts();
            if (active && !socket) {
                subscribe({SubscribeNotifications: {subscription_id: 1, expected_user_id: current.viewer}}, accountEvent);
            } else if (!active) disconnect();
        } catch (error) {
            if (seq !== sequence || error?.name === 'AbortError' || !navigator.onLine) return;
            if (!socket) return retry();
            // A count read can fail while notifications are still arriving.
            // Retry only the read and leave the subscribed socket intact.
            clearTimeout(checkCount);
            checkCount = setTimeout(refresh, countDelay);
            countDelay = Math.min(countDelay * 2, 60000);
        }
    }
    function resume() {
        if (stopped || suspended) return;
        if (account) void refresh();
        else connect();
    }
    // Keep listening for alerts in a hidden tab until the browser freezes it.
    // Waking must never undo an account-change stop.
    function suspend() {
        if (suspended) return;
        suspended = true;
        ++sequence;
        disconnect();
    }
    function wake() {
        if (!suspended || stopped) return;
        suspended = false;
        resume();
    }
    addEventListener('pagehide', e => {
        if (e?.persisted) suspend();
        else teardown(true);
    }, {signal: docSignal});
    addEventListener('pageshow', wake, {signal: docSignal});
    document.addEventListener('freeze', suspend, {signal: docSignal});
    document.addEventListener('resume', wake, {signal: docSignal});
    document.addEventListener('ultros:translations', counts, {signal: docSignal});
    addEventListener('online', resume, {signal: docSignal});
    addEventListener('offline', disconnect, {signal: docSignal});
    document.addEventListener('visibilitychange', () => { if (!document.hidden) resume(); }, {signal: docSignal});
    addEventListener('storage', e => { if (e.key === historyKey || !e.key) counts(); }, {signal: docSignal});

    const session = {
        viewerKey,
        account,
        counts,
        announce,
        subscribe,
        refreshInbox() {
            if (!socket) void refresh();
        },
        teardown,
        isStopped: () => stopped,
        update(nextCtx) {
            current = nextCtx;
            const page = nextCtx.one('#tc-alerts');
            if (page?.dataset.unread != null) {
                serverUnread = Number(page.dataset.unread) || 0;
            }
            counts();
        },
        ensureGuestBackground(nextCtx) {
            if (guestBgLoaded || account) return;
            if (!nextCtx.read(guestKey)?.length && !nextCtx.read(historyKey)?.length) return;
            guestBgLoaded = true;
            const bgServices = {
                ...nextCtx,
                page: null,
                signal: docSignal,
                counts,
                announce,
                subscribe,
                guestKey,
                historyKey,
            };
            import('./workspace-guest-alerts.js' + nextCtx.revision)
                .then(({enable}) => !docSignal.aborted && enable(bgServices))
                .catch(() => { guestBgLoaded = false; });
        },
    };
    counts();
    if (account) void refresh();
    return session;
}

export function notifications(ctx) {
    const {one, viewer, read, revision, signal} = ctx;
    const page = one('#tc-alerts');
    const viewerKey = String(viewer || '');
    if (activeSession && activeSession.viewerKey !== viewerKey) {
        activeSession.teardown(true);
    }
    if (!activeSession) {
        activeSession = createSession(ctx);
    } else {
        activeSession.update(ctx);
    }
    if (activeSession.isStopped()) {
        if (page) {
            const msg = one('#tc-alert-message');
            if (msg) msg.textContent = msg.dataset?.accountChanged || 'Account changed. Refresh before continuing.';
        }
        return;
    }
    const pageServices = {
        ...ctx,
        page,
        counts: activeSession.counts,
        announce: activeSession.announce,
        subscribe: activeSession.subscribe,
        refreshInbox: activeSession.refreshInbox,
        guestKey,
        historyKey,
    };
    if (page) {
        itemDraft(ctx);
        if (activeSession.account) {
            import('./workspace-alerts.js' + revision)
                .then(({enable}) => !signal?.aborted && enable(pageServices))
                .catch(() => {});
        }
        if (!activeSession.account || read(guestKey)?.length || read(historyKey)?.length) {
            import('./workspace-guest-alerts.js' + revision)
                .then(({enable}) => !signal?.aborted && enable(pageServices))
                .catch(() => {
                    if (!signal?.aborted) {
                        const msg = one('#tc-alert-message');
                        if (msg) msg.textContent = msg.dataset?.loadFailed || 'Couldn’t load browser alerts. Your saved data has not been changed.';
                    }
                });
        }
    } else {
        activeSession.ensureGuestBackground(ctx);
    }
}
