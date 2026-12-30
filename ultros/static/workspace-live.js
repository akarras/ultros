const runtime = () => import('./workspace-runtime.js'+new URL(import.meta.url).search);
const i18n = () => globalThis.__ultrosI18n;
const loc = () => i18n()?.locale?.() || (typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en';
const bcp = () => i18n()?.bcp47?.() || (loc() === 'cn' ? 'zh-Hans' : loc() === 'tc' ? 'zh-Hant' : loc());
const fmtDate = (d, opts) => {
    if (i18n()?.fmtDate) return i18n().fmtDate(d, opts);
    const v = d instanceof Date ? d : new Date(d);
    return Number.isNaN(v.getTime()) ? '' : new Intl.DateTimeFormat(bcp(), opts).format(v);
};
const t = (key, fallback, vars) => i18n()?.t ? i18n().t(key, vars, fallback) : fallback;

// A listing delta can't tell us the new cheapest price after a removal.
// Subscribe to just the markets on the page, then ask the server to reprice
// after bursts. No sockets or refreshes for hidden or paused pages.
export function watchMarkets({subscriptions, relevant, update, toggle, status, initial = false, resync, onToggle, isDenied, rejected, needsRescan, signal}) {
    if (!window.WebSocket || !subscriptions.length) return;
    let socket, retry, expiry, scheduled, request, rescan;
    let paused = false, hidden = document.hidden, stopped = false, checkingAccess = false;
    let dirty = initial, next = 0, backoff = 1000;
    const active = () => !stopped && !hidden && !paused && navigator.onLine;
    function state(text, live = false) {
        status.textContent = text;
        status.classList.toggle('tc-online',live);
    }

    function schedule() {
        dirty = true;
        if (!active() || request || scheduled) return;
        scheduled = setTimeout(refresh,Math.max(600,next-Date.now()));
    }
    async function refresh() {
        scheduled = null;
        if (!active()) return;
        dirty = false;
        const current = request = new AbortController();
        const timeout = setTimeout(()=>current.abort(),15000);
        try {
            const result = await update(current.signal);
            if (request !== current || !active()) return;
            if (checkingAccess && result !== 'stop') {
                // Reestablish the relay even if a draft held back rendering.
                // The next handshake checks for changes during this read.
                reconnect();
                return;
            }
            if (result === 'held') {
                // A full-editor draft pauses rendering, not the permission
                // subscription. Resume on storage changes or invalidation.
                state('Local edits pending');
                return;
            }
            if (result === 'busy') {
                dirty = true;
                next = Date.now()+1500;
                state('Update pending');
                return;
            }
            if (result === 'stop') {
                stopped = true;
                disconnect();
                if (toggle) toggle.hidden = true;
                return;
            }
            if (result === 'changed') {
                disconnect();
                // Cover events between reading the new filters and subscribing.
                dirty = true;
                connect();
            }
            if (socket?.readyState === WebSocket.OPEN && result !== 'changed') {
                state('Live · ' + fmtDate(new Date(), {timeStyle:'medium'}),true);
                clearTimeout(rescan);
                if (needsRescan?.()) rescan = setTimeout(schedule,60000);
            }
            next = Date.now()+2500;
        } catch {
            if (request !== current || !active()) return;
            state('Refresh failed · Retrying');
            next = Date.now()+10000;
            dirty = true;
        } finally {
            clearTimeout(timeout);
            if (request === current) {
                request = null;
                if (dirty) schedule();
            }
        }
    }
    function disconnect() {
        checkingAccess = false;
        clearTimeout(rescan);
        clearTimeout(scheduled);
        clearTimeout(expiry);
        clearTimeout(retry);
        scheduled = retry = null;
        request?.abort();
        request = null;
        const current = socket;
        socket = null;
        current?.close();
    }
    function reconnect() {
        disconnect();
        if (!active()) return;
        resync?.();
        dirty = true; // We may have missed a market update while disconnected.
        state('Reconnecting…');
        retry = setTimeout(connect,backoff);
        backoff = Math.min(30000,backoff*2);
    }
    function connect() {
        if (!active() || socket) return;
        if (!subscriptions.length) {
            if (toggle) toggle.hidden = true;
            state('Market snapshot');
            return;
        }
        state('Connecting…');
        const url = new URL('/api/v1/realtime/events',location.href);
        url.protocol = location.protocol === 'https:' ? 'wss:' : 'ws:';
        try { socket = new WebSocket(url); }
        catch { reconnect(); return; }
        const channel = socket;
        const pending = new Set(subscriptions.map(x=>
            (x.AddSubscribe ?? x.SubscribeList ?? x.SubscribeRetainers).subscription_id));
        expiry = setTimeout(reconnect,15000);
        channel.onopen = ()=>{
            if (socket !== channel) return;
            for (const subscription of subscriptions) channel.send(JSON.stringify(subscription));
        };
        channel.onclose = ()=>{ if (socket === channel) reconnect(); };
        channel.onmessage = event=>{
            if (socket !== channel) return;
            let message;
            try { message = JSON.parse(event.data); } catch { return; }
            if (message?.Subscribed && pending.delete(message.Subscribed.subscription_id) && !pending.size) {
                clearTimeout(expiry);
                state('Live',true);
                backoff = 1000;
                if (dirty) schedule();
            }
            const change = message?.SubscriptionEvent;
            const error = message?.Error || change?.event?.Error;
            if (error) {
                if (!rejected) { reconnect(); return; }
                if (!isDenied?.(error.message,change?.subscription_id)) {
                    // A failed relay may never acknowledge a new subscription.
                    // Check with the authorized snapshot before reconnecting.
                    disconnect();
                    resync?.();
                    checkingAccess = true;
                    state('Checking access…');
                    void refresh();
                    return;
                }
                stopped=true;
                disconnect();
                if (toggle) toggle.hidden=true;
                rejected();
                return;
            }
            if (message?.Stale || change?.event?.Stale) {
                resync?.();
                schedule();
            } else if (change && relevant(change.event,change.subscription_id)) schedule();
        };
    }
    function resume() {
        disconnect();
        resync?.();
        dirty = true;
        if (paused || hidden) state(t('paused','Paused'));
        else if (!navigator.onLine) state(t('offline','Offline'));
        else connect();
    }
    signal?.addEventListener('abort',()=>{
        stopped=true;
        disconnect();
        if (toggle) toggle.hidden=true;
    },{once:true});
    if (toggle) toggle.hidden = false;
    toggle?.addEventListener('click',()=>{
        paused = !paused;
        onToggle?.(!paused);
        toggle.textContent = paused ? t('resume','Resume') : t('pause','Pause');
        resume();
    },{signal});
    document.addEventListener('visibilitychange',()=>{hidden = document.hidden; resume();},{signal});
    window.addEventListener('pagehide',()=>{hidden = true; disconnect();},{signal});
    window.addEventListener('pageshow',e=>{if(e.persisted) {hidden = document.hidden; resume();}},{signal});
    window.addEventListener('online',resume,{signal});
    window.addEventListener('offline',resume,{signal});
    if (active()) connect();
    else resume();
    // An acknowledged local write can race the next socket subscription.
    // Use the same coalescing, visibility and pause rules for its refresh.
    return () => {
        if (stopped) return;
        resync?.();
        schedule();
        return active();
    };
}

export function watchRetainers({one,enhanceCopy,signal:pageSignal}) {
    let report = one('#tc-retainer-report');
    const seller = report?.dataset.seller;
    const viewer = one('.tc-tools').dataset.viewer || (seller ? 'guest' : '');
    if (!viewer || !report) return;
    // Old and current undercut alerts use a fragment, which the server
    // never sees. Only follow a seller in this account's rendered roster.
    function followAlert() {
        const url = new URL(location.href);
        const id = /^#retainer-([1-9]\d{0,9})$/.exec(url.hash)?.[1];
        if (!id || !one(url.hash,report) || url.searchParams.get('retainer')===id) return false;
        url.searchParams.set('retainer',id);
        url.searchParams.delete('page');
        url.hash = '';
        location.replace(url);
        return true;
    }
    if (!seller && /^\/retainers\/undercuts\/?$/.test(location.pathname)) {
        if (followAlert()) return;
        window.addEventListener('hashchange',followAlert,{signal:pageSignal});
    }
    const controls = one('#tc-retainer-controls');
    const status = one('#tc-live-status');
    const endpoint = one('.tc-live').dataset.report + location.search;
    const subscriptions = [];
    let pairs, last;
    function readWatch() {
        const {subscription,sellers,pairs:watch} = report.dataset;
        subscriptions.length = 0;
        // A capture can add the very first item or clear the last one.
        // Keep the owner subscription independent of the public item filter.
        if (viewer !== 'guest') subscriptions.push({
            SubscribeRetainers:{subscription_id:2,expected_user_id:viewer}
        });
        if (subscription) subscriptions.push(JSON.parse(subscription));
        if (sellers) subscriptions.push(JSON.parse(sellers));
        if (controls) controls.hidden = report.dataset.tracked !== 'true';
        // The wire filter combines the set of worlds with the set of items.
        // For multi-world sellers, discard events outside the actual pairs.
        pairs = watch ? new Set(JSON.parse(watch).map(([world,item])=>world+':'+item)) : null;
    }
    function accountChanged() {
        report.replaceChildren();
        report.remove();
        if (controls) {
            // The live status starts hidden on a dashboard with no sellers.
            controls.replaceChildren(status);
            controls.hidden = false;
        }
        one('#tc-add')?.close();
        one('#tc-copy-status')?.replaceChildren();
        status.textContent = 'Account changed. Reload this page.';
        status.classList.remove('tc-online');
    }
    readWatch();
    watchMarkets({subscriptions, status, toggle:one('#tc-live-toggle'),signal:pageSignal,
        initial:viewer !== 'guest',
        // Seller and market filters have independent limits. An empty shop
        // needs only the seller stream, while an oversized market misses rivals.
        needsRescan:()=>report.dataset.tracked==='true' &&
            (!report.dataset.sellers || report.dataset.marketOverflow==='true'),
        // The account relay's scoped error rejects the expected viewer.
        isDenied:(_,id)=>id===2,
        rejected:viewer !== 'guest' ? accountChanged : undefined,
        relevant(event,id) {
            const data = event?.Listings;
            const listing = data?.Added || data?.Removed || data?.Updated;
            // The seller stream is already exact and can add a new pair.
            return !!listing && (id===3 || !pairs || pairs.has(listing.world_id+':'+listing.item_id));
        },
        async update(signal) {
            const {snapshot}=await runtime();
            const result=await snapshot('tc-seller-update',endpoint,viewer,signal);
            if (signal.aborted) return;
            if (!result) {
                accountChanged();
                return 'stop';
            }
            const html=result.innerHTML;
            if (html===last) return;
            const replacement=result.firstElementChild;
            if (replacement?.id !== 'tc-retainer-report' || replacement.dataset.seller !== seller) throw new Error();
            const changed = replacement.dataset.subscription !== report.dataset.subscription ||
                replacement.dataset.sellers !== report.dataset.sellers;
            const scroller = one('.tc-scroll',report);
            const left = scroller?.scrollLeft || 0;
            // The roster and pricing guide open independently. Market
            // updates should preserve both, even while tabbing through shops.
            for (const panel of report.querySelectorAll('details[open]')) {
                const nextPanel = panel.id && replacement.querySelector('#'+CSS.escape(panel.id));
                if (nextPanel) nextPanel.open = true;
            }
            const focus = document.activeElement;
            const row = focus?.closest('#tc-retainer-report tr[data-item]');
            let nextFocus;
            if (row) {
                // A different stack can take this row's place after a sale.
                const nextRow = [...replacement.querySelectorAll('tr[data-offer]')]
                    .find(other=>other.dataset.offer===row.dataset.offer);
                const control = [...row.querySelectorAll('a,button')].indexOf(focus);
                nextFocus = ()=>nextRow?.querySelectorAll('a,button')[control];
            } else if (focus?.matches('summary')) {
                const panel = focus.closest('details');
                if (panel?.id) nextFocus = ()=>one('#'+CSS.escape(panel.id)+' summary',replacement);
            } else if (focus?.matches('a')) {
                nextFocus = ()=>[...replacement.querySelectorAll('a')].find(a=>a.href===focus.href);
            }
            const hadFocus = report.contains(focus);
            report.replaceWith(replacement);
            report = replacement;
            const next = one('.tc-scroll',report);
            if (next) next.scrollLeft = left;
            enhanceCopy(report,pageSignal);
            if (hadFocus) (nextFocus?.() || one('#tc-live-toggle')).focus({preventScroll:true});
            readWatch();
            last = html;
            if (changed) return 'changed';
        }
    });
}

// Follow one item without rerunning the document shell, history queries,
// third-party scripts or toolbar. Live mode is a local preference. A user
// comparing prices can pause and keep their position in a stable book.
export function watchItem({one,all,exploreChart,remember,signal:pageSignal}) {
    const controls = one('#tc-watch');
    const status = one('#tc-live-status');
    const toggle = one('#tc-live-toggle');
    const root = one('#overview');
    const filter = JSON.parse(controls.dataset.filter);
    const subscriptions = ['Listings','Sales'].map((msg_type,index)=>({
        AddSubscribe:{filter,msg_type,subscription_id:index+1}
    }));
    let sales = true, lastBook, lastChart;
    let pressing = false;
    let chartController = null;
    pageSignal?.addEventListener('abort', () => {
        chartController?.abort();
        chartController = null;
    }, {once:true});
    const table = one('#listings');
    const dynamic = node=>!node.matches('#history, .tc-book-heading, .tc-stack-search, .tc-links');
    const rows = node=>[...node.children].filter(dynamic);
    // An in-flight update must not move a retainer link under a pointer
    // or discard a text selection. A focused table catches up after blur.
    table.addEventListener('pointerdown',()=>{pressing = true;},{signal:pageSignal});
    for (const event of ['pointerup','pointercancel','blur']) {
        window.addEventListener(event,()=>{pressing = false;},{signal:pageSignal});
    }
    const inUse = ()=>{
        const selection = window.getSelection();
        const selected = selection && !selection.isCollapsed && table.contains(selection.anchorNode);
        return pressing || selected || rows(table).some(row=>row.contains(document.activeElement)) ||
            !!one('#overview .tc-stats:focus-within') ||
            (CSS.supports('selector(:popover-open)') && !!one('#tc-real-prices:popover-open')) ||
            !!one('#tc-market-series:focus-within');
    };
    toggle.textContent = t('pause','Pause');
    remember(true);
    watchMarkets({subscriptions,status,toggle,signal:pageSignal,initial:true,
        resync(){ sales=true; },
        onToggle:remember,
        relevant(event) {
            if (event?.Sales) sales=true;
            return !!(event?.Listings || event?.Sales);
        },
        async update(signal) {
            if (inUse()) return 'busy';
            const full = sales && controls.dataset.recent==='true';
            sales = false;
            try {
                const address = location.pathname + location.search;
                const {snapshot}=await runtime();
                const fragment=await snapshot('tc-book-update',address,full?'recent':'book',signal);
                if (signal.aborted) return;
                if (!fragment) {
                    status.textContent=loc()==='en'?'Refresh to resume live prices':t('refresh','Refresh');
                    status.classList.remove('tc-online');
                    return 'stop';
                }
                // A tab, price sort or quality change can keep this socket.
                // Discard any response for the previous filter set.
                if (address !== location.pathname + location.search) { sales = true; return 'busy'; }
                const summary = one('#overview',fragment);
                const next = one('#listings',fragment);
                const stats = one('.tc-stats',summary);
                const depth = one('#tc-market-depth',fragment);
                const chart = one('#tc-market-series',fragment);
                const stamp = one('#tc-updated',fragment);
                if (!stats || !next || !depth || !stamp || (full && !chart) ||
                    summary.dataset.item!==root.dataset.item || summary.dataset.scope!==root.dataset.scope) {
                    throw new Error();
                }
                if (inUse()) { sales ||= full; return 'busy'; }
                const nextHtml = next.innerHTML;
                if (lastBook!==nextHtml) {
                    const scroller = one('.tc-scroll',table);
                    const left = scroller?.scrollLeft || 0;
                    // Leave the section disclosure, link labels and keyboard focus
                    // intact. Only the three book counts can change on a tick.
                    for (const count of all('[data-market-count]',next)) {
                        const current = one(`[data-market-count="${count.dataset.marketCount}"]`,table);
                        if (current) current.textContent = count.textContent;
                    }
                    lastBook=nextHtml;
                    rows(table).forEach(node=>node.remove());
                    const end = one('nav.tc-links',table);
                    for (const node of rows(next)) table.insertBefore(node,end);
                    const moved = one('.tc-scroll',table);
                    if (moved) moved.scrollLeft=left;
                }
                const updated = one('#tc-updated');
                updated.replaceChildren(...stamp.childNodes);
                updated.dataset.freshness=stamp.dataset.freshness;
                const currentStats = one('.tc-stats',root);
                if (currentStats.innerHTML!==stats.innerHTML) currentStats.replaceWith(stats);
                // The advice quotes the same prices. Leave it alone while in use.
                const advice = one('#tc-answer',root);
                const nextAdvice = one('#tc-answer',summary);
                if (advice && nextAdvice && advice.innerHTML!==nextAdvice.innerHTML && !advice.contains(document.activeElement)) {
                    const why = one('details',nextAdvice);
                    if (why) why.open = !!one('details[open]',advice);
                    advice.replaceWith(nextAdvice);
                }
                const currentDepth = one('#tc-market-depth');
                if (currentDepth && (currentDepth.innerHTML!==depth.innerHTML || currentDepth.dataset?.market!==depth.dataset?.market)) {
                    currentDepth.replaceWith(depth);
                    // The plot draws the same listings beside the history.
                    if (!chart) document.dispatchEvent?.(new Event('ultros:book'));
                }
                if (chart) {
                    const chartHtml = chart.innerHTML;
                    if (lastChart!==chartHtml) {
                        const previous=one('#tc-market-series');
                        const details=one('details',chart);
                        if (details && previous) details.open = !!one('details[open]',previous);
                        lastChart=chartHtml;
                        if (previous && !pageSignal?.aborted) {
                            chartController?.abort();
                            chartController = new AbortController();
                            previous.replaceWith(chart);
                            exploreChart(one,all,chart,chartController.signal);
                        }
                    }
                }
            } catch(error) {
                sales ||= full;
                throw error;
            }
        }
    });
}

// The Live sales tab subscribes only to sales in its selected market. The
// notification carries no trusted markup. Refresh eight server-rendered rows
// and leave other feeds, controls and ad frames mounted.
export function watchSales({one,signal}) {
    const toggle=one('#tc-live-toggle[data-feed]');
    const status=one('#tc-live-status');
    const {world,feed}=toggle.dataset;
    const filter=JSON.parse(feed);
    let table=one('#tc-ticker');
    const inUse=()=>table.matches(':focus-within, :active') ||
        (getSelection()?.isCollapsed===false && table.contains(getSelection().anchorNode));
    watchMarkets({toggle,status,signal,initial:true,
        subscriptions:[{AddSubscribe:{msg_type:'Sales',subscription_id:1,filter}}],
        relevant:event=>!!event?.Sales,
        async update(signal) {
            if (inUse()) return 'busy';
            const {snapshot}=await runtime();
            const result=await snapshot('tc-sales-update',world,'',signal);
            if(signal.aborted)return;
            const next=result.firstElementChild;
            if (next?.id!=='tc-ticker' || next.dataset.world!==world) throw new Error();
            if (inUse()) return 'busy';
            if (!table.isEqualNode(next)) {
                table.replaceWith(next);
                table=next;
            }
        }
    });
}
