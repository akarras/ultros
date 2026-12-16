// Keep the item heading, add-to-list dialog, stock controls, both ad slots
// and the live connection mounted across changes to this item's market.
export function market({one,all,revision,read,storageSet,tabStrip,enhanceMaps,navigate}) {
    const root = one('#overview');
    const book = one('#listings');
    const charts = one('#tc-page > .tc-deferred');
    const secondary = one('#tc-page > .tc-secondary');
    const key = 'ultros.market.live.v1';
    let subscription, stopChart;
    let strips = [];

    function watch(live) {
        subscription?.abort();
        if (!live || !window.WebSocket) return;
        subscription = new AbortController();
        const {signal} = subscription;
        const button = one('button',live);
        const start = async ()=>{
            button.disabled = true;
            try {
                const [{watchItem},{exploreChart}] = await Promise.all([
                    import('./workspace-live.js'+revision),import('./workspace-chart.js'+revision)
                ]);
                if (signal.aborted) return;
                watchItem({one,all,exploreChart,signal,remember:value=>storageSet(key,value)});
                button.removeEventListener('click',start);
            } catch {
                if (!signal.aborted) one('#tc-live-status',live).textContent = 'Live prices unavailable';
            } finally { button.disabled = false; }
        };
        button.addEventListener('click',start,{signal});
        live.hidden = false;
        if (read(key) === true) start();
    }

    function controls() {
        for (const stop of strips) stop();
        strips = all('#tc-page .tc-tabs').map(tabStrip);
        stopChart?.();
        const chart = one('#tc-chart-fold');
        if (!chart || !one('.tc-plot',chart)) return;
        // A collapsed phone preview is native SVG. Wait until the plot
        // opens or there is enough space for the desktop layout.
        const summary = one('summary',chart);
        const size = window.ResizeObserver && new ResizeObserver(activate);
        const stop = stopChart = ()=>{
            size?.disconnect();
            chart.removeEventListener('toggle',activate);
        };
        function activate() {
            if (!chart.open && summary?.getClientRects().length) return;
            stop();
            import('./workspace-chart.js'+revision)
                .then(({exploreChart})=>{ if (chart.isConnected) exploreChart(one,all,chart); })
                .catch(()=>{ one('#tc-point',chart)?.replaceChildren('Open Chart values for readings'); });
        }
        size?.observe(chart);
        chart.addEventListener('toggle',activate);
        activate();
    }
    watch(one('#tc-watch'));
    controls();
    // The basket and crafting estimates own editable stock and private
    // requests. Keep their original navigation and draft handling.
    if (!book || !secondary || !charts || one('#tc-basket-stock,#item-verdicts')) return;
    function accept(url) {
        const match = /^\/item\/(?:[^/]+\/)?(\d+)\/?$/.exec(url.pathname);
        const view = url.searchParams.get('view') || 'listings';
        return match?.[1] === root.dataset.item &&
            ['listings','sales','depth','worlds','sources'].includes(view);
    }
    const series = () => one('#tc-market-series');
    function headers() {
        const token = series()?.dataset.series;
        return token ? {'X-Ultros-Series':token} : {};
    }
    function apply(fragment,url,control) {
        const next = one('#overview',fragment);
        const rows = one('#listings',fragment);
        const deferred = one('.tc-deferred',fragment);
        const more = one('.tc-secondary',fragment);
        const incoming = one('#tc-market-series',fragment);
        const current = series();
        const reuse = incoming?.dataset.reuse === 'true';
        if (!next || !rows || !more || !deferred || !incoming || !one('#history',rows) ||
            next.dataset.item !== root.dataset.item || !one('.tc-market-bar',next) ||
            !one('.tc-stats',next) || !one('.tc-add-link',next) ||
            (reuse && (!current?.dataset.series || incoming.dataset.series !== current.dataset.series))) return false;

        // The directory is the same for this entire item. A fragment
        // carries only the new selection, and no repeated chart options
        // when the same price history is being reused.
        const priorMarket = one('.tc-market-bar select[name=market]',root);
        const market = one('.tc-market-bar select[name=market]',next);
        const priorPeer = one('#tc-against',charts);
        const peer = one('#tc-against',deferred);
        if (!priorMarket || !market?.value || (reuse && peer && !priorPeer)) return false;
        if (!one('optgroup',market)) market.append(...priorMarket.querySelectorAll('optgroup'));
        if (reuse && peer) peer.replaceWith(priorPeer.closest('.tc-place') || priorPeer);

        const inTabs = control?.closest('#history,.tc-return-market');
        const inHeading = control?.closest('thead');
        const inWindow = control?.closest('#market-history .tc-tabs');
        const inCompare = control?.closest('.tc-compare');
        const inQuality = control?.closest('.tc-quality');
        const inOmit = control?.closest('.tc-omit');
        const inSearch = control?.closest('.tc-stack-search');
        const left = one('.tc-scroll',book)?.scrollLeft || 0;
        const previous = one('#tc-chart-fold',charts);
        const chart = one('#tc-chart-fold',deferred);
        if (chart && previous && url.hash !== '#market-history') chart.open = previous.open;
        const values = one('.tc-chart-table',deferred);
        if (values) values.open = !!one('.tc-chart-table[open]',charts);
        if (reuse) {
            // The server validated the scope, quality and sales sample.
            // Keep the SVG, keyboard cursor and open readings where they are.
            one('.tc-chart-more',current).href = one('.tc-chart-more',incoming).getAttribute('href');
            incoming.replaceWith(current);
        }
        const live = one('#tc-watch',root);
        const changed = one('#tc-watch',next);
        const connected = live && changed && live.dataset.filter === changed.dataset.filter;
        if (connected) {
            live.dataset.recent = changed.dataset.recent;
            changed.replaceWith(live);
        }
        const add = one('.tc-add-link',root);
        const updated = one('.tc-add-link',next);
        add.href = updated.getAttribute('href');
        add.dataset.listQuality = updated.dataset.listQuality;
        one('.tc-actions a[href^="/alerts"]',root).href = one('.tc-actions a[href^="/alerts"]',next).getAttribute('href');
        Object.assign(root.dataset,next.dataset);
        // The title and item details are independent of the market.
        const dynamic = section => Array.from(section.children).filter(node=>
            node !== section.firstElementChild && node.id !== 'tc-item-details');
        for (const node of dynamic(root)) node.remove();
        root.append(...dynamic(next));
        charts.replaceChildren(...deferred.childNodes);
        book.replaceChildren(...rows.childNodes);
        rows.replaceWith(book);
        secondary.replaceChildren(...more.childNodes);

        return ()=>{
            if (!connected) watch(changed);
            controls();
            enhanceMaps(secondary);
            secondary.dispatchEvent(new Event('ultros:offers',{bubbles:true}));
            const scroller = one('.tc-scroll',book);
            if (scroller) scroller.scrollLeft = left;
            if (inHeading) return one('th [aria-current=true]',book);
            if (inQuality) return one('.tc-quality [aria-current=true]',root);
            if (inOmit) return one('.tc-omit summary',root) || one('[name=market]',root);
            if (inWindow) return one('#market-history [aria-current=true]',charts);
            if (inCompare) return one('.tc-compare button',charts);
            if (inSearch && one('.tc-stack-search',book)) return one('.tc-stack-search button',book);
            if (inTabs && url.hash === '#listings') {
                const active = one('#history [aria-current=true]',book);
                return active?.getClientRects().length ? active : active?.closest('details')?.querySelector('summary');
            }
            return (url.hash && document.getElementById(url.hash.slice(1))) || one('select[name=market]',root);
        };
    }
    navigate({key:'item',accept,apply,headers});
}
