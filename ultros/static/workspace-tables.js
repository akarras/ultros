const i18n = () => globalThis.__ultrosI18n;
const loc = () => i18n()?.locale?.() || globalThis.document?.documentElement?.dataset?.locale || globalThis.document?.documentElement?.lang || 'en';
const t = (key, fallback) => i18n()?.t?.(key, undefined, fallback) ?? fallback;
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

export function setupTables({one,all,el,link,revision,read,storageSet,state,dialogControl,signal:pageSignal}, inspect) {
    const panels = new Map();
    pageSignal.addEventListener('abort', () => {
        for (const controller of panels.values()) controller.abort();
        panels.clear();
    }, {once:true});
    /** Whose rows the keyboard moves through. An inspector brings its own. */
    let ready = {lifetime:pageSignal};
    let views;
    function savedViews() {
        const root = one('#tc-analysis, #tc-explorer, #tc-exchange');
        if (!root) return;
        const button = one('.tc-saved-views',root);
        const preferences = () => import('./workspace-view-state.js' + revision);
        const apply = () => Promise.all([preferences(),state()])
            .then(([m,runtime]) => m.track(root,pageSignal,runtime)).catch(()=>{});
        try {
            document.addEventListener('ultros:view',apply,{signal:pageSignal});
            const tool = location.pathname.split('/')[1];
            if (location.search || document.cookie.includes('=local-storage') ||
                localStorage.getItem('ultros.last-view.' + tool) ||
                localStorage.getItem((tool === 'flip-finder' ? 'ultros.flipfinder' : 'ultros.grid.' + tool + '-grid') + '.default_view') !== null) apply();
        } catch { /* Browser storage may be blocked. */ }
        if (!button) return;
        button.hidden = false;
        button.addEventListener('click',async()=>{
            if (button.getAttribute('aria-busy') === 'true') return;
            button.setAttribute('aria-busy','true');
            try {
                views ??= Promise.all([import('./workspace-views.js' + revision), dialogControl('views'), preferences()]);
                const [{openViews,viewContext}, control, prefs] = await views;
                if (pageSignal.aborted || !button.isConnected) return;
                button.textContent = viewsLabel();
                delete button.dataset.failed;
                openViews(viewContext(root), {one,el,...control,pageSignal,prefs});
            } catch {
                views = null;
                button.dataset.failed = '';
                button.textContent = loc() === 'en' ? 'Retry saved views' : t('retry', 'Retry') + ' · ' + viewsLabel();
            } finally { button.removeAttribute('aria-busy'); }
        }, {signal:pageSignal});
    }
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
                if (form.closest('#tc-stock-results')) runtime.mount(form.closest('.tc-column-panel') || form, signal);
                setup(form, {one, all, el, runtime, lifetime:signal});
            })
            .catch(() => controller.abort());
    }
    // Match Explorer's CSS.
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
        const table = one('#tc-trades') || one('#tc-table-page table.tc-compact');
        // Density outlives new prices. It is not tied to filters, URLs or accounts.
        const density=one('#tc-dense');
        if (density && !density.dataset.ready) {
            density.dataset.ready = 'true';
            const key = 'ultros.topcoat.dense.v1';
            if (!density.checked && read(key) === true) density.checked = true;
            density.addEventListener('change', () => storageSet(key,density.checked), {signal:pageSignal});
            if (table) rememberRow(table, pageSignal);
            // The scroller's padding reveals a target behind the pinned column.
            // Never move a link under a pointer press.
            table?.addEventListener('focusin',({target})=>{
                if (density.checked && target.matches(':focus-visible') &&
                    target.closest('td,th')?.cellIndex > 0 && table.offsetWidth > table.parentElement.clientWidth) {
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
        if (!table) return;
        const found = inspect ? inspect({one,all,el,link,attach}) : ready;
        if (!found) return;
        ready = found;
        const first = !inspect && one('tbody th', table);
        if (first) first.tabIndex = 0;
        const {lifetime:signal} = ready, live = one('#tc-live-flips');
        if (live && window.WebSocket && window.IntersectionObserver) {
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
        const results = one('#tc-results');
        if (ready.source && results?.dataset.board) whenIdle(async () => {
            if (signal.aborted) return;
            try {
                const {openBoard} = await import('./workspace-board.js' + revision);
                await openBoard({one,all,el}, ready.source, signal);
            } catch {
                if (!results.dataset.live) delete results.dataset.board;
            }
        });
    }
    // The page listens, so a table drawn again keeps its menu and its keys.
    const loaded = new Map();
    function run(load, event, table, th) {
        if (event.type === 'keydown' || event.type === 'contextmenu') event.preventDefault();
        if (loaded.has(load)) return loaded.get(load)(event, table, ready, th);
        load().then(m => {
            loaded.set(load, m.handle);
            m.handle(event, table, ready, th);
        }).catch(() => {});
    }
    const headings = () => import('./workspace-headings.js' + revision);
    const keyboard = () => import('./workspace-flip-grid.js' + revision);
    const grid = event => {
        const {type,key,target,ctrlKey,shiftKey} = event;
        if (type.startsWith('pointer') && (!event.isPrimary || event.pointerType === 'mouse')) return;
        const table = target.closest?.('#tc-trades,#tc-table-page table.tc-compact');
        if (!table || event.defaultPrevented || target.isContentEditable || target.matches('input,select,textarea,button')) return;
        let th = target.closest('thead th[data-width-key]');
        if (type === 'keydown') {
            const cell = target.matches('tbody th,tbody td');
            if (event.altKey || event.metaKey || !th && !cell && !target.matches('tbody tr')) return;
            if (!shiftKey && (key === 'Home' || key === 'End')) return run(keyboard, event, table);
            if (!shiftKey && !ctrlKey && (['ArrowUp','ArrowDown','ArrowLeft','ArrowRight','PageUp','PageDown','F2'].includes(key) ||
                cell && (key === 'Escape' || key === 'Enter'))) return run(keyboard, event, table);
            if (ctrlKey || key !== 'ContextMenu' && !(key === 'F10' && shiftKey)) return;
            th ??= table.tHead.rows[0].cells[target.cellIndex];
        }
        if (th?.dataset.widthKey && (type === 'dragstart' || one('#tc-column-menu')?.showPopover)) run(headings, event, table, th);
    };
    for (const type of ['contextmenu','dragstart','keydown','pointerdown','pointermove','pointerup','pointercancel']) {
        document.addEventListener(type, grid, {signal:pageSignal});
    }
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
    one('#tc-stock-results')?.addEventListener('ultros:offers', enhanceRanking, {signal:pageSignal});
}
