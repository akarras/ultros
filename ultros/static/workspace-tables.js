// Topcoat restores the window. A dense table has its own scrollport, so
// remember the last row opened from it for that browser history entry.
const i18n = () => globalThis.__ultrosI18n;
const loc = () => i18n()?.locale?.() || (typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en';
const t = (key, fallback, vars) => i18n()?.t ? i18n().t(key, vars, fallback) : fallback;
const viewsLabel = () => loc() === 'en' ? 'Saved views' : t('saved_views', 'Saved views');
let lastRow;
function rememberRow(grid, signal) {
    const key = window.navigation?.currentEntry?.key;
    const scroller = grid.closest('.tc-scroll');
    if (!key || !scroller) return;
    if (lastRow?.key === key) {
        const link = Array.from(grid.querySelectorAll('a')).find(a => a.href === lastRow.href);
        if (link) {
            scroller.scrollTo(lastRow.x, lastRow.y);
            // Swapping cards for the dense table can move the window as well.
            window.scrollTo({top:lastRow.top, behavior:'instant'});
            link.focus({preventScroll:true});
        }
        lastRow = undefined;
    }
    grid.addEventListener('click',event=>{
        const link = event.target.closest('a[data-topcoat-link]');
        if (link && !event.ctrlKey && !event.metaKey && !event.shiftKey && !event.altKey) {
            lastRow = {key, href:link.href, x:scroller.scrollLeft, y:scroller.scrollTop, top:window.scrollY};
        }
    }, {signal});
}

const whenIdle = work => globalThis.requestIdleCallback ? requestIdleCallback(work, {timeout:800}) : setTimeout(work, 60);

// Shared by Analyzer, Explorer and Exchange. A replacement may keep the
// filters and swap just the prices, so each panel owns its own lifetime.
export function setupTables({one,all,el,link,revision,read,storageSet,state,dialogControl,signal:pageSignal}, inspect) {
    const panels = new Map();
    pageSignal.addEventListener('abort', () => {
        for (const controller of panels.values()) controller.abort();
        panels.clear();
    }, {once:true});
    let views;
    function savedViews() {
        const tool = location.pathname.split('/')[1];
        const root = one('#tc-analysis, #tc-explorer, #tc-exchange');
        if (!root) return;
        const title = one('.tc-title',root);
        const target = one('.tc-links',title) || title;
        const select = one('select[name=world]',root);
        // Capture the applied market, even if a player changes the form later.
        const context = {
            parent:root, tool, path:location.pathname, world:select?.querySelector('option[selected]')?.value ?? select?.value ?? '',
            worlds:select ? Array.from(select.options,option=>option.value) : [],
            lang:new URLSearchParams(location.search).get('lang')
        };
        const existing = one('.tc-saved-views', title);
        const button = existing || el('button',viewsLabel(),'tc-view-button tc-saved-views');
        button.type = 'button';
        button.setAttribute('aria-haspopup','dialog');
        button.hidden = false;
        button.addEventListener('click',async()=>{
            if (button.getAttribute('aria-busy') === 'true') return;
            button.setAttribute('aria-busy','true');
            try {
                views ??= Promise.all([import('./workspace-views.js' + revision), dialogControl('views')]);
                const [{openViews}, control] = await views;
                if (pageSignal.aborted || !button.isConnected) return;
                button.textContent = viewsLabel();
                delete button.dataset.failed;
                openViews(context, {one,el,...control,pageSignal});
            } catch {
                views = null;
                button.dataset.failed = '';
                button.textContent = loc() === 'en' ? 'Retry saved views' : t('retry', 'Retry') + ' · ' + viewsLabel();
            } finally { button.removeAttribute('aria-busy'); }
        }, {signal:pageSignal});
        if (!existing) target.append(button);
    }
    // Keep effects and in-flight imports tied to the current snapshot, including
    // when Back brings back a form with the same ID and signal declarations.
    function attach(root) {
        if (!root?.isConnected || panels.has(root)) return;
        const controller = new AbortController();
        panels.set(root, controller);
        return controller;
    }
    function mountPanel(form, adapter) {
        const controller = attach(form);
        if (!controller) return;
        const {signal} = controller;
        Promise.all([state(), adapter()])
            .then(([runtime, setup]) => {
                if (signal.aborted || !form.isConnected) return;
                // Topcoat already hydrated the document. Only private quotes
                // inserted later need a local scope for their new controls.
                if (form.closest('#tc-stock-results')) runtime.mount(form.closest('.tc-column-panel') || form, signal);
                setup(form, {one, all, el, runtime, lifetime:signal});
            })
            .catch(() => {
                controller.abort();
                // Blocked scripts and native GET forms share the same server markup.
            });
    }
    // Closed details can still report layout rectangles. Only Explorer exposes
    // a closed #tc-research form via CSS (::details-content at >= 881px).
    // Inferring that from media/feature queries avoids forcing a synchronous layout.
    const exposedClosed = drawer => drawer.id === 'tc-research' &&
        globalThis.CSS?.supports?.('selector(details::details-content)') &&
        globalThis.matchMedia?.('(min-width: 881px)').matches;
    function enhanceRanking(){
        for (const [form, controller] of panels) {
            if (!form.isConnected) {
                controller.abort();
                panels.delete(form);
            }
        }
        const rule=one('#tc-add-rule');
        if (rule && !rule.dataset.ready) {
            rule.dataset.ready = 'true';
            const enhance = () => mountPanel(rule, async () =>
                (await import('./workspace-filters.js' + revision)).setupRule);
            const drawer = rule.closest('details');
            if (drawer && !drawer.open && !exposedClosed(drawer)) {
                const show=()=>{
                    drawer.removeEventListener('toggle',show);
                    rule.removeEventListener('focusin',show);
                    enhance();
                };
                drawer.addEventListener('toggle',show, {signal:pageSignal});
                rule.addEventListener('focusin',show, {signal:pageSignal});
            } else enhance();
        }
        // Density outlives new prices. It is not tied to filters, URLs or accounts.
        const density=one('#tc-dense');
        if (density && !density.dataset.ready) {
            density.dataset.ready = 'true';
            const key = 'ultros.topcoat.dense.v1';
            if (!density.checked && read(key) === true) density.checked = true;
            density.addEventListener('change', () => storageSet(key,density.checked), {signal:pageSignal});
            const grid = one('#tc-trades, #tc-explorer table.tc-compact, #tc-exchange table.tc-compact');
            if (grid) rememberRow(grid, pageSignal);
            // Native focus scrolling accepts a sliver and ignores the pinned
            // column. The scroller's padding reveals the whole target. Never
            // move a link under a pointer press.
            grid?.addEventListener('focusin',({target})=>{
                if (density.checked && target.matches(':focus-visible') &&
                    target.closest('td,th')?.cellIndex > 0 && grid.offsetWidth > grid.parentElement.clientWidth) {
                    target.scrollIntoView({block:'nearest',inline:'nearest',behavior:'instant'});
                }
            }, {signal:pageSignal});
        }
        const columns = one('#tc-columns');
        if (columns?.showPopover) {
            const show = () => mountPanel(columns, async () =>
                (await import('./workspace-columns.js' + revision)).setupColumns);
            if (columns.matches(':popover-open')) show();
            else columns.addEventListener('beforetoggle', show, {once:true,signal:pageSignal});
        }
        if (inspect && one('#tc-results')) {
            const ready = inspect({one,all,el,link,attach});
            const live = one('#tc-live-flips');
            if (ready && live) {
                const {lifetime:signal} = ready, table = one('#tc-trades');
                if (window.WebSocket && window.IntersectionObserver) {
                    live.hidden = false;
                    live.addEventListener('click', async () => {
                        live.disabled = true;
                        try {
                            const rows = await import('./workspace-flip-rows.js' + revision);
                            await rows.live(live, table, signal);
                        } catch { live.textContent = t('retry','Retry') + ' · ' + live.textContent; }
                        finally { live.disabled = false; }
                    }, {signal});
                }
                table.addEventListener('keydown', event => {
                    if (!/^Arrow(Left|Right)$/.test(event.key) || event.target.matches('input') || event.altKey || event.metaKey || event.ctrlKey) return;
                    event.preventDefault();
                    import('./workspace-flip-grid.js' + revision).then(m => m.handle(event, table, ready)).catch(() => {});
                }, {signal});
            }
            // Let the first page paint and settle before fetching the rest.
            if (ready && one('#tc-results').dataset.board) whenIdle(async () => {
                if (ready.lifetime.aborted) return;
                try {
                    const {openBoard} = await import('./workspace-board.js' + revision);
                    await openBoard({one,all,el}, ready.source, ready.lifetime);
                } catch {
                    // The page of rows, its links and its pager still work.
                    const results = one('#tc-results');
                    if (results && !results.dataset.live) delete results.dataset.board;
                }
            });
        }
    }
    // Headings open a menu and can be dragged in every table.
    const gesture = event => {
        const {type, key} = event, table = event.target.closest?.('thead th[data-width-key]')?.closest('table');
        if (!table || type === 'keydown' && key !== 'ContextMenu' && !(key === 'F10' && event.shiftKey)) return;
        if (type !== 'dragstart') event.preventDefault();
        import('./workspace-headings.js' + revision).then(m => m.gesture(event, table, pageSignal)).catch(() => {});
    };
    for (const type of ['contextmenu','dragstart','keydown']) document.addEventListener(type, gesture, {signal:pageSignal});
    // A board changes its own layout. The server draws the rest.
    document.addEventListener('ultros:layout', event => {
        const grid = one('#tc-grid'), {detail} = event;
        if (!grid) return;
        event.preventDefault();
        Promise.all([state(), import('./workspace-live-table.js' + revision)])
            .then(([runtime, m]) => pageSignal.aborted || m.redraw(grid, detail, {one, all, el, runtime, lifetime:pageSignal}))
            .catch(() => location.assign(detail.href));
    }, {signal:pageSignal});
    enhanceRanking();
    savedViews();
    // A private stock quote can arrive before or after the table adapter.
    one('#tc-stock-results')?.addEventListener('ultros:offers', enhanceRanking, {signal:pageSignal});
}
