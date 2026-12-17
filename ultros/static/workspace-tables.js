// Shared by Analyzer, Explorer and Exchange. A replacement may keep the
// filters and swap just the prices, so each panel owns its own lifetime.
export function setupTables({one,all,el,link,revision,read,storageSet,signals,dialogControl}, inspect) {
    const panels = new Map();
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
        const button = el('button','Saved views','tc-view-button');
        button.type = 'button';
        button.setAttribute('aria-haspopup','dialog');
        button.addEventListener('click',async()=>{
            if (button.getAttribute('aria-busy') === 'true') return;
            button.setAttribute('aria-busy','true');
            try {
                views ??= Promise.all([import('./workspace-views.js' + revision), dialogControl('views')]);
                const [{openViews}, control] = await views;
                if (!button.isConnected) return;
                button.textContent = 'Saved views';
                openViews(context, {one,el,...control});
            } catch {
                views = null;
                button.textContent = 'Retry saved views';
            } finally { button.removeAttribute('aria-busy'); }
        });
        target.append(button);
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
        Promise.all([signals(), adapter()])
            .then(([runtime, setup]) => {
                if (signal.aborted || !form.isConnected) return;
                runtime.mount(form.closest('.tc-column-panel') || form, signal);
                setup(form, {one, all, el, runtime, lifetime:signal});
            })
            .catch(() => {
                controller.abort();
                // Blocked scripts and native GET forms share the same server markup.
            });
    }
    function enhanceRanking(){
        for (const [form, controller] of panels) {
            if (!form.isConnected) {
                controller.abort();
                panels.delete(form);
            }
        }
        // Keep the same layout when pricing replaces the table, without tying
        // density to filters, shared URLs or the current account.
        const density=one('#tc-dense');
        if (density && !density.dataset.ready) {
            density.dataset.ready = 'true';
            const key = 'ultros.topcoat.dense.v1';
            if (!density.checked && read(key) === true) density.checked = true;
            density.addEventListener('change', () => storageSet(key,density.checked));
            const grid = one('#tc-trades, #tc-explorer table.tc-compact, #tc-exchange table.tc-compact');
            // Native focus scrolling accepts a sliver at the right edge and
            // cannot see the pinned left column. Use the scroller's padding to
            // reveal the whole target. Never move a link under a pointer press.
            grid?.addEventListener('focusin',({target})=>{
                if (density.checked && target.matches(':focus-visible') &&
                    target.closest('td,th')?.cellIndex > 0 && grid.offsetWidth > grid.parentElement.clientWidth) {
                    target.scrollIntoView({block:'nearest',inline:'nearest',behavior:'instant'});
                }
            });
        }
        const rule=one('#tc-add-rule');
        if (rule && !rule.dataset.ready) {
            rule.dataset.ready = 'true';
            const enhance = () => mountPanel(rule, async () =>
                (await import('./workspace-filters.js' + revision)).setupRule);
            const drawer = rule.closest('details');
            // Closed details can still report layout rectangles. Only Explorer
            // exposes a closed form via CSS, including after rotating a phone.
            if (drawer && !drawer.open && !rule.checkVisibility?.()) {
                const show=()=>{
                    drawer.removeEventListener('toggle',show);
                    rule.removeEventListener('focusin',show);
                    enhance();
                };
                drawer.addEventListener('toggle',show);
                rule.addEventListener('focusin',show);
            } else enhance();
        }
        const columns = one('#tc-columns');
        if (columns?.showPopover) {
            const show = () => mountPanel(columns, async () =>
                (await import('./workspace-columns.js' + revision)).setupColumns);
            if (columns.matches(':popover-open')) show();
            else columns.addEventListener('beforetoggle', show, {once:true});
        }
        if (inspect && one('#tc-results')) {
            inspect({one,all,el,link,enhanceRanking,revision,savedViews,attach});
        }
    }
    savedViews();
    enhanceRanking();
    // A private stock quote can arrive before or after the table adapter.
    one('#tc-stock-results')?.addEventListener('ultros:offers', enhanceRanking);
    return {one, enhanceRanking, savedViews};
}
