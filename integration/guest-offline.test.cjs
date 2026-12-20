const { test } = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const vm = require('node:vm');

// `entries` lets a second worker instance (e.g. an updated worker script) see
// the CacheStorage an earlier instance left behind; `transform` edits its source.
function fixture({ entries = new Map(), transform = source => source } = {}) {
  const listeners = {};
  const fetched = [];
  let online = true;
  let failPath;
  let putFailure;
  let assetBody = 'public asset';
  let locksAvailable = true;
  let lockQueue = Promise.resolve();
  const key = value => new URL(typeof value === 'string' ? value : value.url, 'https://ultros.test').href;
  const cacheStorage = {
    open: async name => {
      if (!entries.has(name)) entries.set(name, new Map());
      const content = entries.get(name);
      return {
        put: async (path, response) => {
          if (putFailure?.(name, key(path))) throw new Error('QuotaExceededError');
          content.set(key(path), response.clone());
        },
        match: async path => content.get(key(path))?.clone(),
      };
    },
    keys: async () => [...entries.keys()],
    has: async name => entries.has(name),
    delete: async name => entries.delete(name),
  };
  const context = {
    URL, Request, Response, console,
    self: {
      location: { origin: 'https://ultros.test' },
      addEventListener: (name, listener) => { listeners[name] = listener; },
      clients: { claim: async () => {} },
      skipWaiting: async () => {},
      crypto: require('node:crypto').webcrypto,
      get navigator() {
        return { locks: locksAvailable ? {
          request: (_name, options, callback) => {
            const action = typeof options === 'function' ? options : callback;
            const next = lockQueue.then(action);
            lockQueue = next.catch(() => {});
            return next;
          },
        } : undefined };
      },
    },
    caches: cacheStorage,
    fetch: async (request,options) => {
      if(typeof request==='string')request=new Request(key(request),options);
      fetched.push(request);
      if (!online || new URL(key(request)).pathname === failPath) throw new Error('offline');
      if(new URL(key(request)).pathname.includes('/device/')){
        const mime=request.url.endsWith('.wasm')?'application/wasm':request.url.endsWith('.css')?'text/css':'text/javascript';
        return new Response(assetBody,{headers:{'Content-Type':mime}});
      }
      return new Response(new URL(key(request)).pathname === '/api/v1/world_data'
        ? JSON.stringify({ worlds: [], malicious: '</script><script>private</script>' })
        : assetBody);
    },
  };
  vm.runInNewContext(transform(readFileSync(require.resolve('../ultros/static/service-worker.js'), 'utf8')), context);
  const manifest = {
    type: 'ULTROS_PREPARE_GUEST_OFFLINE', js: '/pkg/ultros.123.js',
    wasm: '/pkg/ultros_bg.123.wasm', css: '/pkg/ultros.123.css',
    assets: ['/static/data/123/en.rkyv', '/pkg/snippets/a/import.js', '/pkg/f4b41bf1/snippets/guest-offline.mjs'], lang: 'en',
  };
  return {
    entries, fetched, listeners, manifest,
    activeGeneration: async () => entries.get('ultros-guest-offline-v2')
      .get(key('/__ultros_guest_offline_active__')).clone().text(),
    offline: () => { online = false; },
    fail: path => { failPath = path; },
    failPut: predicate => { putFailure = predicate; },
    body: value => { assetBody = value; },
    noLocks: () => { locksAvailable = false; },
    async prepare(data = manifest) {
      let pending;
      let result;
      listeners.message({ data, waitUntil: value => { pending = value; }, ports: [{ postMessage: value => { result = value; } }] });
      await pending;
      return result;
    },
    async request(path, mode = 'navigate') {
      let response;
      listeners.fetch({ request: { url: key(path), method: 'GET', mode }, respondWith: value => { response = value; } });
      return response;
    },
  };
}

test('cold guest reload returns only generated anonymous shell and prepared public assets', async () => {
  const f = fixture();
  assert.equal((await f.prepare()).ready, true);
  assert.ok(f.fetched.every(request => request.credentials === 'omit'));
  f.offline();
  const html = await (await f.request('/list/device/device%3Aabc')).text();
  assert.match(html, /__ULTROS_OFFLINE_GUEST__=true/);
  assert.match(html, /"current_user":null/);
  assert.match(html, /\\u003c\/script>/);
  assert.doesNotMatch(html, /<script>private/);
  assert.match(html, /ultros\.123\.js/);
  assert.equal((await f.request('/static/data/123/en.rkyv', 'cors')).status, 200);
  assert.equal((await f.request('/list')).status, 200);
  assert.equal(await f.request('/list/123'), undefined);
  assert.equal(await f.request('/api/v1/current_user', 'cors'), undefined);
  assert.equal(await f.request('/api/v1/list/123', 'cors'), undefined);
  assert.equal(await f.request('/alerts'), undefined);
});

test('unprepared offline visit does not fabricate a working app', async () => {
  const f = fixture();
  f.offline();
  assert.equal((await f.request('/list')).type, 'error');
});

test('projected startup catalog works offline without downloading the full pack', async () => {
  const f = fixture();
  f.manifest.assets[0] = '/static/startup/123/en.rkyv';
  assert.equal((await f.prepare()).ready, true);
  assert.ok(f.fetched.every(request => !request.url.includes('/static/data/')));
  f.offline();
  assert.equal((await f.request('/static/startup/123/en.rkyv', 'cors')).status, 200);
});

test('reject account endpoints, arbitrary scripts, and external assets before fetching', async () => {
  for (const asset of ['/api/v1/current_user', '/list/123', 'https://evil.test/pkg/a.js', '/pkg/a.js?private=1']) {
    const f = fixture();
    assert.equal((await f.prepare({ ...f.manifest, assets: [asset] })).ready, false);
    assert.equal(f.fetched.length, 0);
    assert.equal([...f.entries.keys()].filter(name => name.includes('-generation-')).length, 0);
  }
});

test('failed preparation leaves previous working offline shell intact', async () => {
  const f = fixture();
  assert.equal((await f.prepare()).ready, true);
  f.fail('/pkg/ultros.456.js');
  assert.equal((await f.prepare({ ...f.manifest, js: '/pkg/ultros.456.js' })).ready, false);
  f.offline();
  assert.match(await (await f.request('/list')).text(), /ultros\.123\.js/);
});

test('worker retains existing notification handlers', () => {
  const f = fixture();
  assert.equal(typeof f.listeners.push, 'function');
  assert.equal(typeof f.listeners.notificationclick, 'function');
});

for (const failure of ['asset', 'shell', 'pointer']) {
  test(`${failure} cache.put failure cannot overwrite previous shell or dependencies`, async () => {
    const f = fixture();
    assert.equal((await f.prepare()).ready, true);
    f.body('new incompatible build');
    f.failPut((_name, url) => failure === 'asset' ? url.endsWith('/pkg/ultros_bg.123.wasm')
      : url.endsWith(failure === 'shell' ? '/__ultros_guest_offline_shell__' : '/__ultros_guest_offline_active__'));
    assert.equal((await f.prepare({ ...f.manifest, lang: 'ja' })).ready, false);
    f.offline();
    assert.match(await (await f.request('/list')).text(), /lang="en"/);
    assert.equal(await (await f.request('/pkg/ultros.123.js', 'cors')).text(), 'public asset');
    assert.equal(await (await f.request('/pkg/ultros_bg.123.wasm', 'cors')).text(), 'public asset');
    assert.equal(f.entries.size, 2, 'metadata plus one intact generation; failed staging removed');
  });
}

test('concurrent preparations publish complete generations and prune obsolete caches', async () => {
  const f = fixture();
  const results = await Promise.all(Array.from({ length: 6 }, (_, index) =>
    f.prepare({ ...f.manifest, js: `/pkg/ultros.${index}.js` })));
  assert.ok(results.every(result => result.ready));
  assert.equal(f.entries.size, 2, 'metadata plus latest complete generation');
  f.offline();
  assert.match(await (await f.request('/list')).text(), /ultros\.5\.js/);
  assert.equal(await (await f.request('/pkg/ultros.5.js', 'cors')).text(), 'public asset');
});

test('without Web Locks preparation fails safely and existing offline generation remains readable', async () => {
  const f = fixture();
  assert.equal((await f.prepare()).ready, true);
  f.noLocks();
  assert.equal((await f.prepare()).ready, false);
  f.offline();
  assert.equal((await f.request('/list')).status, 200);
});


test('offline shell renders every supported language before loading the client', async () => {
  for (const [lang, opening] of Object.entries({en:'Opening device lists',de:'Gerätelisten werden geöffnet',fr:'Ouverture des listes locales',ja:'端末のリストを開いています',cn:'正在打开设备列表',ko:'기기 목록 여는 중',tc:'正在開啟裝置清單'})) {
    const f = fixture();
    assert.equal((await f.prepare({...f.manifest, lang})).ready, true);
    f.offline();
    const html = await (await f.request('/list')).text();
    assert.ok(html.includes(opening));
    assert.ok(html.includes('lang="'+lang+'"'));
    if (lang !== 'en') assert.ok(!html.includes('Could not open offline lists'));
  }
});

test('bundled module generations stay matched to their client build', async () => {
  const f = fixture();
  const oldModule = '/pkg/build-old/ultros/static/guest-list-store.mjs';
  assert.equal((await f.prepare({...f.manifest, assets:[oldModule]})).ready,true);
  f.body('new module');
  f.fail('/pkg/build-new/ultros.js');
  assert.equal((await f.prepare({...f.manifest, js:'/pkg/build-new/ultros.js',assets:['/pkg/build-new/ultros/static/guest-list-store.mjs']})).ready,false);
  f.offline();
  assert.equal(await (await f.request(oldModule,'cors')).text(),'public asset');
  assert.equal(await f.request('/static/guest-list-store.mjs','cors'),undefined);
});

test('identical manifest reuses the active generation without refetching assets', async () => {
  const f = fixture();
  assert.equal((await f.prepare()).ready, true);
  const generation = await f.activeGeneration();
  const staged = f.fetched.length;
  for (let visit = 0; visit < 3; visit++) assert.equal((await f.prepare()).ready, true);
  assert.equal(f.fetched.length, staged, 'repeat Lists visits must not refetch the client');
  assert.equal(await f.activeGeneration(), generation);
  assert.equal(f.entries.size, 2);
});

test('reordered, duplicated and normalized-language-equal manifests reuse', async () => {
  const f = fixture();
  assert.equal((await f.prepare()).ready, true);
  const staged = f.fetched.length;
  const assets = [...f.manifest.assets].reverse();
  assert.equal((await f.prepare({ ...f.manifest, assets: [...assets, assets[0], f.manifest.js] })).ready, true);
  assert.equal((await f.prepare({ ...f.manifest, lang: 'xx' })).ready, true, 'normalizes to en');
  assert.equal(f.fetched.length, staged);
});

for (const [name, change] of [
  ['language', m => ({ ...m, lang: 'ja' })],
  ['asset set', m => ({ ...m, assets: [...m.assets, '/pkg/snippets/b/extra.js'] })],
  ['client build', m => ({ ...m, js: '/pkg/ultros.456.js', wasm: '/pkg/ultros_bg.456.wasm' })],
  ['stylesheet', m => ({ ...m, css: '/pkg/ultros.456.css' })],
  ['catalog snapshot', m => ({ ...m, assets: ['/static/data/456/en.rkyv', ...m.assets.slice(1)] })],
]) {
  test(`changed ${name} restages a new generation`, async () => {
    const f = fixture();
    assert.equal((await f.prepare()).ready, true);
    const generation = await f.activeGeneration();
    const staged = f.fetched.length;
    const next = change(f.manifest);
    assert.equal((await f.prepare(next)).ready, true);
    assert.ok(f.fetched.length > staged);
    assert.notEqual(await f.activeGeneration(), generation);
    assert.equal(f.entries.size, 2, 'old generation pruned after publication');
    const restaged = f.fetched.length;
    assert.equal((await f.prepare(next)).ready, true);
    assert.equal(f.fetched.length, restaged, 'new generation is itself reusable');
    f.offline();
    const html = await (await f.request('/list')).text();
    assert.ok(html.includes(`lang="${next.lang}"`));
    assert.ok(html.includes(next.js) && html.includes(next.css));
  });
}

test('updated worker shell version restages an unchanged build', async () => {
  const entries = new Map();
  const bump = source => {
    assert.match(source, /const GUEST_SHELL_VERSION = 1;/);
    return source.replace('const GUEST_SHELL_VERSION = 1;', 'const GUEST_SHELL_VERSION = 2;');
  };
  const before = fixture({ entries });
  assert.equal((await before.prepare()).ready, true);
  const generation = await before.activeGeneration();
  const after = fixture({ entries, transform: bump });
  assert.equal((await after.prepare()).ready, true);
  assert.ok(after.fetched.length > 0);
  assert.notEqual(await after.activeGeneration(), generation);
  // Another instance of the same updated worker reuses what was just staged.
  const again = fixture({ entries, transform: bump });
  assert.equal((await again.prepare()).ready, true);
  assert.equal(again.fetched.length, 0);
});

for (const [name, damage] of [
  ['evicted wasm dependency', (cache, key) => cache.delete(key('/pkg/ultros_bg.123.wasm'))],
  ['evicted snippet', (cache, key) => cache.delete(key('/pkg/snippets/a/import.js'))],
  ['evicted world data', (cache, key) => cache.delete(key('/api/v1/world_data'))],
  ['evicted shell', (cache, key) => cache.delete(key('/__ultros_guest_offline_shell__'))],
  ['pre-manifest generation format', (cache, key) => cache.delete(key('/__ultros_guest_offline_manifest__'))],
  ['foreign manifest metadata', (cache, key) => cache.set(key('/__ultros_guest_offline_manifest__'), new Response('{"old":true}'))],
]) {
  test(`${name} forces a safe restage`, async () => {
    const f = fixture();
    assert.equal((await f.prepare()).ready, true);
    const generation = await f.activeGeneration();
    damage(f.entries.get(generation), value => new URL(value, 'https://ultros.test').href);
    const staged = f.fetched.length;
    assert.equal((await f.prepare()).ready, true);
    assert.ok(f.fetched.length > staged);
    assert.notEqual(await f.activeGeneration(), generation);
    f.offline();
    assert.equal((await f.request('/list')).status, 200);
    assert.equal((await f.request('/pkg/ultros_bg.123.wasm', 'cors')).status, 200);
    assert.equal((await f.request('/pkg/snippets/a/import.js', 'cors')).status, 200);
  });
}

test('pointer to a wholly evicted generation restages instead of reusing an empty cache', async () => {
  const f = fixture();
  assert.equal((await f.prepare()).ready, true);
  const generation = await f.activeGeneration();
  f.entries.delete(generation);
  assert.equal((await f.prepare()).ready, true);
  assert.notEqual(await f.activeGeneration(), generation);
  assert.equal(f.entries.size, 2);
  f.offline();
  assert.equal((await f.request('/list')).status, 200);
});

test('failed replacement keeps the old generation reusable', async () => {
  const f = fixture();
  assert.equal((await f.prepare()).ready, true);
  const generation = await f.activeGeneration();
  f.fail('/pkg/ultros.456.js');
  assert.equal((await f.prepare({ ...f.manifest, js: '/pkg/ultros.456.js' })).ready, false);
  assert.equal(await f.activeGeneration(), generation);
  const afterFailure = f.fetched.length;
  assert.equal((await f.prepare()).ready, true);
  assert.equal(f.fetched.length, afterFailure, 'old generation still matches and is reused');
  assert.equal(f.entries.size, 2);
});

test('invalid manifests are rejected before reuse or fetch', async () => {
  const f = fixture();
  assert.equal((await f.prepare()).ready, true);
  const staged = f.fetched.length;
  const generation = await f.activeGeneration();
  assert.equal((await f.prepare({ ...f.manifest, assets: [...f.manifest.assets, '/api/v1/current_user'] })).ready, false);
  assert.equal(f.fetched.length, staged);
  assert.equal(await f.activeGeneration(), generation);
});

test('manifest metadata is never served by the fetch handler', async () => {
  const f = fixture();
  assert.equal((await f.prepare()).ready, true);
  f.offline();
  assert.equal(await f.request('/__ultros_guest_offline_manifest__', 'cors'), undefined);
  assert.equal(await f.request('/__ultros_guest_offline_manifest__'), undefined);
});

const editor={type:'ULTROS_PREPARE_DEVICE_EDITOR',path:'/pkg/1bad1dea/device/'};
test('the device editor stages only the complete, credential-free public bundle',async()=>{
  const f=fixture();
  for(const path of ['/pkg/short/device/','/pkg/1bad1dea/device/?v=1','/api/v1/list/',
    'https://other.test/pkg/1bad1dea/device/','/pkg/1bad1dea/device/../']){
    assert.equal((await f.prepare({...editor,path})).ready,false);
  }
  assert.equal(f.fetched.length,0);
  assert.equal((await f.prepare(editor)).ready,true);
  assert.equal((await f.prepare(editor)).ready,true);
  assert.equal(f.fetched.length,7);
  const paths=f.fetched.map(request=>new URL(request.url).pathname);
  assert.ok(paths.includes(editor.path+'device-crafting.js'));
  assert.ok(paths.every(path=>path.startsWith(editor.path)));
  assert.ok(f.fetched.every(req=>req.credentials==='omit' && req.redirect==='error'));
  f.offline();
  const shell=await (await f.request('/list/device/device%3Aabc')).text();
  assert.match(shell,/data-offline-editor/);
  assert.doesNotMatch(shell,/current_user|__ULTROS_BOOTSTRAP__|\.rkyv|device%3Aabc/);
  assert.equal((await f.request('/list/device/device:abc')).status,200);
  assert.equal((await f.request('/list?full=1')).type,'error');
  for(const path of paths)assert.equal((await f.request(path,'cors')).status,200);
  assert.equal(await f.request('/market-beta/device-items','cors'),undefined);
  assert.equal(await f.request('/list/21'),undefined);
  assert.equal((await f.request('/pkg/1bad1dea/device/secret.js','cors')).type,'error');
});

test('an interrupted editor update preserves both offline readers and never publishes a partial build',async()=>{
  const f=fixture();
  await f.prepare();
  await f.prepare(editor);
  const next={...editor,path:'/pkg/badcafe/device/'};
  f.failPut((_,key)=>key.endsWith(next.path+'device_lists_bg.wasm'));
  assert.equal((await f.prepare(next)).ready,false);
  f.offline();
  assert.match(await (await f.request('/list/device/device:abc')).text(),/1bad1dea/);
  assert.match(await (await f.request('/list/device/device:abc?full=1')).text(),/ultros\.123\.js/);
  const upgraded=fixture({entries:f.entries});
  assert.equal((await upgraded.prepare(next)).ready,true);
  assert.equal([...f.entries.keys()].filter(name=>name.startsWith('ultros-device-editor-v1-')).length,1);
  upgraded.offline();
  assert.match(await (await upgraded.request('/list/device/device:abc')).text(),/badcafe/);
  assert.match(await (await upgraded.request('/list')).text(),/ultros\.123\.js/);
});

test('a partially evicted editor does not claim to be available and is repaired on the next visit',async()=>{
  const f=fixture();
  assert.equal((await f.prepare(editor)).ready,true);
  const staged=[...f.entries].find(([name])=>name.startsWith('ultros-device-editor-v1-'))[1];
  staged.delete('https://ultros.test'+editor.path+'editor.js');
  f.offline();
  assert.equal((await f.request('/list')).type,'error');
  const next=fixture({entries:f.entries});
  assert.equal((await next.prepare(editor)).ready,true);
  assert.equal(next.fetched.length,7);
  next.offline();
  assert.match(await (await next.request('/list')).text(),/data-offline-editor/);
});

test('staging reuses HTTP cache for revisioned assets and reloads unversioned world_data', async () => {
  const f = fixture();
  f.manifest.assets.push('/static/startup/123/en.rkyv');
  assert.equal((await f.prepare()).ready, true);
  assert.ok(f.fetched.length >= 6);
  for (const request of f.fetched) {
    const pathname = new URL(request.url).pathname;
    assert.equal(request.credentials, 'omit', pathname);
    if (pathname === '/api/v1/world_data') {
      assert.equal(request.cache, 'reload', 'unversioned world_data must revalidate');
    } else {
      assert.equal(request.cache, 'default', `${pathname} should use HTTP cache`);
    }
  }
});

function resolveStaticRoute(rules, { path, method = 'GET', mode = 'cors' }) {
  const target = new URL(path, 'https://ultros.test').href;
  const base = 'https://ultros.test/service-worker.js';
  for (const rule of rules) {
    const c = rule.condition || {};
    if (c.requestMethod && c.requestMethod !== method) continue;
    if (c.requestMode && c.requestMode !== mode) continue;
    if (c.urlPattern) {
      const pattern = new URLPattern(c.urlPattern, base);
      if (!pattern.test(target)) continue;
    }
    return rule.source;
  }
  return 'fetch-event';
}

test('install registers Static Routing API rules that bypass network-only paths without breaking offline routes', async () => {
  const f = fixture();
  assert.equal(typeof f.listeners.install, 'function');
  let registered;
  let waited;
  f.listeners.install({
    addRoutes: async rules => { registered = rules; },
    waitUntil: promise => { waited = promise; },
  });
  await waited;
  assert.ok(Array.isArray(registered) && registered.length > 0);

  // Routes intercepted by the offline fetch handler MUST keep 'fetch-event'.
  for (const req of [
    { path: '/list', method: 'GET', mode: 'navigate' },
    { path: '/list?full=1', method: 'GET', mode: 'navigate' },
    { path: '/list/', method: 'GET', mode: 'navigate' },
    { path: '/list/device/device%3Aabc', method: 'GET', mode: 'navigate' },
    { path: '/list/device/device:abc?full=1', method: 'GET', mode: 'navigate' },
    { path: '/pkg/f4b41bf1/ultros_bg.wasm', method: 'GET', mode: 'cors' },
    { path: '/pkg/1bad1dea/device/editor.js', method: 'GET', mode: 'cors' },
    { path: '/static/data/123/en.rkyv', method: 'GET', mode: 'cors' },
    { path: '/static/startup/123/en.rkyv', method: 'GET', mode: 'cors' },
    { path: '/api/v1/world_data', method: 'GET', mode: 'cors' },
  ]) {
    assert.equal(
      resolveStaticRoute(registered, req),
      'fetch-event',
      `expected fetch-event for ${req.method} ${req.mode} ${req.path}`,
    );
  }

  // Pass-through paths MUST bypass the SW thread directly to 'network'.
  for (const req of [
    { path: '/', method: 'GET', mode: 'navigate' },
    { path: '/items?world=Gilgamesh', method: 'GET', mode: 'navigate' },
    { path: '/item/Gilgamesh/5057', method: 'GET', mode: 'navigate' },
    { path: '/flip-finder/Gilgamesh', method: 'GET', mode: 'navigate' },
    { path: '/list/123', method: 'GET', mode: 'navigate' },
    { path: '/list', method: 'GET', mode: 'cors' },
    { path: '/items', method: 'POST', mode: 'cors' },
    { path: '/api/v1/world_data', method: 'POST', mode: 'cors' },
    { path: '/api/v1/search?q=iron', method: 'GET', mode: 'cors' },
    { path: '/api/v1/current_user', method: 'GET', mode: 'cors' },
    { path: '/api/v1/list/123', method: 'GET', mode: 'cors' },
    { path: '/ws/live', method: 'GET', mode: 'cors' },
    { path: '/alerts/websocket', method: 'GET', mode: 'cors' },
    { path: '/auth/discord', method: 'GET', mode: 'navigate' },
    { path: '/login', method: 'GET', mode: 'navigate' },
    { path: '/logout', method: 'GET', mode: 'navigate' },
    { path: '/static/itemicon/5057?size=Small', method: 'GET', mode: 'no-cors' },
    { path: '/static/workspace.js?v=abc123', method: 'GET', mode: 'cors' },
    { path: '/static/workspace-icons.svg?v=abc123', method: 'GET', mode: 'no-cors' },
    { path: '/static/map/1.webp', method: 'GET', mode: 'no-cors' },
    { path: '/market-beta/preferences', method: 'POST', mode: 'cors' },
  ]) {
    assert.equal(
      resolveStaticRoute(registered, req),
      'network',
      `expected network bypass for ${req.method} ${req.mode} ${req.path}`,
    );
  }
});

test('install degrades safely when event.addRoutes is unsupported, throws, or rejects', async () => {
  const f = fixture();
  let waited = false;
  // Unsupported browser: no addRoutes property on InstallEvent.
  assert.doesNotThrow(() => {
    f.listeners.install({ waitUntil: () => { waited = true; } });
  });
  assert.equal(waited, false);

  // Synchronous throw from addRoutes must not fail install.
  assert.doesNotThrow(() => {
    f.listeners.install({
      addRoutes: () => { throw new TypeError('unsupported rule'); },
      waitUntil: () => { waited = true; },
    });
  });

  // Asynchronous rejection from addRoutes must be swallowed so install succeeds.
  let pending;
  f.listeners.install({
    addRoutes: () => Promise.reject(new TypeError('rejected rule')),
    waitUntil: promise => { pending = promise; },
  });
  assert.ok(pending, 'waitUntil should track async addRoutes');
  await assert.doesNotReject(pending);
});
