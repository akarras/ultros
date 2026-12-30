// Run with: node --test integration/topcoat-workspace-perf.test.cjs
'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { resolve } = require('node:path');

const readStatic = name => readFileSync(resolve(__dirname, '../ultros/static', name), 'utf8');

function asDataUrl(source, tag = '') {
    const suffix = tag ? `\n//# sourceURL=${tag}\n` : '';
    return 'data:text/javascript;base64,' + Buffer.from(source + suffix).toString('base64');
}

function makeFakeElement(tag, { id = '', className = '', dataset = {}, attrs = {}, hidden = false, value = '', checked = false, open = false, textContent = '' } = {}) {
    const listeners = new Map();
    const children = [];
    const attributes = new Map(Object.entries(attrs));
    const classSet = new Set(className ? className.split(/\s+/).filter(Boolean) : []);
    const styleProps = new Map();
    let _hidden = hidden;
    let _textContent = textContent;
    let _value = value;
    let _checked = checked;
    let _open = open;

    const el = {
        tagName: tag.toUpperCase(),
        localName: tag.toLowerCase(),
        id,
        dataset: { ...dataset },
        children,
        parentElement: null,
        isConnected: true,
        open: _open,
        get hidden() { return _hidden; },
        set hidden(v) { _hidden = Boolean(v); },
        get textContent() { return _textContent; },
        set textContent(v) { _textContent = String(v); },
        get value() { return _value; },
        set value(v) { _value = String(v); },
        get checked() { return _checked; },
        set checked(v) { _checked = Boolean(v); },
        get className() { return [...classSet].join(' '); },
        set className(v) {
            classSet.clear();
            for (const c of String(v).split(/\s+/).filter(Boolean)) classSet.add(c);
        },
        classList: {
            add: (...cs) => cs.forEach(c => classSet.add(c)),
            remove: (...cs) => cs.forEach(c => classSet.delete(c)),
            contains: c => classSet.has(c),
            toggle: (c, force) => {
                const next = force === undefined ? !classSet.has(c) : Boolean(force);
                if (next) classSet.add(c); else classSet.delete(c);
                return next;
            },
        },
        style: {
            _minWidth: '',
            get minWidth() { return this._minWidth; },
            set minWidth(v) { this._minWidth = v; el._onStyleWrite?.('minWidth', v); },
            setProperty: (k, v) => { styleProps.set(k, v); el._onStyleWrite?.(k, v); },
            getPropertyValue: k => styleProps.get(k) || '',
            left: '',
            top: '',
        },
        setAttribute(k, v) { attributes.set(k, String(v)); },
        getAttribute(k) { return attributes.has(k) ? attributes.get(k) : null; },
        hasAttribute(k) { return attributes.has(k); },
        removeAttribute(k) { attributes.delete(k); },
        append(...nodes) {
            for (const n of nodes) {
                if (n && typeof n === 'object') n.parentElement = el;
                children.push(n);
            }
            el._onDomWrite?.('append');
        },
        prepend(...nodes) {
            for (const n of nodes) {
                if (n && typeof n === 'object') n.parentElement = el;
            }
            children.unshift(...nodes);
            el._onDomWrite?.('prepend');
        },
        before() { el._onDomWrite?.('before'); },
        insertBefore(node) {
            if (node && typeof node === 'object') node.parentElement = el;
            children.push(node);
        },
        replaceChildren(...nodes) {
            children.length = 0;
            for (const n of nodes) {
                if (n && typeof n === 'object') n.parentElement = el;
                children.push(n);
            }
            el._onDomWrite?.('replaceChildren');
        },
        replaceWith(next) { el._replacedWith = next; },
        remove() { el._removed = true; el.isConnected = false; },
        contains(other) {
            if (other === el) return true;
            return children.some(c => c && typeof c === 'object' && c.contains?.(other));
        },
        matches() { return false; },
        closest() { return null; },
        querySelector() { return null; },
        querySelectorAll() { return []; },
        focus() { el._focused = true; },
        select() {},
        blur() {},
        showModal() { el.open = true; el._showModalCalls = (el._showModalCalls || 0) + 1; },
        close() {
            el.open = false;
            el.dispatchEvent({ type: 'close', target: el, currentTarget: el });
        },
        scrollIntoView() {},
        addEventListener(type, fn, opts) {
            if (opts?.signal?.aborted) return;
            if (!listeners.has(type)) listeners.set(type, new Set());
            const entry = { fn, once: Boolean(opts?.once) };
            listeners.get(type).add(entry);
            opts?.signal?.addEventListener('abort', () => listeners.get(type)?.delete(entry), { once: true });
        },
        removeEventListener(type, fn) {
            const set = listeners.get(type);
            if (!set) return;
            for (const entry of set) if (entry.fn === fn) set.delete(entry);
        },
        dispatchEvent(event) {
            const set = listeners.get(event.type);
            if (!set) return;
            for (const entry of [...set]) {
                if (entry.once) set.delete(entry);
                entry.fn(event);
            }
        },
        listenerCount(type) {
            return listeners.get(type)?.size || 0;
        },
    };
    return el;
}

function withGlobals(overrides, fn) {
    const saved = new Map();
    for (const [k, v] of Object.entries(overrides)) {
        saved.set(k, Object.getOwnPropertyDescriptor(globalThis, k));
        Object.defineProperty(globalThis, k, { value: v, writable: true, configurable: true });
    }
    const restore = () => {
        for (const [k, desc] of saved) {
            if (desc) Object.defineProperty(globalThis, k, desc);
            else delete globalThis[k];
        }
    };
    try {
        const res = fn();
        if (res && typeof res.then === 'function') {
            return res.finally(restore);
        }
        restore();
        return res;
    } catch (err) {
        restore();
        throw err;
    }
}

test('the picker uses every workshop shortfall, keeping the output and editable tables separate', async () => {
    const document = makeFakeElement('document');
    document.readyState = 'loading';
    const slot = makeFakeElement('div');
    document.querySelector = selector => selector === '#tc-add-slot' ? slot : null;
    await withGlobals({document, window: makeFakeElement('window')}, async () => {
        const source = readStatic('workspace.js') + '\nexport {registerListActions};';
        const {registerListActions} = await import(asDataUrl(source, 'workshop-picker'));
        const opened = [];
        registerListActions(new AbortController().signal, (...args) => opened.push(args));
        const button = makeFakeElement('button', {textContent:'素材を追加…'});
        button.closest = selector => selector.includes('.tc-list-batch') ? button : null;
        button.matches = selector => selector === '.tc-list-batch';
        const click = () => document.dispatchEvent({type:'click', target:button});
        const materials = [
            [2, 12, 'nq-only', 'シャード'], [5057, 1, 'nq', 'アイアンインゴット'],
            [5111, 7, 'nq-only', '鉄鉱'], [5058, 3, 'nq', 'A & B "C"'],
        ];
        button.ariaLabel = '素材を追加… · 工房';
        button.dataset.listItems = JSON.stringify(materials);
        click();
        assert.deepEqual(opened.pop(), [
            materials.map(([id, quantity, quality, name]) => ({id, quantity, quality, name})),
            button.ariaLabel,
        ]);
        button.dataset.listItems = '[]';
        click();
        assert.equal(opened.length, 0);

        delete button.dataset.listItems;
        delete button.ariaLabel;
        const cell = makeFakeElement('th', {dataset:{listItem:'5057', listQuality:'nq', listQuantity:'4'}});
        const anchor = makeFakeElement('a', {textContent:'Iron Ingot'});
        anchor.pathname = '/item/5057';
        cell.querySelector = selector => selector === 'a' ? anchor : null;
        button.nextElementSibling = {querySelectorAll: () => [cell]};
        cell.dataset.listQuantity = '2';
        click();
        assert.equal(opened.pop()[0][0].quantity, 2);

        const output = makeFakeElement('button');
        output.closest = selector => selector.includes('.tc-list-pick') ? output : cell;
        cell.dataset = {listItem:'9462', listQuality:'nq-only'};
        anchor.pathname = '/item/9462';
        anchor.textContent = 'Aetherial Wheel Stand';
        document.dispatchEvent({type:'click', target:output});
        assert.deepEqual(opened.pop(), [[{
            id:9462, quantity:1, quality:'nq-only', name:anchor.textContent,
            href:'/item/9462?full=1#item-add-to-list',
        }]]);
    });
});

test('only scrip batches scale per craft and keep manual quantities and exclusions', async () => {
    const dialog = makeFakeElement('dialog'), form = makeFakeElement('form'), entries = makeFakeElement('div');
    const field = (tag = 'input') => makeFakeElement(tag);
    form.elements = {quantity:field(), quality:field('select'), destination:field('select')};
    form.elements.destination.options = [];
    const row = () => ({
        span:field('span'), 'input[type=number]':field(), 'input[type=checkbox]':makeFakeElement('input', {checked:true}),
        select:field('select'),
    });
    const label = () => ({input:Object.assign(makeFakeElement('input', {value:'1'}), {max:'2147483647'})});
    const nodes = {
        '#tc-add-form':form, '.tc-batch-items':entries,
        '#tc-add-row-template':{content:{firstElementChild:row}},
        '#tc-scrip-crafts':{content:{firstElementChild:label}},
    };
    const one = (selector, root) => root?.[selector] || (selector in nodes ? nodes[selector] : field());
    const document = {importNode:source=>source()};
    await withGlobals({document}, async () => {
        const {enablePicker} = await import(asDataUrl(readStatic('workspace-picker.js')));
        const open = enablePicker({
            one, template:()=>dialog, slot:{after(){}}, runtime:{mount(){},send(){},flush(){}},
            checkCopies:async()=>{}, read:()=>null, pendingLocalEdits:()=>()=>false,
        });
        const items = [2,3,5].map((quantity,id)=>({id:id+1, quantity, quality:'nq', name:'Material '+id}));
        await open(items, 'Add ingredients');
        const [control, first, second, third] = entries.children;
        const quantities = () => [first, second, third].map(r=>Number(r['input[type=number]'].value));
        const input = (node, value) => {
            node.value = value;
            node.valueAsNumber = Number(value);
            node.dispatchEvent({type:'input'});
        };
        assert.equal(control.input.value, '1');
        input(control.input, 3);
        assert.deepEqual(quantities(), [6,9,15]);
        input(first['input[type=number]'], 7);
        const included = second['input[type=checkbox]'];
        included.checked = false;
        included.dispatchEvent({type:'change'});
        input(control.input, 4);
        assert.deepEqual(quantities(), [7,9,20]);
        assert.equal(included.checked, false);
        included.checked = true;
        included.dispatchEvent({type:'change'});
        assert.deepEqual(quantities(), [7,12,20]);
        input(control.input, 1.5);
        assert.deepEqual(quantities(), [7,12,20]);
        input(control.input, 2147483647);
        assert.deepEqual(quantities(), [7,2147483647,2147483647]);
        await open(items, 'Add ingredients');
        assert.equal(entries.children[0].input.value, '1');
        assert.equal(entries.children[1]['input[type=number]'].value, '2');
        await open([items[0]]);
        assert.equal(entries.children.length, 0);
        nodes['#tc-scrip-crafts'] = null;
        await open(items, 'Workshop materials');
        assert.deepEqual(entries.children.map(r=>Number(r['input[type=number]'].value)), [2,3,5]);
    });
});

test('workshop inspection keeps the output and materials separate and drops filtered-out offers', async () => {
    const runtime = await import(asDataUrl(readStatic('workspace-runtime.js')));
    const {inspector} = await import(asDataUrl(readStatic('workspace-analysis.js')));
    const el = (tag, textContent, className) => Object.assign(makeFakeElement(tag, {textContent, className}), {
        firstChild:{textContent}, cloneNode(){return el(tag, textContent, className);},
        getBoundingClientRect:()=>({top:100, bottom:110}),
    });
    const panel = el('aside'), body = el('div'), table = el('table'), tbody = el('tbody');
    const row = el('tr'), output = el('button'), batch = el('button', '素材を追加…', 'tc-list-batch');
    const controls = Array.from({length:5}, () => el('button'));
    controls[3].textContent = 'Add to list';
    let outputClicks = 0;
    output.click = () => ++outputClicks;
    const items = '[[5057,2,"nq","鉄"],[5111,3,"nq-only","鉄鉱"]]';
    batch.dataset.listItems = items;
    batch.cloneNode = () => makeFakeElement('button', {dataset:{...batch.dataset}, className:batch.className});
    table.tBodies = [tbody];
    row.cells = [el('th')];
    row.parentElement = tbody;
    row.closest = selector => selector === 'tr' ? row : null;
    panel.getBoundingClientRect = () => ({top:500});
    const template = {content:{firstElementChild:{}}};
    const nodes = {
        '#tc-inspect':panel, '#tc-trades':table, '#tc-inspect-actions':template, '#tc-comparison':template,
        '.tc-inspect-body':body, '.tc-inspect-item':el('div'), '.tc-inspect-open':el('button'),
        'th img':el('img'), 'th span':el('span','工房'), 'td:last-child a':el('a'),
        '.tc-list-pick,.tc-list-batch':output, '.tc-list-pick':output, '.tc-list-batch':batch,
    };
    const all = s => s==='tbody tr' ? [row] : s==='.tc-inspect-heading button' ? controls : [];
    const life = new AbortController();
    await withGlobals({document:makeFakeElement('document')}, () => {
        const {source} = inspector({one:s=>nodes[s], all, el, attach:()=>life},runtime);
        tbody.dispatchEvent({type:'click', target:row});
        runtime.flush();
        assert.equal(panel.hidden,false);
        controls[3].dispatchEvent({type:'click'});
        assert.equal(outputClicks,1);
        const shown = body.children.find(node => node.classList.contains('tc-list-batch'));
        source.adopt({size:()=>0, near:()=>undefined});
        runtime.flush();
        assert.equal(panel.hidden,true,'the selected offer was removed by the board filter');
        assert.equal(body.children.length,0);
        assert.equal(shown?.dataset.listItems,items);
    });
    life.abort();
});

async function liveFixture() {
    const sockets = [];
    class FakeWS {
        static OPEN = 1;
        static CLOSED = 3;
        constructor(url) {
            this.url = String(url);
            this.readyState = FakeWS.OPEN;
            this.sent = [];
            sockets.push(this);
        }
        send(data) { this.sent.push(JSON.parse(data)); }
        close() { this.readyState = FakeWS.CLOSED; }
    }

    const windowTarget = makeFakeElement('window');
    const docTarget = makeFakeElement('document');
    docTarget.hidden = false;
    docTarget.activeElement = null;

    const mockRuntimeUrl = asDataUrl(
        'export const snapshot = (...args) => globalThis.__liveTestSnapshot(...args);',
        'mock-runtime-live'
    );
    const liveSrc = readStatic('workspace-live.js');
    const replaced = liveSrc.replace(
        "import('./workspace-runtime.js'+new URL(import.meta.url).search)",
        `import(${JSON.stringify(mockRuntimeUrl)})`
    );
    assert.notEqual(replaced, liveSrc, 'workspace-live.js runtime import pattern must match');

    const liveUrl = asDataUrl(replaced, 'workspace-live-test');
    const live = await import(liveUrl);
    return { ...live, liveUrl, mockRuntimeUrl, FakeWS, sockets, windowTarget, docTarget };
}

async function editingList(t, run, {search = '?status=saved', navHref} = {}) {
    const {liveUrl, mockRuntimeUrl, FakeWS, sockets, windowTarget, docTarget} = await liveFixture();
    const {followList} = await import(asDataUrl(readStatic('workspace-collaboration.js')
        .replace("'./workspace-live.js'+revision",JSON.stringify(liveUrl))
        .replace("'./workspace-runtime.js'+revision",JSON.stringify(mockRuntimeUrl))));
    const viewer = '900000000000000101';
    const page = new AbortController();
    const room = makeFakeElement('section');
    const draft = makeFakeElement('input',{value:'7'});
    draft.defaultValue = '2';
    draft.form = {toggleAttribute(){}};
    const watch = {dataset:{editable:'true',access:'Write',version:'v1'}};
    room.append(watch,draft);
    const tools = makeFakeElement('div');
    tools.append(...['a','span','button','a','a'].map(tag=>makeFakeElement(tag)));
    const [,status,toggle] = tools.children;
    const one = (sel,root)=>({
        '#tc-list-room':room,
        '#tc-list-live':{content:{firstElementChild:tools}},
        '#tc-list-watch':root===room ? room.children[0] : root?.childNodes?.[0],
        '#tc-shopping,#tc-project':{dataset:{list:'8'}},
    })[sel];
    const reads = [];
    const replies = [{hasChildNodes:()=>false}];
    const message = data=>sockets.at(-1).onmessage({data:JSON.stringify(data)});
    const flush = async (delay=0)=>{
        t.mock.timers.tick(delay);
        await new Promise(resolve=>setImmediate(resolve));
    };
    t.mock.timers.enable({apis:['setTimeout','Date']});
    await withGlobals({
        window:Object.assign(windowTarget,{WebSocket:FakeWS}), WebSocket:FakeWS,
        document:Object.assign(docTarget,{importNode:node=>node}), navigator:{onLine:true},
        addEventListener:windowTarget.addEventListener, location:new URL('https://ultros.invalid/list/8' + search),
        __liveTestSnapshot:async (panel,path,opts)=>{
            reads.push([panel,path,JSON.parse(opts)]);
            const reply = replies.shift();
            if (reply instanceof Error) throw reply;
            return reply;
        },
    }, async ()=>{
        await followList({one,all:()=>[],pendingLocalEdits:()=>()=>false,signal:page.signal,navHref},viewer,'8',()=>{});
        sockets[0].onopen();
        message({Subscribed:{subscription_id:1}});
        await flush(600);
        assert.equal(reads[0][2].version,'v1');
        room.dispatchEvent({type:'input',target:draft});
        const snapshot = editable=>({
            innerHTML:String(editable), hasChildNodes:()=>true,
            childNodes:[{dataset:{editable:String(editable),access:editable?'Write':'Read'}}],
        });
        await run({room,draft,status,toggle,viewer,reads,replies,snapshot,sockets,message,flush,
            recovery:tools.children[4],page});
        page.abort();
    });
}

test('a revoked session carries the language but drops private filters from the login return',async t=>{
    await editingList(t,async ({room,recovery})=>{
        assert.equal(recovery.href,'/list/8?full=1&lang=en');
        room.dataset.accessLost='session';
        room.dispatchEvent({type:'ultros:trip-revoked'});
        const login=new URL(recovery.href,location.href);
        assert.equal(login.searchParams.get('next'),'/list/8?lang=en');
    },{search:'?lang=en&find=private&review=7',navHref:href=>href+(href.includes('?')?'&':'?')+'lang=en'});
});

test('a reconnect session denial closes a paused room and offers sign-in',async t=>{
    await editingList(t,async ({room,recovery,toggle})=>{
        toggle.dispatchEvent({type:'click'});
        room.dataset.accessLost='session';
        room.dispatchEvent({type:'ultros:list-denied'});
        assert.equal(room.children.length,0);
        assert.equal(toggle.hidden,true);
        assert.equal(recovery.hidden,false);
        assert.equal(recovery.href,'/login?next=%2Flist%2F8');
    });
});

test('a generic socket error checks list access before resubscribing and preserves an unfocused draft', async t=>{
    await editingList(t,async ({room,draft,viewer,reads,replies,snapshot,sockets,message,flush})=>{
        replies.push(snapshot(true));
        message({Error:{message:'too many active subscriptions, max is 64'}});
        await flush();
        assert.deepEqual(reads[1],['tc-list-update','/list/8',{viewer,counts:false}]);
        assert.equal(room.children[1],draft);
        assert.equal(draft.value,'7');
        await flush(1000);
        assert.equal(sockets.length,2);
        sockets[1].onopen();
        assert.deepEqual(sockets[1].sent,[{SubscribeList:{subscription_id:1,list_id:8}}]);
        // A downgrade during reconnection still has to remove write controls.
        replies.push(snapshot(false));
        message({Subscribed:{subscription_id:1}});
        await flush(3000);
        assert.equal(room.children[0].dataset.editable,'false');
        assert.equal(room.contains(draft),false);
    });
});

test('an inconclusive relay error retries an unavailable read and clears a denied list during editing', async t=>{
    await editingList(t,async ({room,draft,status,toggle,reads,replies,sockets,message,flush})=>{
        replies.push(new Error('unavailable'),null);
        message({SubscriptionEvent:{subscription_id:1,event:{
            Error:{message:'forbidden: no verified read access to list 8'}
        }}});
        await flush();
        assert.equal(room.children[1],draft);
        assert.match(status.textContent,/Retrying/);
        await flush(10000);
        assert.equal(reads.length,3);
        assert.equal(room.children.length,0);
        assert.match(status.textContent,/access changed/);
        assert.equal(toggle.hidden,true);
        await flush(30000);
        assert.equal(sockets.length,1);
    });
});

test('a temporary list render failure preserves the edit through retry and reconnect',async t=>{
    await editingList(t,async ({room,draft,status,replies,snapshot,sockets,message,flush})=>{
        replies.push(new Error('unavailable'),snapshot(true),snapshot(true));
        message({SubscriptionEvent:{subscription_id:1,event:{
            Error:{message:'forbidden: no verified read access to list 8'}
        }}});
        await flush();
        assert.match(status.textContent,/Retrying/);
        await flush(10000);
        await flush(1000);
        assert.equal(sockets.length,2);
        sockets[1].onopen();
        message({Subscribed:{subscription_id:1}});
        await flush(3000);
        assert.equal(room.children[1],draft);
        assert.equal(draft.value,'7');
        assert.match(status.textContent,/pending/);
    });
});

async function revokeCachedList(t,status,error,check){
    await editingList(t,async ({viewer,room,replies,message,flush,recovery,page})=>{
        const suffix=viewer+'.8';
        const doc='ultros.listdoc.v1.'+suffix;
        const pause='ultros.listdoc.write-paused.v1.'+suffix;
        const generation='ultros.listdoc.generation.v1.'+suffix;
        const index='ultros.listdoc.index.v1.'+viewer;
        const receipt='ultros.workspace.synced.v1.'+suffix;
        const other='ultros.listdoc.v1.900000000000000102.8';
        const saved=new Map([[doc,'snapshot'],[pause,'1'],[generation,'9007199254740993'],
            [index,JSON.stringify({lists:{8:{permission:2,has_snapshot:true},9:{permission:1}}})],
            [other,'another account']]);
        const original=new Map(saved);
        const receipts=new Map([[receipt,'digest']]);
        const calls=[],locks=[];
        const response=Promise.withResolvers();
        await withGlobals({
            localStorage:{getItem:key=>saved.get(key)??null,removeItem:key=>saved.delete(key),setItem:(k,v)=>saved.set(k,v)},
            sessionStorage:{removeItem:key=>receipts.delete(key)},
            navigator:{onLine:true,locks:{request:(key,fn)=>locks.push({key,fn})}},
            fetch:(url,opts)=>{calls.push([url,opts]);return response.promise;}
        },async ()=>{
            replies.push(null);
            message({SubscriptionEvent:{subscription_id:1,event:{ListUpdate:{}}}});
            await flush(3000);
            assert.equal(room.children.length,0,'close the private view before waiting on the API');
            assert.deepEqual(saved,original);
            assert.equal(calls.length,1);
            const [[url,opts]]=calls;
            assert.equal(url,'/api/v1/list/8?viewer='+viewer);
            assert.equal(opts.redirect,'error');
            assert.equal(opts.cache,'no-store');
            const confirm=async ()=>{
                response.resolve({status,json:async()=>({ApiError:error})});
                await flush();
            };
            await check({confirm,saved,original,locks,doc,generation,pause,index,viewer,receipts,recovery,page});
            assert.equal(saved.get(other),'another account');
        });
    });
}

test('a viewer-bound denial fences old saves and removes only this Classic copy and permission',async t=>{
    await revokeCachedList(t,403,'Forbidden',async ({confirm,saved,locks,doc,generation,pause,index,viewer,receipts})=>{
        await confirm();
        assert.equal(saved.has(doc),false);
        assert.equal(saved.has(pause),false);
        assert.equal(saved.get(generation),'9007199254740994');
        assert.equal(receipts.size,0);
        assert.equal(JSON.parse(saved.get(index)).lists[8].permission,2);
        assert.equal(locks[0].key,'ultros-account-lists:'+viewer);
        locks[0].fn();
        assert.deepEqual(JSON.parse(saved.get(index)),{lists:{9:{permission:1}}});
    });
});

for(const marker of ['doc','pause']){
    test('a delayed index purge protects a reopened list with a newer '+marker,async t=>{
        await revokeCachedList(t,404,'NotFound',async ({confirm,saved,locks,doc,pause,index})=>{
            await confirm();
            assert.equal(saved.has(doc),false);
            if(marker==='doc')saved.set(doc,'reopened');
            else saved.set(pause,'1');
            locks[0].fn();
            assert.equal(JSON.parse(saved.get(index)).lists[8].permission,2);
        });
    });
}

for(const [status,error] of [[401,'NotAuthenticated'],[400,{BadRequest:'signed-in account changed; reload to continue'}],
    [503,'Forbidden'],[403,'NotFound'],[200,null]]){
    test('Classic data survives an inconclusive denial check with HTTP '+status,async t=>{
        await revokeCachedList(t,status,error,async ({confirm,saved,original,locks,receipts,recovery})=>{
            await confirm();
            assert.deepEqual(saved,original);
            assert.equal(locks.length,0);
            assert.equal(receipts.size,1);
            if(status===401 || status===400){
                assert.equal(recovery.hidden,false);
                assert.equal(recovery.href,'/login?next=%2Flist%2F8');
            }
        });
    });
}

test('a late denial cannot purge a newer Classic snapshot',async t=>{
    await revokeCachedList(t,403,'Forbidden',async ({confirm,saved,doc,locks})=>{
        saved.set(doc,'newer');
        await confirm();
        assert.equal(saved.get(doc),'newer');
        assert.equal(locks.length,0);
    });
});

test('a newer Classic generation protects even identical snapshot bytes',async t=>{
    await revokeCachedList(t,403,'Forbidden',async ({confirm,saved,doc,generation,locks})=>{
        saved.set(generation,'9007199254740994');
        await confirm();
        assert.equal(saved.get(doc),'snapshot');
        assert.equal(locks.length,0);
    });
});

test('a newer grant protects unchanged snapshot bytes from a late denial',async t=>{
    await revokeCachedList(t,403,'Forbidden',async ({confirm,saved,index,locks})=>{
        const changed=JSON.parse(saved.get(index));
        changed.lists[8].permission=3;
        saved.set(index,JSON.stringify(changed));
        const expected=new Map(saved);
        await confirm();
        assert.deepEqual(saved,expected);
        assert.equal(locks.length,0);
    });
});

test('a delayed API denial after leaving the page keeps the saved copy',async t=>{
    await revokeCachedList(t,403,'Forbidden',async ({confirm,saved,page,original})=>{
        page.abort();
        await confirm();
        assert.deepEqual(saved,original);
    });
});

for(const reopened of [true,false]){
    test('without Web Locks an exclusive cleanup preserves other and reopened entries, reopened='+reopened,async t=>{
        await revokeCachedList(t,403,'Forbidden',async ({confirm,saved,doc,index,original})=>{
            navigator.locks=undefined;
            const transactions=[];
            const read={};
            const opening={result:{
                transaction(store,mode){
                    transactions.push(mode);
                    return {objectStore:()=>({get:()=>read})};
                },
                close(){}
            }};
            await withGlobals({indexedDB:{open:()=>opening}},async ()=>{
                await confirm();
                assert.equal(saved.has(doc),false);
                assert.equal(saved.get(index),original.get(index));
                opening.onsuccess();
                assert.deepEqual(transactions,['readwrite']);
                if(reopened)saved.set(doc,'reopened');
                const current=JSON.parse(saved.get(index));
                current.lists[10]={permission:3};
                saved.set(index,JSON.stringify(current));
                read.onsuccess();
                if(!reopened)delete current.lists[8];
                assert.deepEqual(JSON.parse(saved.get(index)),current);
            });
        });
    });
}

test('a full origin retries the fence after deletion and never writes an unlocked index',async t=>{
    await revokeCachedList(t,404,'NotFound',async ({confirm,saved,original,doc,generation,index})=>{
        navigator.locks=undefined;
        localStorage.setItem=(key,value)=>{
            if(saved.has(doc))throw Error('quota');
            saved.set(key,value);
        };
        await confirm();
        assert.equal(saved.has(doc),false);
        assert.equal(saved.get(generation),'9007199254740994');
        assert.equal(saved.get(index),original.get(index));
    });
});

for (const reason of ['not authorized to subscribe to list','list 8: List not found','signed-in account changed; reload to continue']) {
    test('confirmed list access loss clears a draft immediately on '+reason, async t=>{
        await editingList(t,async ({room,status,reads,message})=>{
            message({Error:{message:reason}});
            assert.equal(room.children.length,0);
            assert.match(status.textContent,/access changed/);
            assert.equal(reads.length,1);
        });
    });
}

test('retainer uploads refresh an empty dashboard and the seller stream picks up the first public listing', async t => {
    const {watchRetainers, FakeWS, sockets, windowTarget, docTarget} = await liveFixture();
    const viewer = '900000000000000101';
    const owner = {SubscribeRetainers:{subscription_id:2, expected_user_id:viewer}};
    const market = {AddSubscribe:{subscription_id:1, msg_type:'Listings', filter:{Items:[8]}}};
    const sellers = {AddSubscribe:{subscription_id:3, msg_type:'Listings',
        filter:{And:[{Retainer:'Hazelnut'},{World:{World:63}}]}}};
    const report = (tracked, price) => makeFakeElement('section', {
        id:'tc-retainer-report', textContent:price || '',
        dataset:{tracked:String(tracked), subscription:price ? JSON.stringify(market) : '',
            sellers:tracked ? JSON.stringify(sellers) : '', pairs:price ? '[[63,8],[73,9]]' : ''}
    });
    const initial = report(false);
    const controls = makeFakeElement('div', {hidden:true});
    const status = makeFakeElement('span');
    const nodes = {
        '#tc-retainer-report':initial, '#tc-retainer-controls':controls,
        '.tc-tools':{dataset:{viewer}}, '.tc-live':{dataset:{report:'/market-beta/retainers/listings/report'}},
        '#tc-live-status':status, '#tc-live-toggle':makeFakeElement('button')
    };
    const page = new AbortController();
    const calls = [];
    let next = initial;
    t.mock.timers.enable({apis:['setTimeout','Date']});
    await withGlobals({
        window:Object.assign(windowTarget,{WebSocket:FakeWS}), WebSocket:FakeWS,
        document:docTarget, navigator:{onLine:true},
        location:new URL('https://ultros.invalid/retainers/listings?sort=value'),
        __liveTestSnapshot:async (...args)=>{
            calls.push(args.slice(0,3));
            return {innerHTML:JSON.stringify([next.dataset,next.textContent]), firstElementChild:next};
        }
    }, async ()=>{
        const message = data=>sockets.at(-1).onmessage({data:JSON.stringify(data)});
        const connect = expected=>{
            const ws = sockets.at(-1);
            ws.onopen();
            assert.deepEqual(ws.sent,expected);
            message({Subscribed:{subscription_id:2}});
            for (const sub of expected.slice(1)) {
                assert.equal(status.textContent,'Connecting…');
                message({Subscribed:{subscription_id:sub.AddSubscribe.subscription_id}});
            }
            assert.equal(status.textContent,'Live');
        };
        const flush = async ()=>{
            t.mock.timers.tick(3000);
            await new Promise(resolve=>setImmediate(resolve));
        };
        watchRetainers({one:sel=>nodes[sel],enhanceCopy(){},signal:page.signal});
        connect([owner]);
        next = report(false);
        await flush();
        assert.deepEqual(calls,[['tc-seller-update','/market-beta/retainers/listings/report?sort=value',viewer]]);
        const empty = next;
        next = report(true,'100');
        message({Stale:{subscription_id:2}});
        message({Stale:{subscription_id:2}});
        await flush();
        assert.equal(calls.length,2);
        assert.equal(empty._replacedWith,next);
        assert.equal(controls.hidden,false);
        assert.equal(sockets[0].readyState,FakeWS.CLOSED);
        connect([owner,market,sellers]);
        // A second upload during resubscription must be picked up without
        // waiting for an unrelated public price change.
        const first = next;
        next = report(true,'90');
        await flush();
        assert.equal(first._replacedWith,next);
        const repriced = next;
        next = report(true);
        message({Stale:{subscription_id:2}});
        await flush();
        assert.equal(repriced._replacedWith,next);
        connect([owner,sellers]);
        await flush(); // Close the gap between the report and subscription.
        const idleCalls = calls.length;
        t.mock.timers.tick(61000);
        await flush();
        assert.equal(calls.length,idleCalls,'an empty shop needs no market polling');
        const listing = subscription_id=>message({SubscriptionEvent:{subscription_id,
            event:{Listings:{Added:{world_id:63,item_id:8}}}}});
        // The seller filter still fits when the item/world filter overflows.
        // No subscription changes between an empty shop and this full report.
        const overflow = report(true);
        overflow.dataset.marketOverflow = 'true';
        overflow.textContent = 'Lowest';
        next = overflow;
        listing(3);
        await flush();
        assert.equal(calls.length,idleCalls+1);
        next = report(true);
        next.dataset.marketOverflow = 'true';
        next.textContent = 'Undercut';
        t.mock.timers.tick(60000);
        await flush();
        assert.equal(calls.length,idleCalls+2,'a rival price change needs no seller event');
        assert.equal(overflow._replacedWith,next);
        const repricedOverflow = next;
        next = report(true,'80');
        const before = calls.length;
        listing(3);
        listing(3);
        await flush();
        assert.equal(calls.length,before+1);
        assert.equal(repricedOverflow._replacedWith,next);
        connect([owner,market,sellers]);
        await flush();
        const after = calls.length;
        const newPair = subscription_id=>message({SubscriptionEvent:{subscription_id,
            event:{Listings:{Added:{world_id:63,item_id:9}}}}});
        newPair(1);
        await flush();
        assert.equal(calls.length,after,'ignore an unrelated world/item combination');
        newPair(3);
        await flush();
        assert.equal(calls.length,after+1,'a seller can list a previously unwatched item');
        t.mock.timers.tick(61000);
        await flush();
        assert.equal(calls.length,after+1,'ordinary rosters do not poll');
        // A roster too large for the seller predicate still has the owner
        // and market streams, plus an occasional authorized report read.
        next = report(true,'80');
        next.dataset.sellers = '';
        message({Stale:{subscription_id:2}});
        await flush();
        connect([owner,market]);
        await flush();
        const oversized = calls.length;
        t.mock.timers.tick(60000);
        await flush();
        assert.equal(calls.length,oversized+1);
        nodes['#tc-live-toggle'].dispatchEvent({type:'click'});
        t.mock.timers.tick(61000);
        await flush();
        assert.equal(calls.length,oversized+1,'pausing also cancels the fallback read');
        nodes['#tc-live-toggle'].dispatchEvent({type:'click'});
        connect([owner,market]);
        message({SubscriptionEvent:{subscription_id:2,event:{Error:{message:'sign in'}}}});
        assert.match(status.textContent,/Account changed/);
        assert.equal(sockets.at(-1).readyState,FakeWS.CLOSED);
        page.abort();
    });
});

test('a seller refresh keeps focus on the same stack when duplicate listings move', async t=>{
    const {watchRetainers, FakeWS, sockets, windowTarget, docTarget} = await liveFixture();
    const scene = ids=>{
        const report = makeFakeElement('section',{id:'tc-retainer-report',dataset:{
            seller:'42',subscription:JSON.stringify({AddSubscribe:{subscription_id:1}})
        }});
        const rows = ids.map(offer=>{
            const row = makeFakeElement('tr',{dataset:{retainer:'42',item:'8',hq:'true',offer}});
            const copy = makeFakeElement('button');
            copy.closest = ()=>row;
            row.append(copy);
            row.querySelectorAll = ()=>[copy];
            return row;
        });
        report.append(...rows);
        report.querySelectorAll = selector=>selector.startsWith('tr[') ? rows : [];
        return report;
    };
    const a = '42:u9007199254740992', b = '42:u9007199254740993';
    const current = scene([a,b]);
    const replacement = scene([b,a]);
    const sold = scene([b]);
    const snapshots = [
        {innerHTML:'reordered',firstElementChild:replacement},
        {innerHTML:'sold',firstElementChild:sold},
    ];
    docTarget.activeElement = current.children[0].children[0];
    const nodes = {
        '#tc-retainer-report':current, '.tc-tools':{dataset:{viewer:'9'}},
        '.tc-live':{dataset:{report:'/market-beta/retainers/42/report'}},
        '#tc-live-status':makeFakeElement('span'), '#tc-live-toggle':makeFakeElement('button'),
    };
    const page = new AbortController();
    t.mock.timers.enable({apis:['setTimeout','Date']});
    await withGlobals({
        window:Object.assign(windowTarget,{WebSocket:FakeWS}), WebSocket:FakeWS,
        document:docTarget, navigator:{onLine:true},
        location:new URL('https://ultros.invalid/retainers/listings/42'),
        __liveTestSnapshot:async ()=>snapshots.shift(),
    },async ()=>{
        watchRetainers({one:sel=>nodes[sel],enhanceCopy(){},signal:page.signal});
        for (const subscription_id of [2,1])
            sockets[0].onmessage({data:JSON.stringify({Subscribed:{subscription_id}})});
        t.mock.timers.tick(3000);
        await new Promise(resolve=>setImmediate(resolve));
        assert.equal(current._replacedWith,replacement);
        assert.equal(replacement.children[1].children[0]._focused,true);
        assert.ok(!replacement.children[0].children[0]._focused);
        docTarget.activeElement = replacement.children[1].children[0];
        sockets[0].onmessage({data:JSON.stringify({SubscriptionEvent:{
            subscription_id:1,event:{Listings:{Removed:{world_id:63,item_id:8}}}
        }})});
        t.mock.timers.tick(3000);
        await new Promise(resolve=>setImmediate(resolve));
        assert.equal(replacement._replacedWith,sold);
        assert.ok(!sold.children[0].children[0]._focused);
        assert.equal(nodes['#tc-live-toggle']._focused,true);
        page.abort();
    });
});

test('an empty roster still shows the account change warning after a rejected subscription', async ()=>{
    const {watchRetainers, FakeWS, sockets, windowTarget, docTarget} = await liveFixture();
    const report = makeFakeElement('section',{dataset:{tracked:'false'}});
    const controls = makeFakeElement('div');
    const status = makeFakeElement('span');
    controls.append(status);
    const nodes = {
        '#tc-retainer-report':report, '#tc-retainer-controls':controls,
        '.tc-tools':{dataset:{viewer:'9'}}, '.tc-live':{dataset:{report:'/market-beta/retainers/listings/report'}},
        '#tc-live-status':status, '#tc-live-toggle':makeFakeElement('button'),
    };
    const page = new AbortController();
    await withGlobals({
        window:Object.assign(windowTarget,{WebSocket:FakeWS}), WebSocket:FakeWS,
        document:docTarget, navigator:{onLine:true},
        location:new URL('https://ultros.invalid/retainers/listings'),
    },async ()=>{
        watchRetainers({one:sel=>nodes[sel],signal:page.signal});
        assert.equal(controls.hidden,true);
        sockets[0].onmessage({data:JSON.stringify({SubscriptionEvent:{
            subscription_id:2,event:{Error:{message:'sign in to receive account updates'}}
        }})});
        assert.match(status.textContent,/Account changed/);
        assert.equal(status.parentElement.hidden,false);
        assert.equal(report.isConnected,false);
        assert.equal(sockets[0].readyState,FakeWS.CLOSED);
        page.abort();
    });
});

test('undercut alerts select a tracked seller, preserve filters and drop stale pagination', async ()=>{
    const {watchRetainers, windowTarget} = await liveFixture();
    const page = new AbortController();
    const location = new URL('https://ultros.invalid/retainers/undercuts?sort=gap&page=4&lang=fr#retainer-42');
    const destinations = [];
    location.replace = url=>destinations.push(url.href);
    const nodes = {
        '#tc-retainer-report':makeFakeElement('section',{dataset:{tracked:'true'}}),
        '#retainer-42':makeFakeElement('a'), '.tc-tools':{dataset:{viewer:'1'}},
        '.tc-live':{dataset:{report:'/market-beta/retainers/undercuts/report'}},
    };
    const follow = ()=>watchRetainers({one:sel=>nodes[sel],signal:page.signal});
    await withGlobals({location,window:windowTarget},async ()=>{
        follow();
        assert.deepEqual(destinations,['https://ultros.invalid/retainers/undercuts?sort=gap&lang=fr&retainer=42']);
        location.hash = '#retainer-99';
        follow();
        for (const hash of ['#retainer-42,body','#retainer-0','#retainer-42?full=1','#retainer-2147483648']) {
            location.hash = hash;
            windowTarget.dispatchEvent({type:'hashchange'});
        }
        assert.equal(destinations.length,1);
        location.hash = '#retainer-42';
        windowTarget.dispatchEvent({type:'hashchange'});
        assert.equal(destinations.length,2);
        page.abort();
        windowTarget.dispatchEvent({type:'hashchange'});
        assert.equal(destinations.length,2);
    });
});

test('workspace-live watchItem caches innerHTML reads and aborts previous chart signal on refresh and page abort', async () => {
    const {watchItem, FakeWS, sockets, windowTarget, docTarget} = await liveFixture();
    const snapshotQueue = [];

    const controls = makeFakeElement('div', { id: 'tc-watch', dataset: { filter: '{"Items":[5057]}', recent: 'true' } });
    const status = makeFakeElement('span', { id: 'tc-live-status' });
    const toggle = makeFakeElement('button', { id: 'tc-live-toggle' });
    const statsEl = makeFakeElement('dl', { className: 'tc-stats' });
    statsEl.innerHTML = '<dd>100</dd>';
    const overview = makeFakeElement('section', { id: 'overview', dataset: { item: '5057', scope: 'Gilgamesh' } });
    const table = makeFakeElement('section', { id: 'listings' });
    const depthEl = makeFakeElement('div', { id: 'tc-market-depth' });
    depthEl.innerHTML = 'depth-1';
    const updatedEl = makeFakeElement('time', { id: 'tc-updated' });
    let currentChart = makeFakeElement('section', { id: 'tc-market-series' });
    currentChart.replaceWith = next => { currentChart = next; };

    const domMap = {
        '#tc-watch': controls,
        '#tc-live-status': status,
        '#tc-live-toggle': toggle,
        '#overview': overview,
        '#listings': table,
        '#tc-updated': updatedEl,
        '#tc-market-depth': depthEl,
    };
    const one = (sel, root) => {
        if (!root || root === docTarget) {
            if (sel === '#tc-market-series') return currentChart;
            if (sel === '#overview .tc-stats:focus-within' || sel === '#tc-real-prices:popover-open' || sel === '#tc-market-series:focus-within') return null;
            return domMap[sel] || null;
        }
        if (root === overview && sel === '.tc-stats') return statsEl;
        if (root === table && (sel === '.tc-scroll' || sel === 'nav.tc-links')) return null;
        if (root._bySelector) return root._bySelector[sel] || null;
        return null;
    };
    const all = () => [];

    const exploreCalls = [];
    const exploreChart = (_one, _all, chartNode, sig) => {
        exploreCalls.push({ chartNode, signal: sig });
    };

    const makeFragment = (bookHtml, chartHtml, reads) => {
        const nextListings = makeFakeElement('section', { id: 'listings' });
        Object.defineProperty(nextListings, 'innerHTML', {
            get() { reads.book += 1; return bookHtml; },
        });
        const nextChart = makeFakeElement('section', { id: 'tc-market-series' });
        Object.defineProperty(nextChart, 'innerHTML', {
            get() { reads.chart += 1; return chartHtml; },
        });
        nextChart.replaceWith = next => { currentChart = next; };
        const nextStats = makeFakeElement('dl', { className: 'tc-stats' });
        nextStats.innerHTML = '<dd>100</dd>';
        const nextSummary = makeFakeElement('section', { id: 'overview', dataset: { item: '5057', scope: 'Gilgamesh' } });
        nextSummary._bySelector = { '.tc-stats': nextStats };
        const nextDepth = makeFakeElement('div', { id: 'tc-market-depth' });
        nextDepth.innerHTML = 'depth-1';
        const nextStamp = makeFakeElement('time', { id: 'tc-updated', textContent: 'now', dataset: { freshness: 'live' } });
        // The stamp is a sentence with a time element inside.
        nextStamp.childNodes = [makeFakeElement('time', { textContent: 'just now' })];
        return {
            _bySelector: {
                '#overview': nextSummary,
                '#listings': nextListings,
                '#tc-market-depth': nextDepth,
                '#tc-market-series': nextChart,
                '#tc-updated': nextStamp,
            },
        };
    };

    // Use immediate timers so watchMarkets's 600ms coalesce fires right away in tests.
    const origSetTimeout = globalThis.setTimeout;
    const origClearTimeout = globalThis.clearTimeout;
    const pendingTimers = new Map();
    let timerId = 1;

    await withGlobals({
        window: Object.assign(windowTarget, {
            WebSocket: FakeWS,
            getSelection: () => null,
        }),
        WebSocket: FakeWS,
        document: docTarget,
        navigator: { onLine: true },
        location: new URL('https://ultros.invalid/item/Gilgamesh/5057'),
        CSS: { supports: () => false },
        __liveTestSnapshot: async () => snapshotQueue.shift(),
        setTimeout: (fn, ms) => {
            const id = timerId++;
            if (ms <= 2500) pendingTimers.set(id, fn);
            return id;
        },
        clearTimeout: id => pendingTimers.delete(id),
    }, async () => {
        const flushTimers = async () => {
            const fns = [...pendingTimers.values()];
            pendingTimers.clear();
            for (const fn of fns) fn();
            await new Promise(r => origSetTimeout(r, 0));
            await new Promise(r => origSetTimeout(r, 0));
        };

        const pageController = new AbortController();
        watchItem({ one, all, exploreChart, remember: () => {}, signal: pageController.signal });
        assert.equal(sockets.length, 1);
        const ws = sockets[0];
        ws.onopen();

        // First live update: both listings and chart change.
        const reads1 = { book: 0, chart: 0 };
        snapshotQueue.push(makeFragment('<tr>1</tr>', '<svg>v1</svg>', reads1));
        ws.onmessage({ data: JSON.stringify({ Subscribed: { subscription_id: 1 } }) });
        ws.onmessage({ data: JSON.stringify({ Subscribed: { subscription_id: 2 } }) });
        await flushTimers();

        assert.equal(reads1.book, 1, 'next.innerHTML should be read once, not twice');
        assert.equal(reads1.chart, 1, 'chart.innerHTML should be read once, not twice');
        assert.equal(updatedEl.children[0].textContent, 'just now', 'the age of the prices follows the new snapshot');
        assert.equal(exploreCalls.length, 1);
        const firstSignal = exploreCalls[0].signal;
        assert.ok(firstSignal instanceof AbortSignal, 'exploreChart must receive an AbortSignal');
        assert.equal(firstSignal.aborted, false);

        // Second live update with new chart HTML: first chart's signal MUST be aborted before replacing!
        const reads2 = { book: 0, chart: 0 };
        snapshotQueue.push(makeFragment('<tr>2</tr>', '<svg>v2</svg>', reads2));
        ws.onmessage({ data: JSON.stringify({ SubscriptionEvent: { subscription_id: 2, event: { Sales: {} } } }) });
        await flushTimers();

        assert.equal(reads2.book, 1);
        assert.equal(reads2.chart, 1);
        assert.equal(firstSignal.aborted, true, 'previous chart AbortSignal must abort on chart replacement');
        assert.equal(exploreCalls.length, 2);
        const secondSignal = exploreCalls[1].signal;
        assert.ok(secondSignal instanceof AbortSignal);
        assert.notEqual(secondSignal, firstSignal);
        assert.equal(secondSignal.aborted, false);

        // Third live update with identical chart HTML: keep existing chart + signal alive.
        const reads3 = { book: 0, chart: 0 };
        snapshotQueue.push(makeFragment('<tr>3</tr>', '<svg>v2</svg>', reads3));
        ws.onmessage({ data: JSON.stringify({ SubscriptionEvent: { subscription_id: 2, event: { Sales: {} } } }) });
        await flushTimers();

        assert.equal(exploreCalls.length, 2, 'unchanged chart must not re-run exploreChart');
        assert.equal(secondSignal.aborted, false);

        // Page navigation abort must also abort the latest live chart's signal.
        pageController.abort();
        assert.equal(secondSignal.aborted, true, 'page abort must abort active live chart signal');
        origClearTimeout(0);
    });
});

test('workspace.js appearance avoids getComputedStyle on unchanged boot, preserves an explicit link policy, and lazily builds mobile nav', async () => {
    const css = readStatic('workspace-foundation.css');
    const wsSource = readStatic('workspace.js');

    // Verify THEME_BG matches every palette's --palette-page-dark and --palette-page-light in CSS.
    const cssPalettes = [...css.matchAll(/\[data-palette=([a-z-]+)\][^{]*\{[^}]*--palette-page-dark:\s*(#[0-9a-f]+);\s*--palette-page-light:\s*(#[0-9a-f]+);/g)];
    assert.ok(cssPalettes.length >= 12, 'Expected at least 12 palettes in workspace-foundation.css');
    for (const [, name, dark, light] of cssPalettes) {
        assert.ok(wsSource.includes(dark) && wsSource.includes(light), `THEME_BG must include ${name} colors ${dark}/${light}`);
    }

    let computedStyleCalls = 0;
    let rafCalls = 0;
    let datasetWrites = 0;
    const rawDataset = { theme: 'dark', palette: 'ultros' };
    const trackedDataset = new Proxy(rawDataset, {
        set(target, prop, value) {
            datasetWrites += 1;
            target[prop] = value;
            return true;
        },
    });

    const find = makeFakeElement('input', { id: 'tc-find' });
    find.form = makeFakeElement('form');
    const runtimeLink = makeFakeElement('link', { id: 'tc-runtime' });
    const page = makeFakeElement('div', { id: 'tc-page' });
    const tools = makeFakeElement('div', { className: 'tc-tools', dataset: { viewer: '812741005137620000' } });
    const dock = makeFakeElement('details', { className: 'tc-dock', open: false });
    const appearanceMenu = makeFakeElement('details', { id: 'tc-appearance', hidden: true });
    const modeSelect = makeFakeElement('select', { id: 'tc-theme-mode', value: 'dark' });
    const paletteSelect = makeFakeElement('select', { id: 'tc-theme-palette', value: 'ultros' });
    const themeMeta = { content: '#100c19' };

    const brandLink = makeFakeElement('a', { dataset: { topcoatLink: 'never' } });
    const mobileItemsLink = makeFakeElement('a', { dataset: { topcoatLink: 'never' } });
    const mobileMenuBtn = makeFakeElement('button');
    const shell = makeFakeElement('div', { className: 'app-shell' });
    const aside = makeFakeElement('aside', { className: 'side-nav' });
    const mainEl = makeFakeElement('main');
    shell.append(aside, mainEl);
    const createdTags = [];

    const docTarget = makeFakeElement('document');
    docTarget.readyState = 'complete';
    docTarget.cookie = 'theme_mode=dark; theme_palette=ultros';
    docTarget.documentElement = { dataset: trackedDataset };
    docTarget.createElement = tag => {
        createdTags.push(tag);
        return makeFakeElement(tag);
    };
    docTarget.querySelector = sel => {
        const map = {
            '#tc-find': find,
            '#tc-runtime': runtimeLink,
            '#tc-page': page,
            '.tc-tools': tools,
            '.tc-dock': dock,
            '#tc-appearance': appearanceMenu,
            '#tc-theme-mode': modeSelect,
            '#tc-theme-palette': paletteSelect,
            'meta[name="theme-color"]': themeMeta,
            '.app-shell': shell,
            '.side-nav': aside,
            '.mobile-bar button': mobileMenuBtn,
            'main': mainEl,
        };
        return map[sel] || null;
    };
    docTarget.querySelectorAll = sel => {
        if (sel === '.side-nav-brand-link, .mobile-bar a:is([href="/items"],[href^="/items?lang="])') return [brandLink, mobileItemsLink];
        return [];
    };
    shell.querySelector = sel => (sel === '.side-nav' ? aside : sel === 'main' ? mainEl : null);
    aside.querySelector = () => null;
    find.form.querySelector = () => null;

    const mql = () => ({ matches: true, addEventListener: () => {} });
    const windowTarget = makeFakeElement('window');

    await withGlobals({
        window: windowTarget,
        document: docTarget,
        location: new URL('https://ultros.invalid/items'),
        navigator: {},
        localStorage: { getItem: () => null, setItem: () => {} },
        matchMedia: mql,
        getComputedStyle: () => {
            computedStyleCalls += 1;
            return { getPropertyValue: () => '#100c19' };
        },
        requestAnimationFrame: () => { rafCalls += 1; return 1; },
        cancelAnimationFrame: () => {},
        addEventListener: windowTarget.addEventListener.bind(windowTarget),
        removeEventListener: windowTarget.removeEventListener.bind(windowTarget),
    }, async () => {
        await import(asDataUrl(wsSource, 'workspace-boot-signed-in'));
        // Allow #tc-runtime import fallback to settle and invoke enhance().
        await new Promise(r => setTimeout(r, 20));

        assert.equal(appearanceMenu.hidden, false, '#tc-appearance must be revealed so enhancedAt fires');
        assert.equal(computedStyleCalls, 0, 'appearance() must not call getComputedStyle on unchanged boot');
        assert.equal(rafCalls, 0, 'appearance() must not schedule rAF when palette is in THEME_BG');
        assert.equal(datasetWrites, 0, 'appearance() must not rewrite unchanged dataset.theme/palette');
        assert.equal(brandLink.dataset.topcoatLink, 'never', 'an explicit policy on the brand link must stay');
        assert.equal(mobileItemsLink.dataset.topcoatLink, 'never', 'an explicit policy on the mobile items link must stay');

        // Mobile nav dialog must NOT be created eagerly on boot.
        assert.equal(createdTags.includes('dialog'), false, 'tc-mobile-nav dialog must not be created eagerly');
        assert.equal(mobileMenuBtn.getAttribute('aria-controls'), 'tc-mobile-nav');
        assert.equal(mobileMenuBtn.getAttribute('aria-haspopup'), 'dialog');

        // First tap lazily creates and opens the drawer.
        mobileMenuBtn.dispatchEvent({ type: 'click', target: mobileMenuBtn, currentTarget: mobileMenuBtn });
        assert.equal(createdTags.filter(t => t === 'dialog').length, 1, 'first click lazily creates tc-mobile-nav dialog');
        const drawer = shell.children.find(c => c.id === 'tc-mobile-nav');
        assert.ok(drawer, 'drawer appended to .app-shell on first tap');
        assert.equal(drawer._showModalCalls, 1);

        // User theme change updates dataset and meta[name="theme-color"] from THEME_BG without getComputedStyle.
        modeSelect.value = 'light';
        paletteSelect.value = 'limsa';
        appearanceMenu.dispatchEvent({ type: 'change', target: paletteSelect, currentTarget: appearanceMenu });
        assert.equal(rawDataset.theme, 'light');
        assert.equal(rawDataset.palette, 'limsa');
        assert.equal(themeMeta.content, '#f3f9fa');
        assert.equal(computedStyleCalls, 0, 'known palette switches must not force getComputedStyle');

        // Unknown palette falls back to rAF + getComputedStyle on user change (never sync).
        paletteSelect.value = 'future-palette';
        appearanceMenu.dispatchEvent({ type: 'change', target: paletteSelect, currentTarget: appearanceMenu });
        assert.equal(computedStyleCalls, 0, 'unknown palette fallback must defer getComputedStyle to rAF');
        assert.equal(rafCalls, 1, 'unknown palette change schedules rAF fallback');
    });
});

test('workspace.js sets intent on fallback shell links and never overwrites an explicit policy', async () => {
    const wsSource = readStatic('workspace.js');
    const find = makeFakeElement('input', { id: 'tc-find' });
    find.form = makeFakeElement('form');
    const runtimeLink = makeFakeElement('link', { id: 'tc-runtime' });
    const page = makeFakeElement('div', { id: 'tc-page' });
    const tools = makeFakeElement('div', { className: 'tc-tools', dataset: { viewer: '' } });
    const dock = makeFakeElement('details', { className: 'tc-dock', open: false });
    const brandLink = makeFakeElement('a', { dataset: {} });
    const mobileItemsLink = makeFakeElement('a', { dataset: {} });
    const shell = makeFakeElement('div', { className: 'app-shell' });
    const aside = makeFakeElement('aside', { className: 'side-nav' });
    shell.append(aside);
    shell.querySelector = sel => (sel === '.side-nav' ? aside : null);
    aside.querySelector = () => null;
    find.form.querySelector = () => null;

    const docTarget = makeFakeElement('document');
    docTarget.readyState = 'complete';
    docTarget.cookie = '';
    docTarget.documentElement = { dataset: { theme: 'dark', palette: 'ultros' } };
    docTarget.querySelector = sel => ({
        '#tc-find': find,
        '#tc-runtime': runtimeLink,
        '#tc-page': page,
        '.tc-tools': tools,
        '.tc-dock': dock,
        '.app-shell': shell,
        '.side-nav': aside,
    }[sel] || null);
    docTarget.querySelectorAll = sel =>
        sel === '.side-nav-brand-link, .mobile-bar a:is([href="/items"],[href^="/items?lang="])' ? [brandLink, mobileItemsLink] : [];

    const windowTarget = makeFakeElement('window');
    await withGlobals({
        window: windowTarget,
        document: docTarget,
        location: new URL('https://ultros.invalid/items'),
        navigator: {},
        localStorage: { getItem: () => null, setItem: () => {} },
        matchMedia: () => ({ matches: true, addEventListener: () => {} }),
        addEventListener: windowTarget.addEventListener.bind(windowTarget),
        removeEventListener: windowTarget.removeEventListener.bind(windowTarget),
    }, async () => {
        await import(asDataUrl(wsSource, 'workspace-boot-signed-out'));
        await new Promise(r => setTimeout(r, 20));
        assert.equal(brandLink.dataset.topcoatLink, 'intent');
        assert.equal(mobileItemsLink.dataset.topcoatLink, 'intent');
    });
});

test('workspace-inbox keeps signed-in WS and unread count across Topcoat soft-nav re-enhancement', async () => {
    const sockets = [];
    class FakeWS {
        static OPEN = 1;
        static CLOSED = 3;
        constructor(url) {
            this.url = String(url);
            this.readyState = FakeWS.OPEN;
            this.sent = [];
            this.closed = false;
            sockets.push(this);
            queueMicrotask(() => this.onopen?.());
        }
        send(data) { this.sent.push(JSON.parse(data)); }
        close() { this.closed = true; this.readyState = FakeWS.CLOSED; }
    }

    const windowTarget = makeFakeElement('window');
    const docTarget = makeFakeElement('document');
    docTarget.hidden = false;

    let countCalls = 0;
    let nextResponse = [3, true];
    const state = async () => ({
        notificationCount: async viewer => {
            countCalls += 1;
            return nextResponse.map ? [...nextResponse] : nextResponse;
        },
    });

    const { notifications } = await import(asDataUrl(readStatic('workspace-inbox.js'), 'workspace-inbox-test'));

    await withGlobals({
        window: windowTarget,
        WebSocket: FakeWS,
        document: docTarget,
        navigator: { onLine: true },
        location: new URL('https://ultros.invalid/items'),
        addEventListener: windowTarget.addEventListener.bind(windowTarget),
        removeEventListener: windowTarget.removeEventListener.bind(windowTarget),
    }, async () => {
        const badges1 = [makeFakeElement('span', { dataset: { badge: 'true' } })];
        const nav1 = new AbortController();
        const makeCtx = (viewer, badges, signal, alertsPage = null) => ({
            one: sel => (sel === '#tc-alerts' ? alertsPage : sel === '#tc-alert-message' ? alertsPage?._msg : null),
            all: sel => (sel === '[data-badge]' ? badges : []),
            el: (tag, text, cls) => makeFakeElement(tag, { textContent: text, className: cls }),
            link: (href, text) => makeFakeElement('a', { textContent: text, attrs: { href } }),
            viewer,
            read: () => [],
            revision: '?v=test',
            state,
            signal,
        });

        // Initial page load for signed-in viewer '42'.
        notifications(makeCtx('42', badges1, nav1.signal));
        await new Promise(r => setTimeout(r, 15));

        assert.equal(countCalls, 1, 'initial load calls notificationCount once');
        assert.equal(sockets.length, 1, 'initial load opens one inbox WebSocket');
        assert.equal(sockets[0].closed, false);
        assert.deepEqual(sockets[0].sent[0], {
            SubscribeNotifications: { subscription_id: 1, expected_user_id: '42' },
        });
        assert.equal(badges1[0].textContent, '3');
        assert.equal(badges1[0].getAttribute('aria-label'), '3 unread notifications');

        // Soft navigation: old page signal aborts, DOM morphs fresh empty badges, notifications() re-runs.
        nav1.abort();
        assert.equal(sockets[0].closed, false, 'soft-nav page abort must NOT close live inbox WebSocket');

        const badges2 = [
            makeFakeElement('span', { dataset: { badge: 'true' } }),
            makeFakeElement('span', { dataset: { badge: 'true' } }),
        ];
        const nav2 = new AbortController();
        notifications(makeCtx('42', badges2, nav2.signal));
        await new Promise(r => setTimeout(r, 15));

        assert.equal(countCalls, 1, 'soft-nav must NOT re-POST /market-beta/notification-count');
        assert.equal(sockets.length, 1, 'soft-nav must NOT open a second WebSocket');
        assert.equal(sockets[0].closed, false);
        assert.equal(badges2[0].textContent, '3', 'newly morphed badge must be repainted from cached unread count');
        assert.equal(badges2[1].textContent, '3');
        assert.equal(badges2[0].getAttribute('aria-label'), '3 unread notifications');

        // BFCache pagehide suspends socket; pageshow wakes and restores it.
        windowTarget.dispatchEvent({ type: 'pagehide', persisted: true });
        assert.equal(sockets[0].closed, true, 'persisted pagehide must suspend WS');
        windowTarget.dispatchEvent({ type: 'pageshow', persisted: true });
        await new Promise(r => setTimeout(r, 15));
        assert.equal(sockets.length, 2, 'pageshow must reconnect suspended WS');

        // Viewer change tears down previous viewer's socket and starts fresh.
        const badges3 = [makeFakeElement('span', { dataset: { badge: 'true' } })];
        nextResponse = [1, true];
        const nav3 = new AbortController();
        notifications(makeCtx('99', badges3, nav3.signal));
        await new Promise(r => setTimeout(r, 15));
        assert.equal(sockets[1].closed, true, 'viewer change must close prior viewer WS');
        assert.equal(sockets.length, 3);
        assert.equal(badges3[0].textContent, '1');

        // count === 'changed' tears down WS and resets badge; same-viewer soft-nav stays stopped.
        nextResponse = ['changed', false];
        docTarget.dispatchEvent({ type: 'visibilitychange' });
        await new Promise(r => setTimeout(r, 15));
        assert.equal(sockets[2].closed, true, "count === 'changed' must close WS");
        assert.equal(badges3[0].textContent, '');
        assert.equal(badges3[0].hasAttribute('aria-label'), false);
        const callsAfterChanged = countCalls;
        notifications(makeCtx('99', badges3, new AbortController().signal));
        await new Promise(r => setTimeout(r, 15));
        assert.equal(countCalls, callsAfterChanged, "stopped session after 'changed' must not re-POST on soft-nav");
        assert.equal(sockets.length, 3);

        // Non-persisted pagehide tears down active session.
        nextResponse = [2, true];
        notifications(makeCtx('100', [makeFakeElement('span', { dataset: { badge: 'true' } })], new AbortController().signal));
        await new Promise(r => setTimeout(r, 15));
        assert.equal(sockets.length, 4);
        assert.equal(sockets[3].closed, false);
        windowTarget.dispatchEvent({ type: 'pagehide', persisted: false });
        assert.equal(sockets[3].closed, true, 'non-persisted pagehide must tear down WS');
    });
});

test('workspace-tables avoids rule.checkVisibility forced reflows during setupTables', async () => {
    const { setupTables } = await import(asDataUrl(readStatic('workspace-tables.js'), 'workspace-tables-test'));
    let checkVisibilityCalls = 0;

    const drawer = makeFakeElement('details', { id: 'tc-column-filters', open: false });
    const rule = makeFakeElement('form', { id: 'tc-add-rule' });
    rule.closest = sel => (sel === 'details' ? drawer : null);
    rule.checkVisibility = () => { checkVisibilityCalls += 1; return false; };

    const density = makeFakeElement('input', { id: 'tc-dense', checked: false });
    const title = makeFakeElement('div', { className: 'tc-title' });
    const root = makeFakeElement('section', { id: 'tc-analysis' });
    root.querySelector = sel => (sel === '.tc-title' ? title : null);
    title.querySelector = () => null;

    const one = (sel, scope) => {
        if (scope === root && sel === '.tc-title') return title;
        if (scope === title) return null;
        if (sel === '#tc-analysis, #tc-explorer, #tc-exchange') return root;
        if (sel === '#tc-add-rule') return rule;
        if (sel === '#tc-dense') return density;
        return null;
    };

    await withGlobals({
        location: new URL('https://ultros.invalid/flip-finder/Gilgamesh'),
        document: new EventTarget(),
        CSS: { supports: () => true },
        matchMedia: () => ({ matches: true }),
    }, () => {
        const controller = new AbortController();
        setupTables({
            one,
            all: () => [],
            el: (t, text, cls) => makeFakeElement(t, { textContent: text, className: cls }),
            link: () => makeFakeElement('a'),
            revision: '?v=test',
            read: () => true,
            storageSet: () => {},
            state: async () => ({}),
            dialogControl: async () => ({}),
            signal: controller.signal,
        });
        assert.equal(checkVisibilityCalls, 0, 'setupTables must not call rule.checkVisibility()');
        assert.equal(density.checked, true);
        assert.equal(drawer.listenerCount('toggle'), 1, 'closed #tc-column-filters should defer filter loading until toggle');
        controller.abort();
    });

    // Closed #tc-research on desktop (>= 881px with ::details-content) enhances immediately without checkVisibility.
    const researchDrawer = makeFakeElement('details', { id: 'tc-research', open: false });
    const researchRule = makeFakeElement('form', { id: 'tc-add-rule' });
    researchRule.closest = sel => (sel === 'details' ? researchDrawer : null);
    researchRule.checkVisibility = () => { checkVisibilityCalls += 1; return true; };
    let stateCalls = 0;

    await withGlobals({
        location: new URL('https://ultros.invalid/items'),
        document: new EventTarget(),
        CSS: { supports: () => true },
        matchMedia: () => ({ matches: true }),
    }, () => {
        const controller = new AbortController();
        setupTables({
            one: sel => (sel === '#tc-add-rule' ? researchRule : null),
            all: () => [],
            el: (t, text, cls) => makeFakeElement(t, { textContent: text, className: cls }),
            link: () => makeFakeElement('a'),
            revision: '?v=test',
            read: () => false,
            storageSet: () => {},
            state: async () => { stateCalls += 1; return {}; },
            dialogControl: async () => ({}),
            signal: controller.signal,
        });
        assert.equal(checkVisibilityCalls, 0, 'closed #tc-research must not call rule.checkVisibility()');
        assert.equal(researchDrawer.listenerCount('toggle'), 0, 'desktop #tc-research should enhance eagerly without waiting for toggle');
        assert.equal(stateCalls, 1, 'desktop #tc-research mounts filter panel immediately');
        controller.abort();
    });
});

test('workspace-resize avoids getBoundingClientRect after style writes on drag/keyboard preview', async () => {
    const { resize } = await import(asDataUrl(readStatic('workspace-resize.js'), 'workspace-resize-test'));

    let styleWriteCount = 0;
    let rectReadsAfterWrite = 0;
    let wroteSinceLastRead = false;

    const field = makeFakeElement('input', { id: 'tc-size-item', value: '320' });
    const header = makeFakeElement('th', { dataset: { widthKey: 'item', rankLabel: 'Item' } });
    header._onStyleWrite = () => { styleWriteCount += 1; wroteSinceLastRead = true; };
    header.getBoundingClientRect = () => {
        if (wroteSinceLastRead) rectReadsAfterWrite += 1;
        return { width: 320 };
    };

    const form = makeFakeElement('form', { id: 'tc-columns' });
    form.hidePopover = () => {};
    form.requestSubmit = () => {};
    const wrap = makeFakeElement('div', { id: 'tc-table-page' });
    wrap._onStyleWrite = () => { styleWriteCount += 1; wroteSinceLastRead = true; };
    const density = makeFakeElement('input', { id: 'tc-dense', checked: true });
    const page = makeFakeElement('div', { id: 'tc-page' });
    const docTarget = makeFakeElement('document');
    docTarget.documentElement = makeFakeElement('html');
    const windowTarget = makeFakeElement('window');

    const rafQueue = [];

    await withGlobals({
        window: windowTarget,
        document: docTarget,
        innerWidth: 320,
        innerHeight: 844,
        matchMedia: () => ({ matches: false, addEventListener: () => {} }),
        getComputedStyle: () => ({ position: 'sticky', fontSize: '16px' }),
        MutationObserver: class { observe() {} disconnect() {} },
        requestAnimationFrame: fn => { rafQueue.push(fn); return rafQueue.length; },
        cancelAnimationFrame: () => {},
        Event: class { constructor(type) { this.type = type; } },
    }, () => {
        let popover;
        resize(form, wrap, {
            one: sel => (sel === '#tc-dense' ? density : sel === '#tc-page' ? page :
                sel === ':popover-open, dialog[open]' ? popover : null),
            all: (sel, scope) => {
                if (scope === form && sel === '.tc-size-field') return [field];
                if (scope === wrap && sel === 'thead th[data-width-key]') return [header];
                return [];
            },
            el: (t, text, cls) => makeFakeElement(t, { textContent: text, className: cls }),
        });

        const grip = header.children.find(c => c.className.includes('tc-size-grip'));
        assert.ok(grip);
        assert.equal(rectReadsAfterWrite, 0, 'initial setup must not read getBoundingClientRect after style writes');

        // Keyboard End on pinned item column at 320px viewport (cap = max(160, 137.6) = 160px).
        grip.onkeydown({ key: 'End', shiftKey: false, preventDefault() {} });
        assert.equal(header.style.minWidth, '800px');
        assert.equal(rectReadsAfterWrite, 0, 'keyboard preview must not force sync reflow');
        assert.equal(grip.getAttribute('aria-valuetext'), '800 pixels · 160 pixels here');

        // Pointer drag rAF frames must not call getBoundingClientRect after style writes.
        grip.setPointerCapture = () => {};
        grip.hasPointerCapture = () => false;
        wroteSinceLastRead = false;
        grip.onpointerdown({ button: 0, isPrimary: true, pointerId: 1, clientX: 100, preventDefault() {} });
        const hold = {type:'contextmenu', pointerType:'touch', preventDefault() { this.defaultPrevented = true; }};
        grip.oncontextmenu?.(hold);
        assert.ok(hold.defaultPrevented, 'a native long-press menu on the grip must not interrupt the drag');
        grip.onpointermove({ type: 'pointermove', pointerId: 1, clientX: 140 });
        const dragRaf = rafQueue.pop();
        dragRaf();
        assert.equal(rectReadsAfterWrite, 0, 'drag rAF preview must not read getBoundingClientRect after style writes');
        assert.ok(styleWriteCount > 0);

        const escape = {type:'keydown', key:'Escape', preventDefault() { this.defaultPrevented = true; }};
        popover = makeFakeElement('div', {id:'tc-column-menu'});
        docTarget.dispatchEvent(escape);
        assert.ok(!escape.defaultPrevented, 'the first Escape must reach the native popover');
        assert.ok(grip.isConnected && wrap.classList.contains('tc-resizing'));
        popover = null;
        docTarget.dispatchEvent(escape);
        assert.ok(escape.defaultPrevented && !grip.isConnected, 'a second Escape cancels the resize');
    });
});

test('sparkline hover follows real observations without reading layout on each move', async () => {
    const { enableTooltips } = await import(asDataUrl(readStatic('workspace-tooltip.js'), 'sparkline-test'));
    const root = makeFakeElement('main');
    const doc = makeFakeElement('document');
    const shell = makeFakeElement('div');
    doc.getElementById = () => null;
    doc.querySelector = () => shell;
    doc.createElement = tag => makeFakeElement(tag);
    const svg = makeFakeElement('svg', { dataset: { spark: '0,1250,0,800,0', daily: 'true' } });
    const link = makeFakeElement('a');
    link.querySelector = () => svg;
    const points = [{ x: 0, y: 2 }, { x: 120, y: 26 }];
    svg.querySelector = () => ({ points });
    let reads = 0;
    svg.getScreenCTM = () => {
        reads++;
        return { a: .5, d: .5, e: 100, f: 80 };
    };
    svg.getBoundingClientRect = () => ({ top: 78, bottom: 95 });
    const window = makeFakeElement('window');
    await withGlobals({ window, document: doc, innerHeight: 600, getComputedStyle: () => ({ color: 'green' }) }, () => {
        const controller = new AbortController();
        enableTooltips(root, controller.signal, link, 101);
        const [card, dot] = shell.children;
        assert.ok(card.hidden);
        assert.equal(dot.children[0].textContent, '1,250 gil · 3d ago');
        assert.equal(dot.style.getPropertyValue('--spark-x'), '100px');
        assert.equal(dot.style.top, '81px');
        root.dispatchEvent({ type: 'pointermove', pointerType: 'mouse', clientX: 134 });
        assert.equal(dot.children[0].textContent, '800 gil · 1d ago');
        assert.equal(dot.style.getPropertyValue('--spark-x'), '160px');
        assert.equal(dot.style.top, '93px');
        assert.equal(reads, 1);
        window.dispatchEvent({ type: 'scroll' });
        assert.ok(dot._removed);

        // A newly rendered Trends row has a segmented path, including an isolated point.
        svg.dataset = { spark: '50,100,0,0,75' };
        svg.querySelector = sel => sel === 'path' ? { getAttribute: () => 'M2 22h0L6 2M18 12h0' } : null;
        svg.closest = () => svg;
        root.dispatchEvent({ type: 'pointerover', pointerType: 'mouse', target: svg, clientX: 104 });
        const hourly = shell.children.at(-1);
        assert.equal(hourly.children[0].textContent, '100 gil · 3h ago');
        root.dispatchEvent({ type: 'pointermove', pointerType: 'mouse', clientX: 109 });
        assert.equal(hourly.children[0].textContent, '75 gil · now');
        controller.abort();
        assert.ok(hourly._removed);
    });
});

test('workspace-tooltip reads anchor.getBoundingClientRect before mutating card DOM', async () => {
    const { enableTooltips } = await import(asDataUrl(readStatic('workspace-tooltip.js'), 'workspace-tooltip-test'));
    const events = [];

    const card = makeFakeElement('div', { id: 'tc-item-tooltip', hidden: true });
    let hiddenVal = true;
    Object.defineProperty(card, 'hidden', {
        get() { return hiddenVal; },
        set(v) { hiddenVal = Boolean(v); if (!hiddenVal) events.push('card.show'); },
    });
    card._onDomWrite = op => { if (op === 'replaceChildren') events.push('card.render'); };
    Object.defineProperty(card, 'offsetWidth', { get() { events.push('card.offsetWidth'); return 280; } });
    Object.defineProperty(card, 'offsetHeight', { get() { events.push('card.offsetHeight'); return 140; } });

    const anchor = makeFakeElement('a');
    anchor.href = 'https://ultros.invalid/item/Gilgamesh/5057';
    anchor.getBoundingClientRect = () => {
        events.push('anchor.getBoundingClientRect');
        return { left: 40, top: 80, bottom: 100, right: 160 };
    };

    const root = makeFakeElement('div', { id: 'tc-page' });
    const docTarget = makeFakeElement('document');
    docTarget.getElementById = id => (id === 'tc-item-tooltip' ? card : null);
    docTarget.querySelector = () => null;
    docTarget.createElement = tag => makeFakeElement(tag);
    const windowTarget = makeFakeElement('window');
    const rafQueue = [];

    await withGlobals({
        window: windowTarget,
        document: docTarget,
        location: new URL('https://ultros.invalid/items'),
        innerWidth: 1280,
        innerHeight: 800,
        fetch: async () => ({
            ok: true,
            json: async () => ({
                id: 5057, name: 'Iron Ingot', category: 'Metal', ilvl: 16,
                equip_level: 1, craftable: true, can_be_hq: true,
                nq: { price: 500, world: 'Gilgamesh' }, hq: { price: 800, world: 'Gilgamesh' },
            }),
        }),
        setTimeout: fn => { queueMicrotask(fn); return 1; },
        clearTimeout: () => {},
        requestAnimationFrame: fn => { rafQueue.push(fn); return 1; },
        cancelAnimationFrame: () => {},
    }, async () => {
        const controller = new AbortController();
        enableTooltips(root, controller.signal, anchor);
        await new Promise(r => setImmediate(r));
        await new Promise(r => setImmediate(r));

        assert.deepEqual(
            events,
            ['anchor.getBoundingClientRect', 'card.render', 'card.show'],
            'must read anchor geometry before renderCard/card.hidden=false and defer card.offsetWidth/Height to rAF'
        );
        assert.equal(card.style.left, '40px');
        assert.equal(card.style.top, '108px');
        assert.equal(rafQueue.length, 1);

        // Next animation frame refines dimensions after browser layout has already run.
        rafQueue.shift()();
        assert.ok(events.includes('card.offsetWidth') && events.includes('card.offsetHeight'));
        controller.abort();
    });
});

test('market defaults refresh the viewer and roster after Back and each ordinary reopen', async () => {
    const window = makeFakeElement('window');
    window.HTMLDialogElement = class { showModal() {} };
    const document = makeFakeElement('document');
    document.readyState = 'loading';
    const slot = makeFakeElement('template'), button = makeFakeElement('a');
    const picker = makeFakeElement('dialog');
    document.querySelector = selector => ({'#tc-defaults':slot, '.tc-world':button, '#tc-place-dialog':picker})[selector];
    const panels = [];
    let roster = [];
    document.mountDefaults = signal => {
        const dialog = makeFakeElement('dialog', { textContent: roster.join(' ') });
        panels.push({dialog, signal});
        return dialog;
    };
    const runtime = asDataUrl('export function instantiate(slot, values, signal) { return document.mountDefaults(signal); }');
    const source = readStatic('workspace.js')
        .replace("'./workspace-runtime.js' + revision", JSON.stringify(runtime));
    await withGlobals({
        document, window, MutationObserver: class { observe() {} disconnect() {} },
    }, async () => {
        const { worldSettings } = await import(asDataUrl(source + '\nexport {worldSettings};'));
        const controller = new AbortController();
        worldSettings(controller.signal);
        const open = async () => {
            button.dispatchEvent({ type: 'click', preventDefault() {} });
            await new Promise(resolve => setImmediate(resolve));
        };
        await open();
        const first = panels[0];
        picker.showModal();
        window.dispatchEvent({type:'pagehide', persisted:true});
        assert.equal(picker.open, false, 'the picker must not point at a detached form');
        assert.equal(first.signal.aborted, true, 'discard pending private responses');
        assert.equal(first.dialog._replacedWith, slot, 'retain only the inert template');
        roster = ['Ada Test · Gilgamesh'];
        window.dispatchEvent({type:'pageshow', persisted:true});
        await open();
        assert.equal(panels.length, 2);
        const restored = panels[1];
        assert.match(restored.dialog.textContent, /Ada Test/);
        restored.dialog.close();
        assert.equal(restored.signal.aborted, true);
        assert.equal(restored.dialog._replacedWith, slot);
        roster = []; // The character was unlinked in another tab.
        await open();
        assert.equal(panels.length, 3, 'recheck the current account on ordinary reopen');
        assert.equal(panels[2].dialog.textContent, '');
        // Browsers queue close after focus has returned to the trigger.
        const closing = panels[2];
        closing.dialog.open = false;
        await open();
        closing.dialog.dispatchEvent({ type: 'close' });
        assert.equal(closing.signal.aborted, true);
        assert.equal(panels[3].dialog.open, true);
        assert.equal(panels[3].signal.aborted, false);
        assert.equal(window.listenerCount('pagehide'), 1);
        controller.abort();
        assert.equal(panels[3].signal.aborted, true);
    });
});

test('a late market picker keeps keyboard focus on a character shortcut', async () => {
    const document = makeFakeElement('document');
    document.readyState = 'loading';
    const source = readStatic('workspace.js')
        .replace("'./workspace-locations.js' + revision", JSON.stringify(asDataUrl('export function locations() {}')));
    let inserted;
    await withGlobals({
        document, window: makeFakeElement('window'),
        MutationObserver: class { constructor(fn) { inserted = fn; } observe() {} disconnect() {} },
    }, async () => {
        const { bindDefaults } = await import(asDataUrl(source + '\nexport {bindDefaults};'));
        const close = makeFakeElement('button'), shortcut = makeFakeElement('button');
        const home = { focus() { document.activeElement = home; } };
        const dialog = makeFakeElement('dialog', { open:true });
        dialog.querySelector = selector => selector === '#tc-world-form' ? {} :
            selector === '.tc-place,select' ? home : close;
        for (const tabbed of [false, true]) {
            const controller = new AbortController();
            document.activeElement = close;
            bindDefaults(dialog, controller.signal);
            const loading = inserted();
            if (tabbed) document.activeElement = shortcut;
            await loading;
            assert.equal(document.activeElement, tabbed ? shortcut : home);
            controller.abort();
        }
    });
});

test('character shortcuts change only the saved home world and keep the current route', async () => {
    const document = makeFakeElement('document');
    document.readyState = 'loading';
    const writes = [];
    Object.defineProperty(document, 'cookie', { set: value => writes.push(value) });
    const location = new URL('https://ultros.invalid/item/Cactuar/5057?quality=hq');
    const runtime = asDataUrl('export function visit(href) { document.visits.push(href); }');
    const source = readStatic('workspace.js')
        .replace("'./workspace-runtime.js' + revision", JSON.stringify(runtime));
    document.visits = [];
    await withGlobals({
        document, location, window: makeFakeElement('window'),
        MutationObserver: class { observe() {} disconnect() {} },
    }, async () => {
        const { bindDefaults } = await import(asDataUrl(source + '\nexport {bindDefaults};'));
        const controller = new AbortController();
        const dialog = makeFakeElement('dialog');
        const home = makeFakeElement('select', { dataset: { value: 'Gilgamesh' } });
        const zone = makeFakeElement('select', { dataset: { value: 'Aether' } });
        const form = { id: 'tc-world-form', elements: { home, zone }, reset() {} };
        dialog.querySelector = selector => selector === '#tc-world-form' ? form : null;
        bindDefaults(dialog, controller.signal);
        async function submit(submitter) {
            dialog.showModal();
            home.value = 'Cactuar';
            zone.value = '';
            dialog.dispatchEvent({ type: 'submit', target: form, submitter, preventDefault() {} });
            await new Promise(resolve => setImmediate(resolve));
            assert.equal(dialog.open, false);
        }
        await submit({ name: 'character-home', value: 'Gilgamesh' });
        assert.deepEqual(writes, []);
        assert.deepEqual(document.visits, []);
        await submit({ name: 'character-home', value: '초코보' });
        assert.deepEqual(writes, [
            'HOME_WORLD=' + encodeURIComponent('초코보') + '; Path=/; SameSite=Lax; Max-Age=31536000; Secure',
        ]);
        assert.deepEqual(document.visits, [undefined]);
        await submit();
        assert.deepEqual(writes.slice(1), [
            'HOME_WORLD=Cactuar; Path=/; SameSite=Lax; Max-Age=31536000; Secure',
            'PRICE_ZONE=; Path=/; SameSite=Strict; Max-Age=0; Secure',
        ]);
        assert.deepEqual(document.visits, [undefined, undefined]);
        controller.abort();
    });
});

// Exercise both sides of the lazy import without starting the rest of the shell.
async function workspaceHandlers(tag) {
    const tooltip = asDataUrl(readStatic('workspace-tooltip.js'), tag + '-tooltip');
    const handoff = asDataUrl(readStatic('workspace-analyzer-return.js'), tag + '-return');
    const source = readStatic('workspace.js')
        .replace("'./workspace-analyzer-return.js' + revision", JSON.stringify(handoff))
        .replace("'./workspace-tooltip.js' + revision", JSON.stringify(tooltip));
    return import(asDataUrl(source + '\nexport {wireTooltips, classicLinks};', tag));
}

async function keyboardPreviews(tag, run) {
    const page = makeFakeElement('main');
    const doc = makeFakeElement('document');
    doc.readyState = 'loading';
    doc.body = makeFakeElement('body');
    doc.getElementById = () => null;
    doc.createElement = makeFakeElement;
    const frames = [];
    const requests = [];
    const controller = new AbortController();
    const anchor = id => {
        const a = makeFakeElement('a', { attrs: { 'aria-describedby': 'price-note' } });
        a.href = 'https://ultros.invalid/item/Gilgamesh/' + id;
        a.matches = selector => selector === ':focus-visible' && doc.activeElement === a;
        a.closest = selector => selector.includes('a[href') && a.matches(':focus-visible') ? a : null;
        a.getBoundingClientRect = () => ({ left: 10, top: 20, bottom: 40 });
        return a;
    };
    const focus = target => {
        if (doc.activeElement) page.dispatchEvent({ type: 'focusout', target: doc.activeElement });
        doc.activeElement = target;
        if (target) page.dispatchEvent({ type: 'focusin', target });
    };
    const escape = () => doc.dispatchEvent({ type: 'keydown', key: 'Escape' });
    const flush = () => new Promise(resolve => setImmediate(resolve));
    await withGlobals({
        window: makeFakeElement('window'), document: doc, location: new URL('https://ultros.invalid/items'),
        innerWidth: 1024, innerHeight: 768, requestAnimationFrame: fn => frames.push(fn), cancelAnimationFrame: () => {},
        fetch: async (url, { signal }) => {
            requests.push({ url, signal });
            return { ok: true, json: async () => ({ id: 5057, name: 'Iron Ingot', ilvl: 16 }) };
        },
    }, async () => {
        const { wireTooltips } = await workspaceHandlers(tag);
        wireTooltips(page, controller.signal);
        try {
            await run({ page, doc, requests, focus, escape, flush, anchor, controller, frames });
        } finally {
            controller.abort();
        }
    });
}

test('first keyboard focus lazily previews the latest item, including a link around a sparkline', async () => {
    await keyboardPreviews('first-focus', async ({ page, doc, requests, focus, escape, flush, anchor, controller, frames }) => {
        const link = anchor(5057);
        link.querySelector = () => { throw new Error('keyboard focus has no sparkline coordinate'); };
        page.dispatchEvent({ type: 'pointerover', pointerType: 'touch', target: link });
        page.dispatchEvent({ type: 'focusin', target: link });
        await flush();
        assert.equal(doc.body.children.length, 0, 'touch and pointer focus should not load tooltips');

        focus(anchor(42));
        focus(link);
        await flush();
        assert.deepEqual(requests.map(r => r.url), ['/market-beta/item-card/Gilgamesh/5057']);
        const [card] = doc.body.children;
        assert.equal(card.hidden, false);
        assert.equal(link.getAttribute('aria-describedby'), 'price-note tc-item-tooltip');
        link.getBoundingClientRect = () => ({ left: 10, top: 100, bottom: 120 });
        window.dispatchEvent({ type: 'scroll' });
        frames.shift()();
        assert.equal(card.style.top, '128px', 'follow the link scrolled into view by Tab');
        page.dispatchEvent({ type: 'pointerout', relatedTarget: null });
        assert.equal(card.hidden, false);
        escape();
        assert.ok(card.hidden);
        assert.equal(link.getAttribute('aria-describedby'), 'price-note');
        assert.equal(doc.activeElement, link);

        focus(null);
        focus(link);
        await flush();
        assert.equal(card.hidden, false);
        focus(null);
        assert.ok(card.hidden);
        assert.equal(link.getAttribute('aria-describedby'), 'price-note');
        focus(anchor(99));
        controller.abort();
        assert.ok(requests.at(-1).signal.aborted);
        await flush();
        assert.ok(card.hidden);
    });
});

test('Escape and focusout cancel the initial keyboard preview during import', async () => {
    for (const action of ['escape', 'blur']) {
        await keyboardPreviews(action, async ({ requests, focus, escape, flush, anchor }) => {
            focus(anchor(42));
            if (action === 'escape') escape();
            else focus(null);
            await flush();
            assert.equal(requests.length, 0);
            focus(anchor(5057));
            await flush();
            assert.equal(requests.length, 1, 'subsequent focus still works');
        });
    }
});

async function classicToolbar(path, href, run) {
    const location = new URL(path, 'https://ultros.invalid');
    const window = makeFakeElement('window');
    window.navigation = makeFakeElement('navigation');
    const document = makeFakeElement('document');
    document.readyState = 'loading';
    const beta = Object.assign(new URL(href, location), makeFakeElement('a', { className: 'tc-mode' }));
    beta.closest = () => beta;
    beta.relList = new Set();
    document.querySelector = selector => selector === '.tc-tools .tc-mode' ? beta : null;
    await withGlobals({ window, document, location }, async () => {
        const { classicLinks } = await workspaceHandlers('classic-' + location.pathname);
        classicLinks();
        const click = () => {
            document.dispatchEvent({ type: 'click', target: beta });
            beta.dispatchEvent({ type: 'click', target: beta });
        };
        await run({ beta, location, navigation: window.navigation, click });
    });
}

test('Classic Beta link follows live item chart filters through replaceState and activation', async () => {
    await classicToolbar('/item/Gilgamesh/5057?full=1&range=7d', '?range=7d', ({ beta, location, navigation, click }) => {
        location.search = '?full=1&hq=true&range=1mo&exclude-worlds=73&exclude-worlds=81';
        navigation.dispatchEvent({ type: 'currententrychange' });
        assert.equal(beta.search, '?hq=true&range=1mo&exclude-worlds=73&exclude-worlds=81');
        // Activation still refreshes the link in browsers without navigation events.
        location.search = '?full=1&group=world';
        beta.dispatchEvent({ type: 'pointerdown', button: 1 });
        assert.equal(beta.search, '?group=world');
        location.search = '?full=1&hq=true';
        click();
        assert.equal(beta.href, 'https://ultros.invalid/item/Gilgamesh/5057?hq=true');
        assert.ok(beta.relList.has('external'));
        assert.equal(location.search, '?full=1&hq=true');
    });
});

test('Classic restores the analyzer view until the live Classic query changes', async () => {
    const path = '/flip-finder/Gilgamesh?full=1&v=1&world=Jenova&lang=fr';
    const native = new URLSearchParams({
        scan: 'all', rank: 'best', dir: 'asc', source: 'Jenova', page: '4', tax: '0',
        q: 'Étain #! &full=1 + 20% /%20', gf: '{"roi":{"op":"range","value":"40,65"}}'
    });
    const hash = '#tc-back=' + path + '!' + native;
    await classicToolbar(path + hash, '?v=1&world=Jenova&lang=fr', async ({ beta, location, navigation, click }) => {
        await new Promise(resolve => setImmediate(resolve));
        const restored = 'https://ultros.invalid/flip-finder/Gilgamesh?' + native + '&lang=fr';
        assert.equal(beta.href, restored);
        click();
        assert.equal(beta.href, restored);
        assert.equal(location.hash, hash);
        location.searchParams.set('sort', 'roi');
        navigation.dispatchEvent({ type: 'currententrychange' });
        assert.equal(beta.search, '?v=1&world=Jenova&lang=fr&sort=roi');
        assert.equal(beta.hash, '');
        location.searchParams.delete('sort');
        beta.dispatchEvent({ type: 'pointerdown', button: 1 });
        assert.equal(beta.href, restored);
        location.pathname = '/flip-finder/Faerie';
        click();
        assert.equal(beta.pathname, location.pathname);
        assert.equal(beta.search, '?v=1&world=Jenova&lang=fr');
    });
});

test('Classic returns preserve filters on localized worlds and worldless analyzer routes', async () => {
    const { restore } = await import(asDataUrl(readStatic('workspace-analyzer-return.js')));
    for (const world of ['', '/红玉海', '/모그리', '/%ZZ', '/Bad%2FName']) {
        const path = '/recipe-analyzer' + world + '?full=1&v=1&lang=ja';
        const url = new URL(path + '#tc-back=' + path + '!rank=profit&partial=1', 'https://ultros.invalid');
        restore(url);
        assert.equal(url.search, world.includes('%') ? '?full=1&v=1&lang=ja' : '?rank=profit&partial=1&lang=ja');
        assert.equal(url.hash, '');
    }
});

test('analyzer return fragments cannot set a destination, change context or revive stale controls', async () => {
    const { restore } = await import(asDataUrl(readStatic('workspace-analyzer-return.js')));
    const path = '/venture-analyzer/Gilgamesh?full=1&v=1&market-scope=region';
    const prefix = '#tc-back=' + path + '!';
    for (const suffix of [
        '//other.invalid/path', 'https://other.invalid/', 'javascript:alert(1)', 'rank=value&full=1',
        'rank=value&%66ull=1', 'rank=value&world=Faerie', 'rank=value&lang=ja', 'rank=value&v=1',
        'rank=value&rank=price', 'rank=value&redirect=%2F%2Fother.invalid', 'rank=value&q=%zz',
        'rank=value&q=' + 'x'.repeat(8192)
    ]) {
        const url = new URL(path + prefix + suffix, 'https://ultros.invalid');
        restore(url);
        assert.equal(url.href, 'https://ultros.invalid' + path);
    }
    for (const other of [path + '&sort=profit', path.replace('Gilgamesh', 'Faerie'), path.replace('venture-analyzer', 'item')]) {
        const url = new URL(other + prefix + 'rank=value&tax=1', 'https://ultros.invalid');
        restore(url);
        assert.equal(url.href, 'https://ultros.invalid' + other);
    }
    const item = '/item/Gilgamesh/42?full=1&v=1&hq=true';
    const url = new URL(item + '#tc-back=' + item + '!rank=value', 'https://ultros.invalid');
    restore(url);
    assert.equal(url.href, 'https://ultros.invalid' + item);
});

test('Classic Beta link retains list translations and does not carry filters across origins', async () => {
    await classicToolbar('/list/7?full=1&buy=true&hide-acquired=true', '?mode=routes&remaining=1', ({ beta, location, click }) => {
        location.searchParams.set('travel', 'dc');
        click();
        assert.equal(beta.searchParams.get('mode'), 'routes');
        assert.equal(beta.searchParams.get('remaining'), '1');
        assert.equal(beta.searchParams.get('travel'), 'dc');
        assert.ok(!beta.searchParams.has('buy') && !beta.searchParams.has('hide-acquired'));
        location.search = '?full=1&mode=craft';
        click();
        assert.equal(beta.search, '?mode=craft');
    });
    await classicToolbar('/items?full=1&q=iron', 'https://other.invalid/', ({ beta, click }) => {
        click();
        assert.equal(beta.href, 'https://other.invalid/');
        assert.equal(beta.relList.size, 0);
    });
});
