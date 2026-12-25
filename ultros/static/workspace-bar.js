// One row of choices above a table. A choice in the row applies at once, and
// a panel applies when it closes. The same form submits without this file.
const SKIP = ['submit','button','reset','image','file'];

/** What the form would send now. */
export const current = form => new URLSearchParams(new FormData(form)).toString();

/** What the server rendered. Reads default* properties instead of resetting a
 *  copy, because the world lists hold well over a hundred options. */
export function rendered(form) {
    const params = new URLSearchParams();
    for (const field of form.elements) {
        if (field.disabled || !field.name) continue;
        if (field.tagName === 'SELECT') {
            const options = [...field.options];
            const chosen = options.findLast(o => o.defaultSelected) || options.find(o => !o.disabled);
            if (chosen) params.append(field.name, chosen.value);
        } else if (field.tagName === 'INPUT') {
            if (['checkbox','radio'].includes(field.type)) {
                if (field.defaultChecked) params.append(field.name, field.value || 'on');
            } else if (!SKIP.includes(field.type)) params.append(field.name, field.defaultValue);
        }
    }
    return params.toString();
}

// The document is replaced after each change. Come back to the same control.
let resume;

export function enableBar({one, all, signal}) {
    const form = one('form.tc-bar');
    if (!form) return;
    const options = {signal};
    const panels = all('details.tc-panel', form);
    const panelOf = node => node?.closest?.('details.tc-panel');
    const visible = field => field.closest('.tc-place') || field;
    let sent, quiet = false;

    // A live table applies its own changes and moves these defaults along.
    const pending = () => {
        const next = current(form);
        return next !== sent && next !== rendered(form);
    };
    const refresh = () => form.toggleAttribute('data-dirty', pending());
    function submit(from) {
        if (!pending()) return;
        resume = {form:form.id, ...from};
        form.requestSubmit();
    }
    function commit(panel) {
        if (!pending()) return;
        const wrong = [...form.elements].find(field => field.willValidate && !field.validity.valid);
        if (!wrong) { submit({panel:panel.id}); return; }
        // Put a value that cannot be sent back in front of the reader.
        const home = panelOf(wrong);
        if (home) home.open = true;
        wrong.reportValidity();
    }
    function shut(panel, undo) {
        if (undo) {
            const search = form.elements.namedItem('q'), typed = search?.value;
            form.reset();
            if (search) search.value = typed;
            refresh();
            quiet = true;
        }
        panel.open = false;
        one('summary', panel).focus({preventScroll:true});
    }

    form.addEventListener('submit', () => {
        const open = panels.find(p => p.open);
        if (open) resume ??= {form:form.id, panel:open.id};
        sent = current(form);
        refresh();
        for (const panel of panels) panel.open = false;
    }, options);
    form.addEventListener('input', refresh, options);
    form.addEventListener('change', event => {
        const field = event.target;
        // A new sort starts in its own usual order.
        const order = ['sort','rank'].includes(field.name) && form.elements.namedItem('dir');
        if (order) order.value = '';
        refresh();
        if (field.tagName !== 'SELECT' || panelOf(field)) return;
        if (form.reportValidity()) submit({field:field.name});
    }, options);
    // The clear button inside a search box. Enter submits by itself.
    form.addEventListener('search', event => {
        if (!event.target.value) submit({field:event.target.name});
    }, options);
    for (const panel of panels) {
        panel.addEventListener('toggle', () => {
            const skip = quiet;
            quiet = false;
            // Moving to the other panel keeps the changes for when that closes.
            if (!panel.open && !skip && !panels.some(p => p.open)) commit(panel);
        }, options);
        // Only the backdrop, a pseudo-element, has the panel itself as target.
        panel.addEventListener('click', event => { if (event.target === panel) shut(panel); }, options);
    }
    form.addEventListener('keydown', event => {
        const panel = event.key === 'Escape' && !event.defaultPrevented && panels.find(p => p.open);
        if (!panel) return;
        event.preventDefault();
        shut(panel, true);
    }, options);

    // Limits on a column of the reader's choice have their own editor.
    const drawer = one('#tc-column-filters');
    function openDrawer() {
        if (!drawer) return;
        drawer.open = true;
        drawer.scrollIntoView({block:'nearest'});
        one('select,input:not([type=hidden])', drawer)?.focus({preventScroll:true});
    }
    form.addEventListener('click', event => {
        const link = event.target.closest('a.tc-other-column');
        if (!link || !drawer || event.ctrlKey || event.metaKey || event.shiftKey) return;
        event.preventDefault();
        if (pending()) {
            if (form.reportValidity()) submit({drawer:true});
            return;
        }
        quiet = true;
        panelOf(link).open = false;
        openDrawer();
    }, options);

    // Sorting or narrowing the table moves the applied view, not a draft.
    document.addEventListener('ultros:view', refresh, options);
    addEventListener('pageshow', event => {
        if (event.persisted) { sent = undefined; refresh(); }
    }, options);

    form.dataset.live = '';
    signal.addEventListener('abort', () => { delete form.dataset.live; delete form.dataset.dirty; }, {once:true});
    refresh();
    const back = resume?.form === form.id && resume;
    resume = undefined;
    if (back?.drawer || location.hash === '#tc-column-filters') openDrawer();
    else if (back && document.activeElement === document.body) {
        const field = back.field && form.elements.namedItem(back.field);
        const target = field ? visible(field) : back.panel && one('#' + back.panel + ' > summary', form);
        target?.focus?.({preventScroll:true});
        if (field?.type === 'search') field.setSelectionRange(field.value.length, field.value.length);
    }
}
