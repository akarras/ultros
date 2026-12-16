// Apply and reset are plain GET requests. Enhance the picker on demand.
export function setupColumns({one, all, el}) {
    const form = one('#tc-columns');
    if (!form || form.dataset.enhanced) return;
    form.dataset.enhanced = 'true';
    const list = one('.tc-col-choices', form);
    const status = one('#tc-col-status', form);
    const apply = one('button[type=submit]', form);
    if (list.children.length > 12 && !one('#tc-col-find',form)) {
        const input=el('input','');
        input.id='tc-col-find';
        input.type='search';
        input.autocomplete='off';
        input.placeholder='Find a column…';
        input.setAttribute('aria-label','Find a column');
        input.addEventListener('input',()=>{
            const query=input.value.trim().toLowerCase();
            let matches=0;
            for(const choice of list.children){
                choice.hidden=!one('label',choice).textContent.toLowerCase().includes(query);
                if(!choice.hidden)matches++;
            }
            status.textContent=query?matches+' matching':selection().length+' selected';
        });
        list.before(input);
    }
    const selection = () => all('input:checked', list).map(box => box.closest('.tc-col'));
    const update = (message = '') => {
        const active = selection();
        const checked = active.length;
        apply.disabled = !checked;
        status.textContent = message || (checked ? checked + ' selected' : 'Choose a column');
        for (const row of list.children) {
            // Keep focus on the same control when it reaches an edge.
            one('[data-move=up]', row).setAttribute('aria-disabled', String(row === active[0]));
            one('[data-move=down]', row).setAttribute('aria-disabled', String(row === active.at(-1)));
        }
    };
    for (const row of list.children) {
        const name = one('label', row).textContent;
        for (const up of [true, false]) {
            const button = el('button', up ? '↑' : '↓');
            button.type = 'button';
            button.dataset.move = up ? 'up' : 'down';
            button.setAttribute('aria-label', 'Move ' + name + (up ? ' up' : ' down'));
            button.addEventListener('click', () => {
                const active = selection();
                const next = active.indexOf(row) + (up ? -1 : 1);
                const sibling = active[next];
                if (!sibling) return;
                if (up) row.after(sibling);
                else row.before(sibling);
                update(name + ' · ' + (next+1) + ' of ' + active.length);
                row.scrollIntoView({block:'nearest'});
            });
            row.append(button);
        }
    }
    list.addEventListener('change', event => {
        if (event.target.name === 'metrics') update();
    });
    update();
    widthEditor(form, list, {one, all, el});
}

// A width is a minimum. Keep auto sizing for every unspecified column.
// The server decodes and bounds imported layouts before they get here.
function widthEditor(form, list, {one, all, el}) {
    const packed = form.elements.namedItem('col-widths');
    if (!packed || one('#tc-size-toggle', form)) return;
    const toggle = el('button', 'Widths', 'tc-view-button');
    toggle.type = 'button';
    toggle.id = 'tc-size-toggle';
    toggle.setAttribute('aria-pressed', 'false');
    one('.tc-title button', form).before(toggle);
    toggle.addEventListener('click', () => {
        const active = form.classList.toggle('tc-sizing');
        toggle.setAttribute('aria-pressed', String(active));
        if (active && !one('.tc-size-tools', form)) build();
    });

    function build() {
        const tools = el('div', '', 'tc-size-tools');
        const hint = el('span', 'Minimum width · 60–800 px');
        hint.id = 'tc-size-hint';
        const reset = el('button', 'Reset all', 'tc-view-button');
        reset.type = 'button';
        reset.setAttribute('aria-label', 'Reset all column widths to automatic');
        tools.append(hint, reset);
        const first = el('div', '', 'tc-col tc-size-first');
        const label = el('label', one('#tc-table-page thead th')?.textContent.trim() || 'Item');
        label.htmlFor = 'tc-size-item';
        first.append(label);
        list.before(tools, first);

        const values = packed.value.split('.');
        const widths = new Map();
        for (let i=0; i+1<values.length; i+=2) widths.set(values[i],values[i+1]);
        function write() {
            packed.value = [...widths].flat().join('.');
            packed.disabled = !widths.size;
        }
        function add(row, key) {
            const field = el('input', '', 'tc-size-field');
            field.id = 'tc-size-' + key;
            field.type = 'number';
            field.inputMode = 'numeric';
            field.autocomplete = 'off';
            field.min = '60';
            field.max = '800';
            field.placeholder = 'Auto';
            field.value = widths.get(key) || '';
            field.setAttribute('aria-label', 'Minimum width in pixels for '+one('label',row).textContent);
            field.setAttribute('aria-describedby', hint.id);
            field.addEventListener('input', () => {
                if (field.value && field.validity.valid) widths.set(key, String(field.valueAsNumber));
                else widths.delete(key);
                write();
            });
            field.addEventListener('invalid', () => {
                // A search or a switch back to ordering can hide the bad input.
                if (!form.classList.contains('tc-sizing')) toggle.click();
                row.hidden = false;
            });
            row.append(field);
        }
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
        reset.addEventListener('click', () => {
            for (const field of all('.tc-size-field',form)) field.value = '';
            widths.clear();
            write();
        });
        list.addEventListener('change', e => {
            if (e.target.name === 'metrics') sync();
        });
        sync();
    }
}

// The same GET form also works on the server without these hints.
export function setupRule(form) {
    const {field,op,bound,upper}=form.elements;
    const submit=form.querySelector('button[type=submit]');
    function change(){
        const hasField=!!field.value;
        const text=field.selectedOptions[0]?.dataset.kind==='text';
        for (const option of op.options) {
            const unavailable=option.value==='contains'?!text:option.value==='range'&&text;
            option.hidden=option.disabled=unavailable;
        }
        if(op.selectedOptions[0]?.disabled)op.value=text?'contains':'range';
        const range=op.value==='range',value=hasField&&!['present','missing'].includes(op.value);
        op.closest('label').hidden=op.disabled=!hasField;
        bound.closest('label').hidden=bound.disabled=!value;
        upper.closest('label').hidden=upper.disabled=!hasField||!range;
        bound.closest('label').firstChild.textContent=range?'Min':'Value';
        bound.required=value&&!range;
        bound.placeholder=range?'Any':text?'Text':'Amount';
        submit.textContent=hasField?'Apply filter':'Set history';
    }
    field.addEventListener('change',change);
    op.addEventListener('change',change);
    change();
}
