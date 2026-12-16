// Explorer and Exchange stream the form before the prices. Update both
// together, leaving the containing section and any inline ad mounted.
export function browse({one, enhanceRanking, savedViews, navigate}) {
    const root = one('#tc-explorer, #tc-exchange');
    if (!root) return;
    const explorer = root.id === 'tc-explorer';
    const form = explorer ? '#tc-filter-fold .tc-filters' : '#tc-exchange-calculate';
    const tools = '#tc-explorer .tc-title a.tc-view-button';
    const controls = [
        form, '#tc-add-rule', '.tc-rule-chips a', '.tc-note a',
        '#tc-columns', '#tc-columns a', '#tc-table-page thead a', '.tc-grid-pager :is(a, form)',
        '#tc-category-form', '.tc-filters a', '#tc-research .tc-links a',
        '#tc-explorer .tc-title small a', tools,
    ].join(',');
    const title = ':scope > .tc-title .tc-links';
    const world = section => one(form + ' select[name=world]', section)?.value;
    const scope = (url, market) => JSON.stringify([url.pathname, url.searchParams.get('lang'), market]);
    const initial = new URL(location.href);
    // Saved views pin the applied market. A change in the form alone is
    // not an applied market, and popstate changes location before render.
    let applied = scope(initial, world(root));

    function accept(url, control) {
        if (explorer) {
            if (!/^\/items(?:\/category\/[^/]+)?\/?$/.test(url.pathname) || url.searchParams.get('search')) return false;
        } else if (url.pathname !== initial.pathname) return false;
        return !url.searchParams.has('full') && (!control || root.contains(control) && control.matches(controls));
    }

    function apply(fragment, url, control) {
        const previous = one(':scope > .tc-primary', root);
        const current = one(':scope > .tc-deferred', root);
        const next = one('.tc-primary', fragment);
        const results = one('.tc-deferred', fragment);
        const market = next && world(next);
        if (!previous || !next || market == null || !one(title, next) || !one('#tc-columns', next) ||
            !one('#tc-dense', next) || ((explorer || market) && !results)) return false;

        const sort = control?.closest('#tc-table-page thead');
        const columns = control?.closest('#tc-columns');
        const filters = control?.matches(form + ', .tc-filters a');
        const research = control?.matches(tools);
        const rule = control?.matches('#tc-add-rule');
        const chips = control?.closest('.tc-rule-chips');
        const reveal = control?.closest('.tc-grid-pager, #tc-research .tc-links, .tc-deferred .tc-note');
        const left = one('#tc-table-page', root)?.scrollLeft || 0;
        const context = scope(url, market);
        const views = context === applied && one(title + ' button[aria-haspopup=dialog]', previous);
        one('#tc-views[open]', root)?.close();
        if (views) one(title, next).append(views);
        one('#tc-dense', next).checked = one('#tc-dense', previous).checked;
        // The shell owns a mobile disclosure listener. Reuse its element
        // while replacing the inputs with the server's canonical state.
        const fold = one('#tc-filter-fold', previous);
        if (fold) {
            const fresh = one('#tc-filter-fold', next);
            fold.replaceChildren(...fresh.childNodes);
            if (filters) fold.open = false;
            fresh.replaceWith(fold);
        }
        for (const disclosure of ['#tc-research', '#tc-column-filters', '.tc-exchange-notes']) {
            const fresh = one(disclosure, next);
            const prior = one(disclosure, previous);
            // Explicitly opening market tools should reveal the controls
            // on mobile even when the table has custom metrics.
            if (fresh && !one('[role=alert]', fresh)) fresh.open = research || (prior?.open ?? fresh.open);
        }
        previous.replaceWith(next);
        // Exchange has no price block until a world has been chosen.
        if (!results) current?.remove();
        else if (current) current.replaceWith(results);
        else root.append(results);
        applied = context;

        return () => {
            if (!views) savedViews();
            enhanceRanking();
            results?.dispatchEvent(new CustomEvent('ultros:offers', {bubbles:true}));
            const table = one('#tc-table-page', root);
            if (table) table.scrollLeft = left;
            const error = one('[role=alert]', next);
            if (error) return error;
            // A new filter can remove the whole table. Announce the
            // explanation and leave its recovery link next in tab order.
            const empty = !table && results && one('.tc-note:last-child', results);
            if (empty && (filters || rule || reveal)) return empty;
            if (sort && table) return one('th:is([aria-sort=ascending],[aria-sort=descending]) a', table) || table;
            if (reveal && table) return table;
            if (columns) return one('.tc-pick', next);
            const remaining = chips && one('.tc-rule-chips a', next);
            if (remaining) return remaining;
            if (filters || chips) {
                const toggle = fold && one('summary', fold);
                return toggle?.getClientRects().length ? toggle : one(form + ' button[type=submit]', next);
            }
            if (rule) return one('#tc-add-rule button', next);
            if (research) {
                const summary = one('#tc-research summary', next);
                return summary?.getClientRects().length ? summary : one(tools, next);
            }
            return one('h1', next);
        };
    }
    navigate({key:explorer ? 'explorer' : 'exchange', accept, apply});
}
