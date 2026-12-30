'use strict';
const {test} = require('node:test');
const assert = require('node:assert/strict');

const catalog = lang => require('../ultros-frontend/ultros-i18n/locales/' + lang + '.json');
const ja = catalog('ja');
const feedback = key => /^topcoat_(plugin|alert|progress|view)_/.test(key);
const slots = text => Array.from(text.matchAll(/\{\{\s*(\w+)\s*\}\}/g), m => m[1]).sort();
const guestSlots = {inbox_guest_hit_title:['item'], inbox_guest_hit_body:['price','world'],
    inbox_unread_sr:['count'], lists_workspace_item_fallback:['id'], topcoat_alert_cooldown_minutes:['count']};

test('all seven catalogs preserve the placeholders in client messages', () => {
    const en = catalog('en');
    for (const [key, names] of Object.entries(guestSlots)) assert.deepEqual(slots(en[key]), names, key);
    const keys = [...Object.keys(en).filter(feedback), 'plugin_review_prompt', 'plugin_connecting_as',
        'plugin_devices_meta', 'plugin_devices_for', 'below_median_alert_err_percent_range', ...Object.keys(guestSlots)];
    for (const lang of ['ja', 'de', 'fr', 'ko', 'cn', 'tc']) {
        const localized = catalog(lang);
        for (const key of keys) {
            assert.ok(localized[key]?.trim(), lang + '.' + key);
            assert.deepEqual(slots(localized[key]), slots(en[key]), lang + '.' + key);
        }
    }
});

// Use the real dictionary loader, with a controlled response for each test.
let sequence = 0;
async function page(t, extra = {}) {
    const document = Object.assign(new EventTarget(), {documentElement:{dataset:{locale:'ja'}}});
    const globals = {document, window:new EventTarget(), localStorage:{}, navigator:{onLine:true},
        location:new URL('https://ultros.invalid/items?lang=ja'),
        addEventListener:document.addEventListener.bind(document), __ultrosI18n:undefined, ...extra};
    for (const [key, value] of Object.entries(globals)) {
        const previous = Object.getOwnPropertyDescriptor(globalThis, key);
        Object.defineProperty(globalThis, key, {value, configurable:true, writable:true});
        t.after(() => previous ? Object.defineProperty(globalThis, key, previous) : delete globalThis[key]);
    }
    const dictionary = Object.fromEntries(Object.entries(ja).filter(([key]) => feedback(key) ||
        key.startsWith('plugin_') || key.startsWith('guest_alert_') || key === 'alert_drawer_err_endpoint_required')
        .map(([key, value]) => [key.replace(/^topcoat_/, ''), value]));
    Object.assign(dictionary, {inbox_guest_hit_title:ja.inbox_guest_hit_title, inbox_guest_hit_body:ja.inbox_guest_hit_body,
        inbox_unread_sr:ja.inbox_unread_sr, item_fallback:ja.lists_workspace_item_fallback,
        hq:ja.lists_workspace_hq, nq:ja.lists_workspace_nq, delete_view:ja.analyzer_delete_view});
    const pending = Promise.withResolvers();
    t.mock.method(globalThis, 'fetch', () => pending.promise);
    const i18n = await import('../ultros/static/workspace-i18n.js?feedback=' + ++sequence);
    const loading = i18n.loadStrings();
    return {document, i18n, load() { pending.resolve(Response.json(dictionary)); return loading; }};
}

test('late dictionary localizes endpoint validation without enabling an empty destination', async t => {
    const {load} = await page(t);
    const toggle = {checked:false, setCustomValidity(text) { this.error = text; }};
    const {enable} = await import('../ultros/static/workspace-alerts.js');
    enable({one:()=>null, all:selector=>selector === '.tc-rule-form' ? [{}] : [toggle]});
    assert.equal(toggle.error, 'Choose at least one destination.');
    await load();
    assert.equal(toggle.error, ja.alert_drawer_err_endpoint_required);
    toggle.checked = true;
    toggle.onchange();
    assert.equal(toggle.error, '');
});

test('a delayed push warning translates without asking for permission again', async t => {
    let requests = 0, click;
    const permission = {async requestPermission(){requests++;return 'denied';}};
    const {load} = await page(t, {isSecureContext:true, Notification:permission});
    const {enable} = await import('../ultros/static/workspace-alerts.js');
    Object.assign(window, {Notification:permission, PushManager:{}});
    navigator.serviceWorker = {};
    const feedback = {};
    const nodes = {'#tc-push-enable':{addEventListener(_,fn){click = fn;}}, '.tc-push-status':feedback};
    enable({one:key=>nodes[key], all:()=>[]});
    await click();
    assert.match(feedback.textContent, /Notifications are blocked/);
    await load();
    assert.equal(feedback.textContent, ja.topcoat_alert_push_blocked);
    assert.equal(requests, 1);
    assert.equal(fetch.mock.callCount(), 1);
});

test('an obsolete response cannot replace the dictionary for a newer page', async t => {
    const {document, load, i18n} = await page(t);
    document.documentElement.dataset.locale = 'de';
    fetch.mock.mockImplementation(() => Promise.resolve(Response.json({copy:'Kopieren'})));
    await i18n.loadStrings();
    await load();
    assert.equal(i18n.t('copy'), 'Kopieren');
});

test('inbox badge updates after translation and an account change keeps the server warning', async t => {
    const {load, document} = await page(t);
    const {notifications} = await import('../ultros/static/workspace-inbox.js?feedback');
    const change = Promise.withResolvers(), scope = new AbortController();
    t.after(()=>{ document.dispatchEvent(new Event('pagehide')); scope.abort(); });
    const message = {dataset:{accountChanged:ja.topcoat_alert_account_changed}};
    const nodes = {'#tc-alerts':{dataset:{unread:'1024'}}, '#tc-alert-message':message};
    const badge = {getAttribute(key){return this[key];}, setAttribute(key,value){this[key]=value;},
        hasAttribute(key){return key in this;}, removeAttribute(key){delete this[key];}};
    let checks = 0;
    const context = {viewer:'42', one:key=>nodes[key], all:key=>key === '[data-badge]' ? [badge] : [],
        read:()=>[], revision:'', signal:scope.signal, state:async()=>({
            notificationCount:()=>{ checks++; return change.promise; },
        })};
    notifications(context);
    assert.equal(badge.textContent, '99+');
    await load();
    assert.equal(badge['aria-label'], '未読の通知が1,024件あります');
    change.resolve(['changed', false]);
    await new Promise(resolve=>setImmediate(resolve));
    assert.equal(message.textContent, ja.topcoat_alert_account_changed);
    message.textContent = '';
    notifications(context);
    assert.equal(message.textContent, ja.topcoat_alert_account_changed);
    assert.equal(checks, 1);
});

test('guest history uses Classic hit templates without changing saved text, item IDs or cooldowns', async t => {
    const {load, i18n} = await page(t);
    await load();
    const {enable} = await import('../ultros/static/workspace-guest-alerts.js');
    const guestKey = 'ultros.guest_alerts.v1', historyKey = 'ultros.inbox.local.v1';
    const rule = {id:'abc', item_id:5057, enabled:true, hq_only:true, world_selector:{World:63},
        price_threshold:15000, cooldown_seconds:86400};
    const previous = {id:{Local:'old'}, item_id:5057, read:true, title:'Old {{item}}', body:'Old {{price}}',
        at:'2024-06-01T11:15:00Z', url:'/item/5057'};
    const store = new Map([[guestKey, JSON.stringify([rule])], [historyKey, JSON.stringify([previous])]]);
    localStorage.getItem = key => store.get(key);
    localStorage.setItem = (key, value) => store.set(key, value);
    const item = '鉄鉱 {{item}}', world = {id:63, name:'Gilgamesh'};
    const regions = [{id:1, name:'NA', datacenters:[{id:2, name:'Aether', worlds:[world]}]}];
    const urls = [];
    fetch.mock.mockImplementation(async url => {
        urls.push(url);
        return Response.json(url === '/api/v1/world_data' ? {regions} : [{id:5057, name:item}]);
    });
    const rules = {}, history = {querySelectorAll:()=>[{},{}]}, message = {};
    const nodes = {'#tc-local-rules':rules, '#tc-local-history':history, '#tc-alert-message':message,
        ul:{replaceChildren(){},append(){}}};
    const rows = [], announced = [];
    const runtime = {instantiate(template, fields) {
        rows.push({template, fields});
        return {dataset:{}, querySelectorAll:()=>[{},{}]};
    }};
    let receive;
    await enable({page:{}, one:(key, root)=>key === 'template' ? root : nodes[key] || (root ? {} : null),
        guestKey, historyKey, state:async()=>runtime, counts(){}, announce:(...args)=>announced.push(args),
        subscribe:(_, fn)=>{ receive = fn; }});
    assert.deepEqual(urls, ['/api/v1/world_data','/market-beta/device-items?lang=ja']);
    assert.equal(rows.find(row=>row.template === rules).fields.title, 'アイテム 5057');
    const offer = {item_id:5057, id:720, price_per_unit:12345, world_id:63, hq:true};
    const hit = async () => {
        receive({Listings:{Added:{item_id:5057, listings:[[offer]]}}});
        await new Promise(resolve=>setImmediate(resolve));
    };
    await hit();
    const [notice, old] = JSON.parse(store.get(historyKey));
    assert.deepEqual(old, previous);
    assert.equal(notice.title, item + 'が設定価格に達しました');
    assert.equal(notice.body, 'Gilgameshで12,345ギルで出品されています · HQ');
    assert.equal(notice.source_key, 'abc:720');
    assert.equal(notice.url, '/item/Gilgamesh/5057?quality=hq');
    assert.deepEqual(announced, [[notice.title, notice.body]]);
    const fired = i18n.fmtDate(notice.at, {dateStyle:'short', timeStyle:'short'});
    assert.deepEqual(rows.findLast(row=>row.template === rules).fields,
        {title:item, detail:world.name, hq:true, flag:true, price:'15,000', stamp:'1,440', fired});
    assert.deepEqual(JSON.parse(store.get(guestKey)), [{...rule, last_fired_at:notice.at}]);
    await hit();
    assert.equal(announced.length, 1);
    store.set(guestKey, JSON.stringify([rule]));
    localStorage.setItem = () => { throw new Error('quota'); };
    await hit();
    assert.equal(message.textContent, ja.topcoat_alert_record_failed);
    assert.deepEqual(JSON.parse(store.get(guestKey)), [rule]);
});

test('a first price hit arriving during translation loading is saved in the page language', async t => {
    const {load} = await page(t);
    const {enable} = await import('../ultros/static/workspace-guest-alerts.js');
    const rule = {id:'first', item_id:5057, enabled:true, world_selector:{World:63},
        price_threshold:200, cooldown_seconds:60};
    const store = new Map([['rules', JSON.stringify([rule])]]);
    localStorage.getItem = key => store.get(key);
    localStorage.setItem = (key, value) => store.set(key, value);
    const regions = [{id:1, datacenters:[{id:2, worlds:[{id:63, name:'Gilgamesh'}]}]}];
    fetch.mock.mockImplementation(async url => Response.json(url === '/api/v1/world_data'
        ? {regions} : [{id:5057, name:'鉄鉱'}]));
    let receive;
    await enable({page:null, one:()=>null, guestKey:'rules', historyKey:'history',
        subscribe:(_, fn)=>{receive=fn;}, counts(){}, announce(){}});
    const offer = {id:10, item_id:5057, price_per_unit:100, world_id:63, hq:false};
    const incoming = receive({Listings:{Added:{item_id:5057, listings:[[offer]]}}});
    await new Promise(resolve=>setImmediate(resolve));
    assert.equal(store.has('history'), false);
    await load();
    await incoming;
    await new Promise(resolve=>setImmediate(resolve));
    const [notice] = JSON.parse(store.get('history'));
    assert.equal(notice.title, ja.inbox_guest_hit_title.replace(/{{\s*item\s*}}/, '鉄鉱'));
    assert.equal(JSON.parse(store.get('rules'))[0].last_fired_at, notice.at);
});

test('a background guest alert changes item language without replaying subscriptions or writes', async t => {
    const {load, document, i18n} = await page(t);
    await load();
    const {enable} = await import('../ultros/static/workspace-guest-alerts.js');
    const rule = {id:'abc', item_id:5057, enabled:true, world_selector:{World:63},
        price_threshold:15000, cooldown_seconds:60};
    localStorage.getItem = key => key === 'rules' ? JSON.stringify([rule]) : null;
    const writes = [], subscriptions = [];
    localStorage.setItem = (key, value) => writes.push([key, JSON.parse(value)]);
    const de = catalog('de');
    const responses = {
        '/api/v1/world_data':{regions:[{id:1, datacenters:[{id:2, worlds:[{id:63,name:'Gilgamesh'}]}]}]},
        '/market-beta/device-items?lang=ja':[{id:5057, name:'鉄鉱'}],
        '/market-beta/device-items?lang=de':[{id:5057, name:'Eisenerz'}],
        '/static/workspace-i18n/de.json':{inbox_guest_hit_title:de.inbox_guest_hit_title,
            inbox_guest_hit_body:de.inbox_guest_hit_body, nq:de.lists_workspace_nq},
    };
    fetch.mock.mockImplementation(async url=>Response.json(responses[url]));
    await enable({page:null, one:()=>null, guestKey:'rules', historyKey:'history',
        subscribe:(_, fn)=>subscriptions.push(fn), counts(){}, announce(){}});
    document.documentElement.dataset.locale = 'de';
    await i18n.loadStrings();
    await new Promise(resolve=>setImmediate(resolve));
    assert.equal(subscriptions.length, 1);
    assert.deepEqual(writes, []);
    const offer = {id:1, item_id:5057, price_per_unit:10900, world_id:63, hq:false};
    subscriptions[0]({Listings:{Added:{item_id:5057, listings:[[offer]]}}});
    await new Promise(resolve=>setImmediate(resolve));
    const [key, [notice]] = writes[0];
    assert.equal(key, 'history');
    assert.equal(notice.title, 'Eisenerz hat deinen Preis erreicht');
    assert.equal(notice.body, 'Gelistet für 10.900 Gil auf Gilgamesh · ' + de.lists_workspace_nq);
    assert.equal(notice.url, '/item/Gilgamesh/5057');
});

test('guest alert transfer distinguishes a rejected rule, changed login, lost reply and missing receipt', async t => {
    const {load} = await page(t);
    navigator.locks = {request: (_, action) => action()};
    const {enable} = await import('../ultros/static/workspace-guest-alerts.js');
    const guestKey = 'ultros.guest_alerts.v1';
    const rules = JSON.stringify([{id:'first', enabled:true}, {id:'paused', enabled:false}]);
    localStorage.getItem = key => key === guestKey ? rules : null;
    const writes = [], visits = [];
    localStorage.setItem = key => { writes.push(key); throw new Error('quota'); };
    const message = {}, button = {};
    const nodes = {'#tc-adopt':{append(){}}, '#tc-alert-message':message, button, input:{checked:false}};
    const outcomes = [0, NaN, new Error('interrupted'), 42];
    const runtime = {
        instantiate:()=>({}),
        async transferAlert() {
            const id = outcomes.shift();
            if (id instanceof Error) throw id;
            return id;
        },
    };
    await enable({page:{}, viewer:'17', one:key=>nodes[key], guestKey, state:async()=>runtime,
        refreshInbox(){}, visit:url=>visits.push(url)});
    await button.onclick();
    assert.match(message.textContent, /transfer all alerts/);
    await load();
    assert.equal(message.textContent, ja.topcoat_alert_transfer_incomplete);
    for (const expected of [ja.guest_alert_adopt_account_changed, ja.topcoat_alert_transfer_unknown,
        ja.topcoat_alert_transfer_receipt]) {
        await button.onclick();
        assert.equal(message.textContent, expected);
    }
    assert.deepEqual(writes, ['ultros:guest-alert-adoption:v1:17:first']);
    assert.deepEqual(visits, []);
    assert.equal(outcomes.length, 0);
});

test('a late dictionary replaces the plugin error without repeating link capture', async t => {
    const {load} = await page(t);
    const {enable} = await import('../ultros/static/workspace-plugin.js');
    const expired = 'This connection link is invalid or has expired. Start a new connection in game, or use its short code.';
    let captures = 0;
    window.__ULTROS_CAPTURE_PLUGIN_LINK__ = () => captures++;
    window.__ULTROS_PLUGIN_LINK_CAPTURE__ = Promise.resolve(expired);
    location.pathname = '/plugin/verify';
    const error = {isConnected:true};
    const nodes = {'#tc-plugin-error':error, '#tc-plugin [data-plugin-controls]':{dataset:{pluginControls:'signin'}}};
    await enable({one:selector => nodes[selector] || {}});
    assert.equal(error.textContent, expired);
    await load();
    assert.equal(error.textContent, ja.topcoat_plugin_invalid_link);
    assert.equal(captures, 1);
    assert.equal(fetch.mock.callCount(), 1);
});

test('the disconnect receipt translates after a fast revoke without sending it twice', async t => {
    const {load} = await page(t);
    const {enable} = await import('../ultros/static/workspace-plugin.js');
    location.pathname = '/plugin/devices';
    let disconnect, revoked = 0;
    const status = {isConnected:true}, account = {isConnected:true};
    const nodes = {'#tc-plugin [data-plugin-controls]':{dataset:{pluginControls:'devices'}},
        '#tc-plugin-sessions':{replaceChildren(){}}, '#tc-plugin-status':status, '#tc-plugin-account':account,
        '#tc-plugin-device':{content:{firstElementChild:{cloneNode:()=>({dataset:{}})}}},
        '#tc-plugin-refresh':new EventTarget(), button:{textContent:ja.plugin_devices_disconnect,
            setAttribute(){}, addEventListener(_,fn){disconnect = fn;}}};
    const session = {id:'1', label:'Desktop', scopes:[], created_at:'2026-01-01', last_seen_at:'2026-02-28'};
    fetch.mock.mockImplementation(async path=>{
        if(path.endsWith('/revoke')){revoked++;return Response.json(true);}
        return Response.json({account_name:'Player', csrf:'session', sessions:revoked?[]:[session]});
    });
    await enable({one:key=>nodes[key] || {}, all:()=>[]});
    await disconnect();
    assert.equal(status.textContent, 'Client disconnected.');
    await load();
    assert.equal(status.textContent, ja.plugin_devices_disconnected);
    assert.equal(revoked, 1);
    assert.equal(fetch.mock.callCount(), 4);
});

test('a save response names the confirmed count and warns about newer typing', async t => {
    const {document, load} = await page(t);
    const {enableProgress} = await import('../ultros/static/workspace-progress.js');
    const empty = {replaceChildren() {}};
    const banner = Object.assign(new EventTarget(), {children:[{},empty,empty], contains:()=>false});
    document.importNode = () => banner;
    const input = Object.assign(new EventTarget(), {value:'14', dataset:{}});
    const output = {};
    const retry = new EventTarget();
    const nodes = {'#tc-list-room':Object.assign(new EventTarget(), {before(){}}),
        '#tc-progress-panel':{content:{}}, 'input[type=number]':input, output};
    const progress = enableProgress({one:selector=>nodes[selector], all:()=>[], el:()=>retry,
        pendingLocalEdits:()=>()=>false}, '42', '7', {});
    const obsolete = {append(){}};
    nodes.output = obsolete;
    progress.confirm({}, {acquired:11});
    obsolete.textContent = 'Newer failure';
    progress.unconfirmed({}, {acquired:11});
    nodes.output = output;
    progress.confirm({}, {acquired:12});
    assert.equal(output.textContent, 'Saved 12. New count unsaved.');
    assert.equal(retry.textContent, 'Keep for retry');
    await load();
    assert.equal(obsolete.textContent, 'Newer failure');
    assert.equal(retry.textContent, ja.topcoat_progress_retry);
    assert.equal(input.value, '14');
    assert.equal(input.defaultValue, '12');
    assert.equal(output.textContent, ja.topcoat_progress_unsaved.replace('{{ count }}','12'));
    progress.confirm({}, {acquired:13});
    assert.equal(output.textContent, ja.topcoat_progress_unsaved.replace('{{ count }}','13'));
});

test('recovery controls keep the localized item name and distinguish displayed from editable counts', async t => {
    const {document, load} = await page(t);
    await load();
    const {enableProgress} = await import('../ultros/static/workspace-progress.js');
    const empty = {replaceChildren(){}, append(){}};
    const banner = Object.assign(new EventTarget(), {children:[{},empty,empty], contains:()=>false});
    document.importNode = () => banner;
    const item = '鉄鉱', name = {textContent:item};
    const form = {dataset:{row:'15',item:'5057',quality:''}, classList:{contains:()=>false},
        closest:()=>({querySelector:()=>name})};
    const input = {dataset:{requested:'2000'}, defaultValue:'1000', getAttribute:()=>item + 'の取得済み'};
    const control = () => ({remove(){}, setAttribute(key,value){this[key]=value;}});
    const nodes = {'#tc-list-room':Object.assign(new EventTarget(), {before(){}}), '#tc-progress-panel':{content:{}},
        '#tc-list-watch':{dataset:{editable:'true'}}, 'input[type=number]':input, button:control(), output:empty};
    const actions = Array.from({length:5},control);
    const line = {dataset:{}, firstElementChild:{}, lastElementChild:{children:actions}};
    let fields;
    const runtime = {instantiate(_, values){fields = values;return line;}, flush(){}};
    const progress = enableProgress({one:key=>nodes[key], all:key=>key.startsWith('form.')?[form]:[],
        link:control, pendingLocalEdits:()=>()=>false}, '42', '7', runtime);
    const key = 'ultros.shopping-progress.v1.42.7.15.'+'1'.repeat(32);
    const body = {id:15,list_id:7,item_id:5057,hq:null,quantity:2000,acquired:2147483647};
    const raw = JSON.stringify({state:'changed',expected:12,body});
    localStorage[key] = raw;
    localStorage.getItem = k=>localStorage[k];
    progress.render();
    assert.equal(line.firstElementChild.textContent, '鉄鉱 · 12 → 2,147,483,647 / 2,000');
    assert.ok(actions[1]['aria-label'].includes(item) && !actions[1]['aria-label'].includes('の取得済み'));
    assert.equal(fields.confirmed, '1,000');
    assert.equal(fields.quantity, '2,000');
    assert.equal(fields.shown, '2,147,483,647');
    assert.equal(fields.desired, 2147483647);
    assert.equal(localStorage[key], raw);
    assert.equal(fetch.mock.callCount(), 1);
});

async function savedViewsDialog(t, storage) {
    const {document, load} = await page(t);
    const {openViews, viewContext} = await import('../ultros/static/workspace-views.js');
    const form = new EventTarget(), field = {value:'Plan', focus(){}}, status = {};
    const use = Object.assign(new EventTarget(), {focus(){}}), clear = new EventTarget();
    const dialog = Object.assign(new EventTarget(), {showModal(){}, remove(){}});
    document.importNode = () => dialog;
    const saved = [], classic = [];
    const list = rows => ({
        replaceChildren() { rows.length = 0; },
        append(row) { rows.push(row); },
    });
    const nodes = {form, input:field, select:{value:'follow'}, '[role=status]':status,
        '.tc-title button':new EventTarget(), '.tc-saved-views':list(saved),
        '.tc-classic-views':{lastElementChild:list(classic)},
        '.tc-default-view':{querySelectorAll:()=>[use,clear], querySelector:()=>({})}};
    const runtime = {mount(){}, flush(){}, instantiate:(_, fields)=>({...fields}),
        send(node, key, text) { node[node === status ? 'textContent' : key] = text; }};
    const prefs = {hasDefault:()=>true, write:()=>true, current:()=>new URLSearchParams()};
    localStorage.getItem = t.mock.fn(key => storage[key] ?? null);
    localStorage.setItem = () => { throw new Error('quota'); };
    const parent = {id:'tc-explorer', append(){}, querySelector:()=>null};
    openViews(viewContext(parent), {one:key=>nodes[key], el:()=>({}), runtime, prefs,
        pageSignal:new AbortController().signal});
    return {load, form, field, status, clear, saved, classic};
}

test('a late dictionary translates saved and Classic view rows in place without rereading storage', async t => {
    const {load, saved, classic} = await savedViewsDialog(t, {
        'ultros.topcoat.views./items':JSON.stringify([
            {name:'Plan',query:'q=iron',followWorld:true}, {name:'Pinned',query:'world=Gilgamesh'},
        ]),
        'ultros.grid.items-grid.default_view':'q=ore',
        'ultros.grid.item-explorer-grid.views':'[{"name":"My default","query":"q=copper"}]',
    });
    const [plan, pinned] = saved, [fallback, named] = classic;
    const reads = localStorage.getItem.mock.callCount();
    const links = [plan.url, fallback.url, named.local];
    assert.equal(plan.label, 'Remove Plan');
    assert.equal(plan.market, 'Current world');
    await load();
    assert.equal(saved[0], plan, 'keep the focused remove button mounted');
    assert.equal(classic[0], fallback);
    assert.equal(plan.label, ja.analyzer_delete_view + ' Plan');
    assert.equal(plan.market, ja.topcoat_view_follow);
    assert.equal(pinned.market, 'Gilgamesh');
    assert.equal(fallback.title, ja.topcoat_view_default);
    assert.equal(named.title, 'My default', 'a custom view name must stay verbatim');
    assert.equal(named.label, ja.topcoat_view_open.replace(/{{\s*name\s*}}/, named.title));
    assert.deepEqual([plan.url, fallback.url, named.local], links);
    assert.equal(localStorage.getItem.mock.callCount(), reads);
});

test('late view labels follow a storage refresh and leave retired rows alone', async t => {
    const key = 'ultros.topcoat.views./items';
    const storage = {[key]:'[{"name":"Before","query":""}]'};
    const {load, saved, classic} = await savedViewsDialog(t, storage);
    const retired = saved[0];
    storage[key] = '[{"name":"After","query":""}]';
    storage['ultros.grid.item-explorer-grid.views'] = 'invalid';
    window.dispatchEvent(Object.assign(new Event('storage'), {key}));
    const warning = classic[0];
    assert.equal(warning.textContent, 'Advanced views could not be read.');
    await load();
    assert.equal(retired.label, 'Remove Before');
    assert.equal(saved[0].label, ja.analyzer_delete_view + ' After');
    assert.equal(warning.textContent, ja.topcoat_view_classic_failed);
});

test('saved views explain duplicates, storage failures and default removal in Japanese', async t => {
    const {load, form, field, status, clear} = await savedViewsDialog(t, {
        'ultros.topcoat.views./items':'[{"name":"Plan","query":""}]',
    });
    form.dispatchEvent(new Event('submit'));
    assert.equal(status.textContent, 'That name is already in use.');
    await load();
    assert.equal(status.textContent, ja.topcoat_view_duplicate);
    field.value = 'New';
    form.dispatchEvent(new Event('submit'));
    assert.equal(status.textContent, ja.topcoat_view_storage_failed);
    clear.dispatchEvent(new Event('click'));
    assert.equal(status.textContent, ja.topcoat_view_default_cleared);
});
