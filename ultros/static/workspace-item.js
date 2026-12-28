// Live prices and chart inspection are scoped to Topcoat's current page.
const i18n = () => globalThis.__ultrosI18n;
const t = (key, fallback, vars) => (i18n()?.t && i18n().locale?.() !== 'en') ? i18n().t(key, vars, fallback) : fallback;

export function market({one,all,revision,read,storageSet,signal}) {
    const key = 'ultros.market.live.v1';

    function watch(live) {
        if (!live || !window.WebSocket) return;
        const button = one('button',live);
        const start = async ()=>{
            button.disabled = true;
            try {
                const [{watchItem},{exploreChart}] = await Promise.all([
                    import('./workspace-live.js'+revision),import('./workspace-plot.js'+revision)
                ]);
                if (signal.aborted) return;
                watchItem({one,all,exploreChart,signal,remember:value=>storageSet(key,value)});
                button.removeEventListener('click',start);
            } catch {
                if (!signal.aborted) one('#tc-live-status',live).textContent = t('offline', 'Live prices unavailable');
            } finally { button.disabled = false; }
        };
        button.addEventListener('click',start,{signal});
        live.hidden = false;
        if (read(key) === true) start();
    }

    function controls() {
        const chart = one('#tc-chart-fold');
        if (!chart || !one('.tc-plot',chart)) return;
        // A collapsed phone preview is native SVG. Wait until the plot
        // opens or there is enough space for the desktop layout.
        const summary = one('summary',chart);
        const size = window.ResizeObserver && new ResizeObserver(activate);
        const stop = ()=>{
            size?.disconnect();
            chart.removeEventListener('toggle',activate);
        };
        function activate() {
            if (!chart.open && summary?.getClientRects().length) return;
            stop();
            // The plot needs the analysis at once. Fetch both together.
            import('./workspace-market.js'+revision).catch(()=>{});
            import('./workspace-plot.js'+revision)
                .then(({exploreChart})=>{ if (!signal.aborted && chart.isConnected) exploreChart(one,all,chart,signal); })
                .catch(()=>{ one('#tc-point',chart)?.replaceChildren(t('history_unavailable', 'Open Chart values for readings')); });
        }
        signal.addEventListener('abort',stop,{once:true});
        size?.observe(chart);
        chart.addEventListener('toggle',activate);
        // A closed chart depends on its container width. The first resize
        // notification can check it after layout, without forcing a layout
        // while the price controls and market picker are being inserted.
        if (chart.open || !size) activate();
    }
    // "3 minutes ago" is only true for a minute. Keep it honest in a tab that
    // stays open beside the game.
    function age() {
        const time = one('#tc-updated time');
        const seconds = time ? (Date.now() - Date.parse(time.dateTime)) / 1000 : NaN;
        if (!(seconds >= 60 && seconds < 60 * 86_400)) return;
        const [size, unit] = seconds < 3600 ? [60, 'minute'] : seconds < 86_400 ? [3600, 'hour'] : [86_400, 'day'];
        const text = new Intl.RelativeTimeFormat(i18n()?.bcp47?.() || document.documentElement.lang || 'en', {style:'short'})
            .format(-Math.floor(seconds / size), unit);
        if (time.textContent !== text) time.textContent = text;
    }
    const clock = setInterval(age, 30_000);
    signal.addEventListener('abort', () => clearInterval(clock), {once:true});
    document.addEventListener('visibilitychange', age, {signal});
    watch(one('#tc-watch'));
    controls();
}
