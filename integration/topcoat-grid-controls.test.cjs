'use strict';
const {test} = require('node:test');
const assert = require('node:assert/strict');
const {setImmediate} = require('node:timers/promises');

test('the filter preview distinguishes amounts, durations and relative dates by field unit', async () => {
    const {setupRule} = await import('../ultros/static/workspace-filters.js');
    const input = () => Object.assign(new EventTarget(), {value:'', defaultValue:'', setCustomValidity() {}});
    const bound = input(), upper = input(), op = input(), field = input(), preview = {};
    op.selectedOptions = [{defaultSelected:true}];
    op.querySelector = () => null;
    field.selectedOptions = [{dataset:{kind:'number', unit:'gil'}}];
    const form = {
        elements:{field, op, bound, upper},
        querySelector: selector => selector === '.tc-rule-preview' ? preview : null,
    };
    const lifetime = new AbortController().signal;
    setupRule(form, {runtime:{send() {}}, lifetime});
    bound.value = '1.2m';
    upper.value = '2M';
    bound.dispatchEvent(new Event('input'));
    assert.equal(preview.textContent, 'Interpreted: 1,200,000 – 2,000,000');
    const choose = (unit, lower, kind = 'number', op = 'range') => {
        field.selectedOptions = [{dataset:{unit, kind, lower, op}}];
        field.dispatchEvent(new Event('change'));
        return preview.textContent;
    };
    assert.equal(choose('gil', '-1.2M', 'mixed', 'lt'), 'Interpreted: -1,200,000');
    assert.equal(choose('plain', '1.2m'), 'Interpreted: 1,200,000');
    assert.equal(choose('seconds', '1.2m'), 'Interpreted: 1.2 mins');
    assert.equal(choose('hours', '30m'), 'Interpreted: 30 mins');
    assert.equal(choose('timestamp', '-30m', 'time'), 'Interpreted: 30 mins ago');
    assert.equal(choose('timestamp', '30m', 'time'), 'Interpreted: 30 mins ago');
    for (const args of [
        ['rate','1m'], ['percent','1k'], ['seconds','-1m'], ['hours','2k'], ['gil','1min'],
        ['plain','1m','text','eq'], ['gil','1m','mixed','contains'], ['timestamp','1m','time','dates'],
    ]) assert.equal(choose(...args), '', args.join(' '));
});

test('Flip Finder opens the focused column and returns focus on keyboard dismissal', async t => {
    const {setupTables} = await import('../ultros/static/workspace-tables.js');
    await import('../ultros/static/workspace-flip-grid.js');
    const controller = new AbortController(), {signal} = controller;
    const doc = {getElementById: id => id === 'tc-flip-menu' ? menu : null};
    const focus = function () { doc.activeElement = this; };
    const fit = {value:'fit', focus};
    const menu = Object.assign(new EventTarget(), {
        children:[fit], style:{}, offsetWidth:120, offsetHeight:40,
        setAttribute(key, value) { this[key] = value; },
        matches() { return this.open; },
        querySelector: () => fit,
        contains: node => node === fit,
        showPopover() { this.open = true; },
        hidePopover() {
            this.dispatchEvent(new Event('beforetoggle'));
            this.open = false;
        },
    });
    const head = {}, row = {};
    head.cells = ['Item','Cost','Profit','Details'].map((label, cellIndex) => ({
        cellIndex, parentElement:head, dataset:label === 'Details' ? {} : {widthKey:label.toLowerCase(), rankLabel:label},
        getBoundingClientRect: () => ({left:cellIndex * 100, bottom:30}),
    }));
    const table = Object.assign(new EventTarget(), {
        tHead:Object.assign(new EventTarget(), {rows:[head]}), contains:() => true,
    });
    for (const [name, value] of Object.entries({
        document:doc, window:{}, location:new URL('https://ultros.invalid/flip-finder/Gilgamesh'),
        innerWidth:800, innerHeight:600,
    })) {
        globalThis[name] = value;
        t.after(() => { delete globalThis[name]; });
    }
    t.after(() => controller.abort());
    const nodes = {'#tc-trades':table, '#tc-results':{dataset:{}}, '#tc-live-flips':{}, '#tc-flip-menu':menu};
    setupTables({one: s => nodes[s], all: () => head.cells.slice(0,-1), signal, revision:''},
        () => ({lifetime:signal, source:{}}));
    const target = (name, cellIndex) => ({
        cellIndex, focus, isConnected:true, scrollIntoView() {},
        checkVisibility() { return !this.hidden; },
        matches: selector => selector.split(',').includes(name),
        closest(selector) {
            if (selector === 'tr') return row;
            if (selector === 'td,th' && cellIndex !== undefined) return this;
            if (selector === 'thead th[data-width-key]' && name === 'thead a') return head.cells[cellIndex];
            return null;
        },
    });
    Object.assign(row, target('tbody tr'));
    row.cells = head.cells.map((_, index) => target(index ? 'tbody td' : 'tbody th', index));
    const send = (target, key, mods = {}) => {
        target.focus();
        const event = Object.assign(new Event(key ? 'keydown' : 'contextmenu', {cancelable:true}), {key, ...mods});
        Object.defineProperty(event, 'target', {value:target});
        table.dispatchEvent(event);
        return event.defaultPrevented;
    };
    assert.ok(send(row, 'ArrowRight'));
    await setImmediate();
    const cost = row.cells[1];
    assert.equal(doc.activeElement, cost);
    for (const [opener, key, label] of [
        [cost, 'F10', 'Cost'], [row.cells[2], 'ContextMenu', 'Profit'],
        [row.cells[0], 'F10', 'Item'], [target('thead a', 2), 'F10', 'Profit'],
    ]) {
        opener.focus();
        assert.ok(send(opener, key, {shiftKey:key === 'F10'}));
        await setImmediate();
        assert.ok(menu.open);
        assert.equal(menu['aria-label'], label);
        assert.equal(doc.activeElement, fit);
        menu.hidePopover();
        assert.equal(doc.activeElement, opener);
    }
    for (const node of [row, row.cells[3], target('input'), target('button'), target('tbody a')]) {
        assert.equal(send(node, 'F10', {shiftKey:true}), false);
        assert.equal(send(node, 'ContextMenu'), false);
    }
    assert.equal(send(cost), false, 'body right-click stays native');
    assert.equal(send(cost, 'F10'), false);
    assert.equal(send(cost, 'F10', {shiftKey:true, ctrlKey:true}), false);
    assert.equal(send(cost, 'Enter', {altKey:true}), false);
    assert.ok(send(cost, 'ContextMenu'));
    await setImmediate();
    row.focus();
    menu.hidePopover();
    assert.equal(doc.activeElement, row, 'dismissal respects focus moved outside the menu');
    assert.ok(send(target('thead a', 1)));
    await setImmediate();
    assert.equal(menu['aria-label'], 'Cost');
    menu.hidePopover();
    menu.showPopover = undefined;
    assert.equal(send(cost, 'F10', {shiftKey:true}), false);
    assert.equal(send(target('thead a', 1)), false);
});

async function keyboardTable(t, {catalog = false, virtual = false, phone = false} = {}) {
    const {setupTables} = await import('../ultros/static/workspace-tables.js');
    await import('../ultros/static/workspace-flip-grid.js');
    const controller = new AbortController(), {signal} = controller;
    t.after(() => controller.abort());
    const nodes = {}, revealed = [];
    const focus = function () { doc.activeElement = this; };
    const element = props => Object.assign(new EventTarget(), {
        focus, isConnected:true, scrollIntoView() {},
        checkVisibility() { return !this.hidden; },
        getBoundingClientRect: () => ({left:0, bottom:20}),
        setAttribute(name, value) { this[name] = value; },
    }, props);
    const doc = {
        documentElement:{dataset:{locale:'fr'}},
        getElementById: id => nodes['#' + id],
        createElement: tag => element({
            tag, value:'', children:[], style:{}, offsetWidth:120, offsetHeight:80,
            append(...children) {
                for (const child of children) child.parentElement = this;
                this.children.push(...children);
                this.lastElementChild = this.children.at(-1);
            },
            replaceChildren() { this.children = []; },
            remove() { this.parentElement.children.splice(this.parentElement.children.indexOf(this), 1); },
            contains(child) { return this.children.some(c => child === c || c.contains(child)); },
            querySelector() { return this.children[0]; },
            querySelectorAll() {
                return this.children.flatMap(b => b.hidden || b.disabled ? [] :
                    b.tag === 'input' || b.tag === 'button' ? [b] : b.querySelectorAll());
            },
            matches() { return this.open; },
            showPopover() { this.open = true; },
            hidePopover() { this.dispatchEvent(new Event('beforetoggle')); this.open = false; },
        }),
    };
    for (const [name, value] of Object.entries({
        document:doc, window:{}, innerWidth:phone ? 320 : 1280, innerHeight:800,
        matchMedia: () => ({matches:phone}), location:new URL('https://ultros.invalid/items'),
    })) {
        globalThis[name] = value;
        t.after(() => { delete globalThis[name]; });
    }
    const keys = ['item','cost','price','source','dc','profit'];
    const makeRow = index => {
        const heading = index < 0;
        const row = element({sectionRowIndex:index, offsetHeight:32, getAttribute: () => String(index + 3)});
        row.cells = keys.map((key, cellIndex) => element({
            cellIndex, parentElement:row, textContent:key + ' ↓', style:{}, dataset:heading ? {widthKey:key} : {},
            hidden:phone && !heading && ['source','dc'].includes(key),
            controls:[], querySelectorAll() { return this.controls; }, querySelector() { return null; },
            contains(target) { return this.controls.includes(target); },
            matches(s) { return s.split(',').includes(heading ? 'thead th' : cellIndex ? 'tbody td' : 'tbody th'); },
            closest(s) {
                if (s === 'tr') return row;
                if (s === 'td,th' || heading && s === 'thead th[data-width-key]') return this;
                if (!heading && s === 'tbody td,tbody th') return this;
            },
        }));
        return row;
    };
    const head = makeRow(-1);
    const rows = Array.from({length:9}, (_, i) => makeRow(i));
    const table = element({
        tHead:element({rows:[head], offsetHeight:32}), tBodies:[{rows:virtual ? rows.slice(2,5) : rows}],
        parentElement:element({clientHeight:128, before(menu) { nodes['#' + menu.id] = menu; }}),
        contains:() => true,
    });
    nodes['#tc-columns'] = element({
        showPopover() {}, matches:() => false, querySelectorAll:() => [], getAttribute:() => null,
    });
    nodes[catalog ? '#tc-table-page table.tc-compact' : '#tc-trades'] = table;
    nodes['tbody th'] = rows[0].cells[0];
    const source = virtual ? {
        records() {}, size:() => rows.length,
        near:(row, step) => rows[row.sectionRowIndex + step],
        reveal:row => revealed.push(row.sectionRowIndex),
    } : {};
    setupTables({one: s => nodes[s], all: () => head.cells, signal, revision:''},
        catalog ? null : () => ({lifetime:signal, source}));
    const press = async (target, key, mods = {}) => {
        target.focus();
        const event = Object.assign(new Event('keydown', {cancelable:true}), {key, ...mods});
        Object.defineProperty(event, 'target', {value:target});
        table.dispatchEvent(event);
        assert.ok(event.defaultPrevented, key);
        await setImmediate();
        return doc.activeElement;
    };
    return {press, head, rows, doc, nodes, element, revealed, table, controller, source, makeRow};
}

test('catalog grid keys work without live prices or an inspector, including the last column menu', async t => {
    const {press, head, rows, nodes, doc} = await keyboardTable(t, {catalog:true});
    const first = rows[0].cells[0], last = rows[8].cells[5];
    assert.equal(first.tabIndex, 0);
    assert.equal(await press(head.cells[1], 'ArrowDown'), rows[0].cells[1]);
    assert.equal(await press(first, 'End'), rows[0].cells[5]);
    assert.equal(await press(last, 'Home'), rows[8].cells[0]);
    assert.equal(await press(first, 'PageDown'), rows[3].cells[0]);
    assert.equal(await press(rows[3].cells[0], 'PageUp'), first);
    assert.equal(await press(first, 'ArrowUp'), head.cells[0]);
    assert.equal(await press(last, 'Home', {ctrlKey:true}), head.cells[0]);
    assert.equal(await press(head.cells[0], 'End', {ctrlKey:true}), last);
    assert.equal(nodes['#tc-flip-menu'], undefined);
    await press(last, 'F10', {shiftKey:true});
    const menu = nodes['#tc-flip-menu'];
    assert.equal(menu['aria-label'], 'profit');
    assert.equal(doc.activeElement.textContent, 'Ajuster la largeur');
    assert.deepEqual(menu.children.map(b => b.disabled), [false,false,true,false]);
    menu.onkeydown({key:'Tab', shiftKey:true, target:doc.activeElement, preventDefault() {}});
    assert.equal(doc.activeElement.value, 'hide');
    menu.onkeydown({key:'Tab', shiftKey:true, target:doc.activeElement, preventDefault() {}});
    assert.equal(doc.activeElement.value, 'left');
    menu.hidePopover();
    assert.equal(doc.activeElement, last);
});

test('column actions replace Classic layout keys without dropping catalog filters or widths', async () => {
    const {layout} = await import('../ultros/static/workspace-flip-grid.js');
    const query = 'world=Gilgamesh&currency_amount=350&show=all&sort=cost&hide-cols=shops&col-order=item.cost.trades&col-widths=cost.132';
    const moved = layout(query, ['item','cost','trades'], 'trades', 'left');
    assert.deepEqual(Object.fromEntries(moved), {
        world:'Gilgamesh', currency_amount:'350', show:'all', sort:'cost',
        metrics:'trades,cost', 'col-widths':'cost.132',
    });
    const columns = ['item','cost','trades'];
    const add = (id, side, value = 'shops') => layout(query, columns, id, side, value);
    assert.deepEqual(Object.fromEntries(add('cost','after')), {
        ...Object.fromEntries(moved), metrics:'cost,shops,trades',
    });
    assert.equal(add('cost','before').get('metrics'), 'shops,cost,trades');
    assert.equal(add('trades','after').get('metrics'), 'cost,trades,shops');
    assert.equal(add('item','after').get('metrics'), 'shops,cost,trades');
    assert.equal(add('item','before'), undefined);
    assert.equal(add('missing','after'), undefined);
    assert.equal(add('cost','after','trades'), undefined);
    assert.equal(add('cost','before','shops,price'), undefined);
});

test('insertion groups hidden choices once, filters translated labels and ignores draft checkboxes', async t => {
    const {press, head, doc, nodes} = await keyboardTable(t, {catalog:true});
    const boxes = [
        ['cost','Coût',false], ['market-sales-7','Ventes',true], ['market-alive','Stock'],
        ['source','Origine'], ['market-sales','Ventes actuelles'], ['market-gil-7','Gils'],
        ['market-floor-30','Prix plancher'], ['shops','Boutiques'],
    ].map(([value,textContent,checked]) => ({value, checked, closest:() => ({textContent})}));
    // Job grids submit a disabled selection's hidden twin in its original position.
    boxes.push({value:'world', disabled:true}, {value:'world', type:'hidden'});
    nodes['#tc-columns'].querySelectorAll = () => boxes;
    await press(head.cells[2], 'ContextMenu');
    const menu = nodes['#tc-flip-menu'];
    const [before, after, panel] = menu.lastElementChild.children;
    const [input, options] = panel.children;
    assert.equal(before.textContent, 'Insérer une colonne avant…');
    assert.ok(panel.hidden);
    before.onclick({detail:0});
    assert.equal(doc.activeElement, input);
    assert.equal(input['aria-label'], 'Rechercher des colonnes');
    assert.equal(before['aria-expanded'], 'true');
    assert.deepEqual(options.children.map(c => c.textContent), [
        'Boutiques', 'Historique des ventes (7 j)', 'Ventes', 'Gils',
        'Annonces', 'Stock', 'Prix plancher', 'Historique des ventes (période choisie)', 'Ventes actuelles',
    ]);
    menu.onkeydown({key:'Tab', target:input, preventDefault() {}});
    assert.equal(doc.activeElement.value, 'shops');
    input.value = 'VENtes';
    input.oninput();
    assert.deepEqual(options.children.filter(c => c.tag === 'button').map(c => c.value),
        ['market-sales-7','market-sales']);
    after.onclick({detail:0});
    assert.equal(before['aria-expanded'], 'false');
    assert.equal(after['aria-expanded'], 'true');
    assert.equal(input.value, 'VENtes');
    input.value = 'missing';
    input.oninput();
    assert.equal(options.children[0].role, 'status');
    after.onclick({detail:0});
    assert.ok(panel.hidden);
    before.onclick({detail:0});
    const escape = new Event('keydown', {cancelable:true});
    Object.assign(escape, {key:'Escape'});
    Object.defineProperty(escape, 'target', {value:input});
    menu.onkeydown(escape);
    assert.ok(escape.defaultPrevented, 'Escape closes the menu before search can clear its text');
    assert.equal(menu.open, false);
    assert.equal(doc.activeElement, head.cells[2]);
    await press(head.cells[0], 'ContextMenu');
    assert.equal(menu.children.length, 5);
    assert.ok(menu.lastElementChild.children[0].disabled);
    assert.equal(menu.lastElementChild.children[1].disabled, false);
    assert.equal(menu.lastElementChild.children[2].children[0].value, '');
});

test('auto-fit preserves the applied position of Best world while viewing one world', async t => {
    const {press, head, table, doc, nodes} = await keyboardTable(t, {catalog:true});
    location.href = 'https://ultros.invalid/items/jobset/SAM?world=Gilgamesh&cols=ilvl,price,world&col-order=item.world.ilvl.price';
    const form = nodes['#tc-columns'];
    form.getAttribute = name => name === 'action' ? '#tc-jobset-other' : null;
    // The picker reflects col-order, including temporarily unavailable columns.
    // Toggling a draft checkbox must not change what auto-fit submits.
    form.querySelectorAll = () => [
        {value:'world', disabled:true, defaultChecked:true},
        {value:'ilvl', checked:false, defaultChecked:true},
        {value:'price', disabled:true, defaultChecked:true},
        {value:'vendor', checked:true, defaultChecked:false},
    ];
    head.cells[1].dataset.widthKey = 'ilvl';
    table.querySelectorAll = () => head.cells.slice(0, 3);
    table.querySelector = doc.querySelector = () => null;
    doc.querySelectorAll = () => [{name:'world', defaultValue:'Gilgamesh'}];
    const create = doc.createElement;
    doc.createElement = tag => tag === 'canvas' ? {
        getContext:() => ({measureText:() => ({width:100})}),
    } : create(tag);
    globalThis.getComputedStyle = () => ({font:'12px sans-serif', paddingLeft:'0', paddingRight:'0'});
    t.after(() => { delete globalThis.getComputedStyle; });
    let destination;
    location.assign = url => { destination = new URL(url); };
    await press(head.cells[1], 'ContextMenu');
    const menu = nodes['#tc-flip-menu'];
    await menu.onclick({target:{closest:() => menu.children.find(b => b.value === 'fit')}});
    assert.deepEqual(Object.fromEntries(destination.searchParams), {
        world:'Gilgamesh', metrics:'world,ilvl,price', 'col-widths':'ilvl.124',
    });
});

test('choosing a column visits the applied job-set or analyzer layout and preserves the active filters', async t => {
    const {press, head, table, doc, nodes} = await keyboardTable(t, {catalog:true});
    const form = nodes['#tc-columns'];
    form.getAttribute = name => name === 'action' ? '#tc-jobset-other' : null;
    const world = {value:'world', disabled:true, defaultChecked:false};
    form.querySelectorAll = () => [
        {value:'shops', closest:() => ({textContent:'Boutiques'})},
        {value:'price', disabled:true, defaultChecked:true}, world, {value:'source', defaultChecked:true},
    ];
    table.querySelectorAll = () => head.cells;
    const filters = {world:'Cactuar', field:'ilvl', bound:'400', 'col-widths':'price.160'};
    location.search = '?l=3~cost.price~price.160';
    head.cells[2].style.minWidth = '160px';
    doc.querySelectorAll = () => Object.entries(filters).map(([name,defaultValue]) => ({name,defaultValue}));
    doc.querySelector = () => null;
    let destination;
    location.assign = url => { destination = new URL(url); };
    const insert = async side => {
        await press(head.cells[2], 'ContextMenu');
        const menu = nodes['#tc-flip-menu'];
        const controls = menu.lastElementChild.children;
        controls.find(c => c.value === side).onclick({detail:0});
        const options = controls[2].children[1];
        await options.children[0].onclick();
        assert.equal(menu.open, false);
    };
    await insert('before');
    assert.equal(destination.hash, '#tc-jobset-other');
    assert.deepEqual(Object.fromEntries(destination.searchParams), {
        ...filters, metrics:'cost,shops,price,source,dc,profit',
    });
    // The form only reports widths for visible columns. A hidden column
    // keeps its width in the applied URL until the user resets it.
    location.search = '?metrics=cost,price,source,dc,profit&col-widths=price.160.shops.184';
    await insert('before');
    assert.equal(destination.searchParams.get('col-widths'), 'price.160.shops.184');
    // Editing a hidden input's value changes its defaultValue as well. A
    // dismissed width draft must not replace applied widths on insertion.
    filters['col-widths'] = 'price.290';
    await insert('after');
    assert.equal(destination.searchParams.get('col-widths'), 'price.160.shops.184');
    location.search = '?l=3~price~price.160';
    doc.querySelector = selector => selector === '#tc-columns .tc-size-field' ? {} : null;
    await insert('after');
    assert.equal(destination.searchParams.get('col-widths'), 'price.160');
    location.search = '';
    head.cells[2].style.minWidth = '';
    await insert('before');
    assert.equal(destination.searchParams.has('col-widths'), false);
    doc.querySelector = () => null;
    // Job sets always keep the price column, while a single-world scope
    // temporarily omits Best world even when the saved layout selected it.
    location.search = '?metrics=cost,price,world,source,dc,profit&l=3~price~price.160.world.190';
    world.defaultChecked = true;
    filters['col-widths'] = 'price.160.world.190';
    await insert('before');
    assert.equal(destination.searchParams.get('metrics'), 'cost,shops,price,world,source,dc,profit');
    assert.equal(destination.searchParams.get('col-widths'), 'price.160.world.190');
    assert.ok(nodes['#tc-flip-menu'].children.find(b => b.value === 'hide').disabled);
    head.cells[2].style.minWidth = '160px';
    filters['col-widths'] = 'price.290.world.190';
    doc.querySelector = selector => selector === '#tc-columns .tc-size-field' ? {} : null;
    await insert('after');
    assert.equal(destination.searchParams.get('col-widths'), 'price.160.world.190');
    location.search = '?show-cols=world&hide-cols=world';
    world.defaultChecked = false;
    await insert('before');
    assert.equal(destination.searchParams.get('metrics'), 'cost,shops,price,source,dc,profit');
    location.search = '';
    form.getAttribute = () => null;
    doc.querySelector = () => ({href:'https://ultros.invalid/export.csv?world=Cactuar&rank=best&window=30&cols=price'});
    await insert('after');
    assert.equal(nodes['#tc-flip-menu'].children.find(b => b.value === 'hide').disabled, false);
    assert.equal(destination.hash, '#tc-results');
    assert.deepEqual(Object.fromEntries(destination.searchParams), {
        rank:'best', window:'30', metrics:'cost,price,shops,source,dc,profit',
    });
});

test('dragging a metric inserts on the chosen side of the target in either direction', async t => {
    const {head, table, doc} = await keyboardTable(t);
    const [item, cost, price, roi] = head.cells;
    roi.dataset.widthKey = 'roi';
    table.querySelectorAll = () => [item, cost, price, roi];
    doc.querySelector = () => ({href:'https://ultros.invalid/export.csv?rank=price&metrics=cost,price,roi'});
    let destination;
    location.assign = url => { destination = new URL(url); };
    async function drag(from, to, clientX) {
        destination = undefined;
        to.getBoundingClientRect = () => ({left:200, width:100});
        const send = (type, target) => {
            const event = Object.assign(new Event(type, {cancelable:true}), {clientX});
            Object.defineProperty(event, 'target', {value:target});
            table.dispatchEvent(event);
        };
        send('dragstart', from);
        await setImmediate();
        send('drop', to);
        await setImmediate();
        if (destination) assert.equal(destination.searchParams.get('rank'), 'price');
        return destination?.searchParams.get('metrics');
    }
    assert.equal(await drag(cost, roi, 220), 'price,cost,roi');
    assert.equal(await drag(cost, roi, 280), 'price,roi,cost');
    assert.equal(await drag(roi, cost, 250), 'roi,cost,price');
    assert.equal(await drag(roi, cost, 251), 'cost,roi,price');
    assert.equal(await drag(cost, price, 220), undefined);
    assert.equal(await drag(price, cost, 280), undefined);
    assert.equal(await drag(price, item, 280), undefined);
});

test('touch and pen holds tolerate 10 px, cancel on scroll or lift, and suppress only the held sort', async t => {
    const {head, table, nodes, controller} = await keyboardTable(t, {phone:true});
    t.mock.timers.enable({apis:['setTimeout']});
    t.mock.method(performance, 'now', () => 1000);
    const heading = head.cells[1];
    const send = (type, props = {}, target = heading) => {
        const event = Object.assign(new Event(type, {cancelable:true}), {
            pointerId:1, pointerType:'touch', button:0, isPrimary:true, clientX:300, clientY:750, ...props,
        });
        Object.defineProperties(event, {target:{value:target}, timeStamp:{value:1000}});
        (type.startsWith('pointer') ? table.tHead : table).dispatchEvent(event);
        return event.defaultPrevented;
    };
    assert.equal(send('pointerdown'), false);
    send('pointerup');
    await setImmediate();
    const tick = duration => t.mock.timers.tick(duration);
    tick(501);
    assert.equal(nodes['#tc-flip-menu'], undefined);
    for (const [type, props] of [['pointercancel'], ['pointermove',{clientX:289}], ['pointermove',{clientY:761}]]) {
        send('pointerdown');
        assert.equal(send(type, props), false);
        tick(501);
        assert.equal(nodes['#tc-flip-menu'], undefined);
    }
    send('pointerdown', {pointerType:'mouse'});
    tick(501);
    assert.equal(nodes['#tc-flip-menu'], undefined);
    const grip = {matches:() => false, closest:s => s === 'button,.tc-size-grip' ? grip : heading};
    send('pointerdown', {}, grip);
    tick(501);
    assert.equal(nodes['#tc-flip-menu'], undefined);
    send('pointerdown');
    send('pointermove', {clientX:290, clientY:760});
    tick(499);
    assert.equal(nodes['#tc-flip-menu'], undefined);
    tick(1);
    const menu = nodes['#tc-flip-menu'];
    assert.ok(menu.open);
    assert.deepEqual(menu.style, {left:'200px', top:'720px'});
    let closes = 0;
    menu.addEventListener('beforetoggle', () => closes++);
    assert.ok(send('contextmenu'));
    assert.equal(closes, 0);
    send('pointerup');
    assert.ok(menu.open);
    assert.equal(send('click', {detail:0}), false);
    assert.equal(send('click', {detail:1}, head.cells[2]), false);
    assert.ok(send('click', {detail:1}));
    assert.equal(send('click', {detail:1}), false);
    menu.hidePopover();
    send('pointerdown', {pointerType:'pen'});
    tick(500);
    assert.ok(menu.open);
    send('pointerup', {pointerType:'pen'});
    tick(601);
    assert.equal(send('click', {detail:1}), false);
    menu.hidePopover();
    send('pointerdown');
    controller.abort();
    tick(501);
    assert.equal(menu.open, false);
});

test('analyzer jumps use the whole ranking, including when the initial rows have been recycled', async t => {
    const {press, rows, head, revealed} = await keyboardTable(t, {virtual:true});
    assert.equal(await press(rows[3].cells[2], 'End', {ctrlKey:true}), rows[8].cells[5]);
    assert.equal(await press(rows[8].cells[5], 'PageUp'), rows[5].cells[5]);
    assert.equal(await press(rows[5].cells[5], 'Home', {ctrlKey:true}), head.cells[0]);
    assert.equal(await press(head.cells[0], 'ArrowDown'), rows[0].cells[0]);
    assert.deepEqual(revealed, [8,5,0]);
});

test('analyzer navigation resumes from a cell scrolled out of the virtual window', async t => {
    const {rows, doc, revealed, table, controller, source, makeRow} = await keyboardTable(t, {virtual:true});
    const {parkCell} = await import('../ultros/static/workspace-board.js');
    const scroller = table.parentElement;
    globalThis.KeyboardEvent = class extends Event {
        constructor(type, init) { super(type, init); this.key = init.key; }
    };
    t.after(() => { delete globalThis.KeyboardEvent; });
    const press = async (key, mods = {}) => {
        const event = Object.assign(new KeyboardEvent('keydown', {key, bubbles:true, cancelable:true}), mods);
        scroller.dispatchEvent(event);
        await setImmediate();
        return event.defaultPrevented;
    };
    rows[3].cells[2].focus();
    parkCell(scroller, rows[3], source, controller.signal);
    assert.equal(doc.activeElement, scroller);
    // A long scroll can also evict the original node from the board's cache.
    rows[3] = makeRow(3);
    const replacement = rows[3].cells[2];
    replacement.focus = () => {
        scroller.dispatchEvent(new Event('blur'));
        doc.activeElement = replacement;
    };
    replacement.dispatchEvent = event => {
        Object.defineProperty(event, 'target', {value:replacement});
        return table.dispatchEvent(event);
    };
    assert.equal(await press('ArrowLeft', {altKey:true}), false);
    assert.deepEqual(revealed, []);
    assert.equal(await press('ArrowRight'), true);
    assert.deepEqual(revealed, [3]);
    assert.equal(doc.activeElement, rows[3].cells[3]);
    parkCell(scroller, rows[3], source, controller.signal);
    scroller.dispatchEvent(new Event('blur'));
    scroller.focus();
    assert.equal(await press('ArrowRight'), false);
    assert.equal(doc.activeElement, scroller);
});

test('Page Up and Down exclude the virtual spacer from the sticky heading height', async t => {
    const {press, rows, table} = await keyboardTable(t, {virtual:true});
    // The board mounts its filters, sizer and the space above recycled rows
    // in the thead. Only the first two rows subtract from the viewport.
    table.tHead.rows.push({offsetHeight:16}, {offsetHeight:0}, {offsetHeight:32000});
    table.tHead.offsetHeight = 32048;
    assert.equal(await press(rows[5].cells[2], 'PageUp'), rows[3].cells[2]);
    assert.equal(await press(rows[3].cells[2], 'PageDown'), rows[5].cells[2]);
});

test('compact keyboard navigation skips hidden cells and keeps jumps within mounted cards', async t => {
    const {press, rows, revealed} = await keyboardTable(t, {virtual:true, phone:true});
    const [, , price, , , profit] = rows[2].cells;
    assert.equal(await press(price, 'ArrowRight'), profit);
    assert.equal(await press(profit, 'ArrowLeft'), price);
    assert.equal(await press(profit, 'Home', {ctrlKey:true}), rows[2].cells[0]);
    assert.equal(await press(price, 'End', {ctrlKey:true}), rows[4].cells[5]);
    assert.deepEqual(revealed, []);
});

test('Enter and F2 focus controls without activation, Tab cycles, Escape returns to the cell', async t => {
    const {press, rows, doc, element} = await keyboardTable(t, {catalog:true});
    const cell = rows[0].cells[0], link = element({}), copy = element({});
    cell.controls = [link, element({hidden:true}), copy];
    for (const key of ['Enter','F2']) {
        assert.equal(await press(cell, key), link);
        const send = (key, shiftKey=false) => {
            const event = Object.assign(new Event('keydown', {cancelable:true}), {key, shiftKey});
            Object.defineProperty(event, 'target', {value:doc.activeElement});
            cell.dispatchEvent(event);
            assert.ok(event.defaultPrevented);
            return doc.activeElement;
        };
        assert.equal(send('Tab'), copy);
        assert.equal(send('Tab'), link);
        assert.equal(send('Tab', true), copy);
        assert.equal(send('Escape'), cell);
        assert.equal(cell.tabIndex, 0);
    }
});
