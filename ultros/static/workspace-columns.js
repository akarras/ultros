// The form's checked DOM order is also its native GET order. Let Topcoat
// update the search results and width mode, and keep focus on moved rows.
// A live table takes each change at once. Without one the form is submitted.
const i18n = () => globalThis.__ultrosI18n;
const loc = () => i18n()?.locale?.() || (typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en';
const bcp = () => i18n()?.bcp47?.() || (loc() === 'cn' ? 'zh-Hans' : loc() === 'tc' ? 'zh-Hant' : loc());
const fmtNum = (n, opts) => i18n()?.fmtNum ? i18n().fmtNum(n, opts) : new Intl.NumberFormat(bcp(), opts).format(n);
const t = (key, fallback, vars) => i18n()?.t ? i18n().t(key, vars, fallback) : fallback;
export function setupColumns(form, {one, all, el, runtime, lifetime}) {
    const list = one('.tc-col-choices', form);
    const status = one('#tc-col-status', form);
    const find = one('#tc-col-find', form);
    const actions = one('#tc-col-move', form).content;
    const rows = all('.tc-col', list).map(row => {
        const label = one('label', row).textContent;
        const buttons = document.importNode(actions, true);
        for (const button of buttons.children) {
            button.setAttribute('aria-label', 'Move ' + label + ' ' + button.dataset.move);
        }
        row.append(buttons);
        return {row, name:label.toLowerCase()};
    });
    const selection = () => all('input:checked', list).map(box => box.closest('.tc-col'));
    const announce = message => runtime.send(status, 'announce', message);
    function update(message = '') {
        const active = selection();
        runtime.send(status, 'selection', active.length);
        announce(message);
        for (const row of list.children) {
            one('[data-move=up]', row).setAttribute('aria-disabled', String(row === active[0]));
            one('[data-move=down]', row).setAttribute('aria-disabled', String(row === active.at(-1)));
        }
    }
    update();
    if (find) {
        // One Topcoat effect handles the entire column set. Keep the submitted
        // checkboxes intact while filtering and reordering visible rows.
        const query = () => find.value.trim().toLowerCase();
        const search = runtime.signal(query());
        find.addEventListener('input', () => search.set(query()), {signal:lifetime});
        runtime.effect(() => {
            const term = search();
            let count = 0;
            for (const {row,name} of rows) {
                const matches = name.includes(term);
                row.toggleAttribute('hidden', !matches);
                if (matches) count++;
            }
            announce(term ? (loc() === 'en' ? fmtNum(count) + ' matching' : count ? fmtNum(count) : t('columns_empty', 'No columns match your search.')) : '');
        }, lifetime);
    }
    list.addEventListener('click', event => {
        const button = event.target.closest('[data-move]');
        if (!button) return;
        const row = button.closest('.tc-col');
        const up = button.dataset.move === 'up';
        const active = selection();
        const next = active.indexOf(row) + (up ? -1 : 1);
        const sibling = active[next];
        if (!sibling) return;
        if (up) row.after(sibling);
        else row.before(sibling);
        update(one('label', row).textContent + ' · ' + (loc() === 'en'
            ? fmtNum(next+1) + ' of ' + fmtNum(active.length)
            : fmtNum(next+1) + ' / ' + fmtNum(active.length) + ' · ' + t('order_updated', 'Order updated')));
        row.scrollIntoView({block:'nearest'});
    }, {signal:lifetime});
    list.addEventListener('change', event => {
        if (event.target.name === 'metrics') update();
    }, {signal:lifetime});
    const results = form.closest('#tc-results'), drawn = !results && one('#tc-grid');
    const packed = form.elements.namedItem('col-widths');
    const live = () => Boolean(drawn || results?.dataset.live);
    if (drawn) form.dataset.live = 'true';
    // What the table shows now, so that opening the picker changes nothing. A
    // job set also keeps choices that have no heading in the current market.
    const kept = drawn ? all('input[type=checkbox]', list).filter(box => box.defaultChecked).map(box => box.value)
        : all('th[data-width-key]', results || form).slice(1).map(th => th.dataset.widthKey);
    let shown = kept + '|' + packed.value;
    let queued = false;
    function offer() {
        if (queued || !live()) return;
        queued = true;
        // Resizing on the table writes several widths together.
        queueMicrotask(() => {
            queued = false;
            const metrics = selection().map(row => one('input', row).value), widths = packed.disabled ? '' : packed.value;
            // One column always stays. The status asks for another.
            if (lifetime.aborted || !live() || !metrics.length || metrics + '|' + widths === shown) return;
            shown = metrics + '|' + widths;
            const href = '?' + new URLSearchParams(new FormData(form)) + (drawn ? form.getAttribute('action') || '#tc-table-page' : '#tc-results');
            form.dispatchEvent(new CustomEvent('ultros:layout', {bubbles:true, cancelable:true, detail:{metrics, widths, href}}));
        });
    }
    for (const type of ['change','input','click','ultros:live']) form.addEventListener(type, offer, {signal:lifetime});
    form.addEventListener('submit', event => {
        if (!live()) return;
        event.preventDefault();
        form.hidePopover();
    }, {signal:lifetime});
    // The table's own menu and dragging change the same layout.
    form.addEventListener('ultros:columns', () => {
        shown = selection().map(row => one('input', row).value) + '|' + packed.value;
        update();
    }, {signal:lifetime});
    if (results?.dataset.board) import('./workspace-board-columns.js' + new URL(import.meta.url).search).catch(() => {});
    offer();
    one('#tc-size-toggle', form).addEventListener('click', () => {
        widthEditor(form, list, {one, all, el, runtime, lifetime});
    }, {once:true,signal:lifetime});
    form.dataset.enhanced = 'true';
}

// Widths are sparse in the URL. Allocate inputs for selected columns only.
function widthEditor(form, list, {one, all, el, runtime, lifetime}) {
    const packed = form.elements.namedItem('col-widths');
    const widths = new Map();
    function read() {
        const values = packed.value.split('.');
        widths.clear();
        for (let i=0; i+1<values.length; i+=2) widths.set(values[i],values[i+1]);
        for (const field of all('.tc-size-field', form)) {
            const value = widths.get(field.id.slice('tc-size-'.length)) || '';
            if (field.value !== value) field.value = value;
        }
    }
    read();
    const wrap = one('#tc-table-page');
    const adjust = one('#tc-adjust-widths', form);
    if (wrap && one('th[data-width-key]', wrap)) {
        adjust.hidden = false;
        adjust.addEventListener('click',async()=>{
            if(!form.reportValidity())return;
            adjust.disabled=true;
            try {
                const {resize}=await import('./workspace-resize.js'+new URL(import.meta.url).search);
                if(form.matches(':popover-open') && wrap.isConnected)resize(form,wrap,{one,all,el});
            } catch {
                one('#tc-size-hint',form).textContent='Table controls unavailable. Enter minimum widths below.';
            } finally { adjust.disabled=false; }
        }, {signal:lifetime});
    }
    function write() {
        packed.value = [...widths].flat().join('.');
        packed.disabled = !widths.size;
    }
    const template = one('#tc-width-input',form).content.firstElementChild;
    function add(row, key) {
        const field = template.cloneNode(true);
        field.id = 'tc-size-' + key;
        field.value = widths.get(key) || '';
        field.setAttribute('aria-label', 'Minimum width in pixels for '+one('label',row).textContent);
        field.addEventListener('input', () => {
            if (field.value && field.validity.valid) widths.set(key, String(field.valueAsNumber));
            else widths.delete(key);
            write();
        }, {signal:lifetime});
        field.addEventListener('invalid', () => {
            // Let the signals reveal the invalid field before returning focus.
            if (!form.classList.contains('tc-sizing')) one('#tc-size-toggle', form).click();
            const find = one('#tc-col-find',form);
            if (find?.value && row.hidden) {
                find.value = '';
                find.dispatchEvent(new Event('input'));
            }
            runtime.flush();
        }, {signal:lifetime});
        row.append(field);
    }
    const first = one('.tc-size-first', form);
    one('label', first).textContent = one('thead th', wrap || form)?.textContent.trim() || t('item', 'Item');
    add(first, 'item');
    function sync() {
        for (const row of list.children) {
            const box = one('[name=metrics]', row);
            const field = one('.tc-size-field', row);
            if (box.checked && !field) add(row,box.value);
            if (field && !box.checked) {
                field.remove();
                widths.delete(box.value);
            }
        }
        write();
    }
    one('#tc-size-reset',form).addEventListener('click', () => {
        for (const field of all('.tc-size-field',form)) field.value = '';
        widths.clear();
        write();
    }, {signal:lifetime});
    list.addEventListener('change', e => {
        if (e.target.name === 'metrics') sync();
    }, {signal:lifetime});
    form.addEventListener('ultros:columns', () => { read(); sync(); }, {signal:lifetime});
    sync();
}
