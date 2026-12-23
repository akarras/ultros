// Ultros Web Push service worker.
//
// Served from `/service-worker.js` (root scope) so notifications can land
// regardless of which page registered it. Backend wires the
// Service-Worker-Allowed: / response header so this is allowed.

// The push worker has origin-wide scope and claims tabs on activation.
// Visiting Lists prepares the offline cache. Without a
// prepared generation these fetch handlers remain network-only.
// Device-list offline support deliberately NEVER stores server-rendered HTML,
// current_user, account APIs, or market responses. The only navigation fallback
// is a generated anonymous client-rendered shell, prepared after a successful
// online load. Device documents remain primary data in their separate IndexedDB.
const GUEST_META = 'ultros-guest-offline-v2';
const GUEST_GENERATION_PREFIX = 'ultros-guest-offline-v2-generation-';
const GUEST_ACTIVE = '/__ultros_guest_offline_active__';
const GUEST_SHELL = '/__ultros_guest_offline_shell__';
// Canonical manifest a generation was staged from. It lives inside the
// immutable generation, so it is published by the same pointer swap as the
// shell and dependencies it describes; generations staged before this entry
// existed never match and are restaged once.
const GUEST_MANIFEST = '/__ultros_guest_offline_manifest__';
// Bump whenever the generated shell (HTML, bootstrap shape, labels) or the
// staging layout changes, so prepared generations are rebuilt by a new worker
// even when the client build is unchanged.
const GUEST_SHELL_VERSION = 1;

async function activeGuestGeneration() {
  const response = await (await caches.open(GUEST_META)).match(GUEST_ACTIVE);
  if (!response) return null;
  const name = await response.text();
  return name.startsWith(GUEST_GENERATION_PREFIX) ? name : null;
}

async function cachedGuestResource(request) {
  const read = async () => {
    const name = await activeGuestGeneration();
    // Never resurrect the previous non-transactional v1 cache: it may contain
    // mixed dependencies after an interrupted write.
    return name ? (await caches.open(name)).match(request) : undefined;
  };
  // Keep cleanup from deleting the chosen generation between pointer and body
  // reads. Existing cached support is still readable without the optional API.
  return self.navigator?.locks
    ? self.navigator.locks.request('ultros-guest-offline-prepare-v2', { mode: 'shared' }, read)
    : read();
}

async function pruneGuestGenerations(active) {
  const names = await caches.keys();
  await Promise.all(names.filter(name =>
    (name.startsWith(GUEST_GENERATION_PREFIX) && name !== active)
    || name === 'ultros-guest-offline-v1').map(name => caches.delete(name)));
}

async function prepareGuestOffline(message) {
  // WorkerNavigator exposes the same origin-scoped Web Locks API as windows.
  // A lock spans old/new worker instances as well as competing page requests;
  // an in-memory queue alone cannot protect cleanup during worker replacement.
  // Unsupported browsers keep any existing generation and report not-ready.
  if (!self.navigator?.locks) throw new Error('Offline preparation requires Web Locks');
  // Validate before taking the lock or touching the network.
  const manifest = guestManifest(message);
  return self.navigator.locks.request('ultros-guest-offline-prepare-v2', async () => {
    const active = await activeGuestGeneration();
    await pruneGuestGenerations(active);
    // Every Lists visit asks again; an identical complete generation is reused
    // instead of re-downloading the whole client (wasm included) each time.
    if (active && await guestGenerationMatches(active, manifest)) return;
    return stageGuestOffline(manifest);
  });
}

// Validates the page's manifest and reduces it to a canonical form: equal sets
// of assets in any order, and any unsupported language (normalized to en),
// produce the same key.
function guestManifest(message) {
  const { js, wasm, css } = message;
  for (const [value, suffix] of [[js, '.js'], [wasm, '.wasm'], [css, '.css']]) {
    if (typeof value !== 'string' || !publicGuestAsset(value)
      || !new URL(value, self.location.origin).pathname.startsWith('/pkg/')
      || !value.endsWith(suffix)) throw new Error('Invalid offline build manifest');
  }
  if (!Array.isArray(message.assets) || message.assets.length > 256
    || !message.assets.every(value => typeof value === 'string' && publicGuestAsset(value))) {
    throw new Error('Invalid offline asset manifest');
  }
  const paths = [...new Set([...message.assets, js, wasm, css,
    '/api/v1/world_data'])].sort();
  const lang = /^(en|ja|de|fr|cn|ko|tc)$/.test(message.lang) ? message.lang : 'en';
  const key = JSON.stringify({ shell: GUEST_SHELL_VERSION, lang, js, wasm, css, paths });
  return { js, wasm, css, lang, paths, key };
}

// Reuse requires the exact canonical manifest plus the shell and every
// dependency still present, so a partially evicted generation is restaged.
// world_data is deliberately part of the immutable generation: world topology
// is refreshed whenever the build, language or shell version changes, not on
// every visit (it changes far less often than deployments).
async function guestGenerationMatches(name, manifest) {
  if (!await caches.has(name)) return false;
  const cache = await caches.open(name);
  const stored = await cache.match(GUEST_MANIFEST);
  if (!stored || await stored.text() !== manifest.key) return false;
  for (const path of [GUEST_SHELL, ...manifest.paths]) {
    if (!await cache.match(path)) return false;
  }
  return true;
}

function publicGuestAsset(value) {
  const url = new URL(value, self.location.origin);
  if (url.origin !== self.location.origin || url.search || url.hash) return false;
  return /^\/pkg\/.+\.(?:js|mjs|wasm|css)$/.test(url.pathname)
    || /^\/static\/(?:data|startup)\/[^/]+\/(?:en|ja|de|fr|cn|ko|tc)\.rkyv$/.test(url.pathname)
    || url.pathname === '/api/v1/world_data';
}

function guestNavigation(pathname) {
  return pathname === '/list' || pathname === '/list/'
    || /^\/list\/device\/[^/]+\/?$/.test(pathname);
}

function scriptJson(value) {
  return JSON.stringify(value).replace(/</g, '\\u003c');
}

// This shell must render before WASM (and leptos-i18n) can load.
const guestShellLabels = {
  "en": [
    "Device lists · Ultros",
    "Opening device lists…",
    "Could not open offline lists. Reconnect and reopen Lists to refresh offline support. Your saved lists remain on this device."
  ],
  "de": [
    "Gerätelisten · Ultros",
    "Gerätelisten werden geöffnet…",
    "Offline-Listen konnten nicht geöffnet werden. Stelle die Verbindung wieder her und öffne Listen erneut. Deine gespeicherten Listen bleiben auf diesem Gerät."
  ],
  "fr": [
    "Listes locales · Ultros",
    "Ouverture des listes locales…",
    "Impossible d’ouvrir les listes hors ligne. Reconnectez-vous et rouvrez Listes pour actualiser le mode hors ligne. Vos listes restent sur cet appareil."
  ],
  "ja": [
    "端末のリスト · Ultros",
    "端末のリストを開いています…",
    "オフラインのリストを開けませんでした。接続を回復してリストを開き直してください。保存済みリストはこの端末に残っています。"
  ],
  "cn": [
    "设备列表 · Ultros",
    "正在打开设备列表…",
    "无法打开离线列表。请重新联网并打开列表以更新离线支持。已保存的列表仍在此设备上。"
  ],
  "ko": [
    "기기 목록 · Ultros",
    "기기 목록 여는 중…",
    "오프라인 목록을 열 수 없습니다. 인터넷에 연결하고 목록을 다시 열어 오프라인 지원을 갱신하세요. 저장된 목록은 이 기기에 남아 있습니다."
  ],
  "tc": [
    "裝置清單 · Ultros",
    "正在開啟裝置清單…",
    "無法開啟離線清單。請重新連線並開啟清單以更新離線支援。已儲存的清單仍在此裝置上。"
  ]
};

// Content-hashed build assets (/pkg/...) and pack-versioned game data
// (/static/data/<ver>/..., /static/startup/<ver>/...) are immutable in release
// (and `no-cache` in debug), so `default` lets the browser reuse its HTTP
// cache instead of re-downloading ~5 MB on first preparation. Keep `reload`
// for the unversioned world_data bootstrap JSON so each staged generation
// refreshes world topology from the network.
function guestFetchCacheMode(path) {
  const url = new URL(path, self.location.origin);
  return url.pathname === '/api/v1/world_data' ? 'reload' : 'default';
}

async function stageGuestOffline({ js, wasm, css, lang, paths, key }) {
  // Fetch without cookies even when preparation starts in a signed-in tab.
  // Do not publish the shell until every required resource has been saved.
  const responses = await Promise.all(paths.map(async path => {
    const response = await fetch(new Request(new URL(path, self.location.origin), {
      credentials: 'omit', cache: guestFetchCacheMode(path),
    }));
    if (!response.ok || response.redirected) throw new Error('Offline resource unavailable');
    return [path, response];
  }));
  const worlds = await responses.find(([path]) => path === '/api/v1/world_data')[1].clone().json();
  const bootstrap = { world_data: worlds, region: '', current_user: null };
  const [title, opening, failed] = guestShellLabels[lang];
  // All dynamic HTML attributes are restricted to a locale or emitted by DOM JS.
  const html = `<!doctype html><html lang="${lang}" translate="no" data-theme="dark" data-palette="ultros"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>${title}</title><script>window.__ULTROS_OFFLINE_GUEST__=true;window.__ULTROS_BOOTSTRAP__=${scriptJson(bootstrap)};</script><script type="module">const style=document.createElement('link');style.rel='stylesheet';style.href=${scriptJson(css)};document.head.append(style);try {const app=await import(${scriptJson(js)});await app.default({module_or_path:${scriptJson(wasm)}});app.hydrate();}catch(error){document.body.textContent=${scriptJson(failed)};}</script></head><body class="notranslate"><p id="offline-boot-status">${opening}</p></body></html>`;
  const generation = GUEST_GENERATION_PREFIX + self.crypto.randomUUID();
  const cache = await caches.open(generation);
  let published = false;
  try {
    // Sequential writes ensure there are no pending puts when failed staging
    // is deleted. The published generation is never modified in place.
    for (const [path, response] of responses) await cache.put(path, response);
    await cache.put(GUEST_MANIFEST, new Response(key));
    await cache.put(GUEST_SHELL, new Response(html, {
      headers: { 'Content-Type': 'text/html; charset=utf-8', 'Cache-Control': 'no-store' },
    }));
    // Cache.put replaces this one response atomically. Quota/termination before
    // publication leaves the old pointer and every old dependency untouched.
    await (await caches.open(GUEST_META)).put(GUEST_ACTIVE, new Response(generation));
    published = true;
    // Cleanup failure must not turn a successfully published generation into a
    // reported failure. The next locked preparation also prunes abandoned work.
    await pruneGuestGenerations(generation).catch(() => {});
  } finally {
    if (!published) await caches.delete(generation).catch(() => {});
  }
}

// A separate generation for the standalone list editor. Only the following
// public build files may be staged. No list data, app responses, personal
// themes, search results or prices enter this cache.
const DEVICE_FILES=['editor.js','device-view.js','device-crafting.js','device_lists.js','device_lists_bg.wasm','guest-list-store.mjs','workspace.css'];
const DEVICE_ACTIVE='/__ultros_device_editor__';
const DEVICE_PREFIX='ultros-device-editor-v1-';
const DEVICE_DIR=/^\/pkg\/[a-f0-9]{7,64}\/device\/$/;
const DEVICE_LOCK='ultros-device-editor';
function normalizeSwLocale(raw){
  if(!raw || typeof raw!=='string')return null;
  const trimmed=raw.trim().toLowerCase().replace(/_/g,'-');
  if(/^(en|ja|de|fr|cn|ko|tc)$/.test(trimmed))return trimmed;
  const parts=trimmed.split('-');
  if(parts[0]==='zh'){
    if(parts.includes('hant') || parts.some(p=>p==='tw'||p==='hk'||p==='mo'))return 'tc';
    return 'cn';
  }
  return /^(en|ja|de|fr|cn|ko|tc)$/.test(parts[0]) ? parts[0] : null;
}
async function editorLocale(active){
  try{
    const cookie=await self.cookieStore?.get?.('i18n_pref_locale');
    const fromCookie=normalizeSwLocale(cookie?.value);
    if(fromCookie)return fromCookie;
  }catch{}
  const fromActive=normalizeSwLocale(active?.lang);
  if(fromActive)return fromActive;
  try{
    const gen=await activeGuestGeneration();
    if(gen && await caches.has(gen)){
      const stored=await (await caches.open(gen)).match(GUEST_MANIFEST);
      const parsed=stored ? JSON.parse(await stored.text()) : null;
      const fromManifest=normalizeSwLocale(parsed?.lang);
      if(fromManifest)return fromManifest;
    }
  }catch{}
  return normalizeSwLocale(self.navigator?.language) || 'en';
}
async function activeEditor(){
  const ref=await (await caches.open(GUEST_META)).match(DEVICE_ACTIVE);
  if(!ref)return;
  const value=await ref.json().catch(()=>null);
  if(!value)return;
  const {generation,path,lang}=value;
  if(typeof path!=='string' || !DEVICE_DIR.test(path) || typeof generation!=='string' || !generation.startsWith(DEVICE_PREFIX))return;
  return {generation,path,lang,cache:await caches.open(generation)};
}
async function stageEditor(path,lang){
  if(!self.navigator?.locks || typeof path!=='string' || !DEVICE_DIR.test(path))throw new Error('Invalid editor build');
  const normalizedLang=normalizeSwLocale(lang);
  return self.navigator.locks.request(DEVICE_LOCK,async()=>{
    const active=await activeEditor();
    // Reap abandoned staging attempts before allocating more space.
    for(const name of await caches.keys()){
      if(name.startsWith(DEVICE_PREFIX) && name!==active?.generation)await caches.delete(name);
    }
    if(active?.path===path && (await Promise.all(DEVICE_FILES.map(file=>active.cache.match(path+file)))).every(Boolean)){
      if(normalizedLang && active.lang!==normalizedLang){
        await (await caches.open(GUEST_META)).put(DEVICE_ACTIVE,new Response(JSON.stringify({generation:active.generation,path,lang:normalizedLang})));
      }
      return;
    }
    const generation=DEVICE_PREFIX+self.crypto.randomUUID();
    const cache=await caches.open(generation);
    try{
      for(const name of DEVICE_FILES){
        const response=await fetch(path+name,{credentials:'omit',redirect:'error'});
        const expected=name.endsWith('.wasm')?'application/wasm':name.endsWith('.css')?'text/css':'javascript';
        if(!response.ok || !response.headers.get('content-type')?.includes(expected))throw new Error('Missing editor asset');
        await cache.put(path+name,response);
      }
      const meta=normalizedLang ? {generation,path,lang:normalizedLang} : {generation,path};
      await (await caches.open(GUEST_META)).put(DEVICE_ACTIVE,new Response(JSON.stringify(meta)));
    }catch(error){await caches.delete(generation);throw error;}
    // A cleanup error cannot invalidate a successful publish.
    await caches.keys().then(names=>Promise.all(names.filter(name=>name.startsWith(DEVICE_PREFIX) &&
      name!==generation).map(name=>caches.delete(name)))).catch(()=>{});
  });
}
async function cachedEditor(request){
  const read=async()=>{
    const active=await activeEditor();
    if(!active)return;
    const {cache,path}=active;
    if(request)return cache.match(request);
    if(!(await Promise.all(DEVICE_FILES.map(file=>cache.match(path+file)))).every(Boolean))return;
    const loc=await editorLocale(active);
    const bcp47=loc==='cn'?'zh-Hans':loc==='tc'?'zh-Hant':loc;
    const [title,opening]=guestShellLabels[loc];
    const heading=loc==='en'?'Device list':title.split(' · ')[0];
    const status=loc==='en'?'Opening local storage…':opening;
    const html=`<!doctype html><html lang="${bcp47}" data-locale="${loc}" data-theme="dark"><head><meta charset="utf-8">
      <meta name="viewport" content="width=device-width, initial-scale=1">
      <title>${title}</title><link rel="stylesheet" href="${path}workspace.css">
      <script type="module" src="${path}editor.js"></script></head>
      <body class="app-shell tc-offline"><main id="ultros-workspace"><div id="tc-page">
      <section id="tc-device" data-offline-editor><h1>${heading}</h1><p role="status">${status}</p></section>
      </div></main></body></html>`;
    return new Response(html,{headers:{'Content-Type':'text/html; charset=utf-8','Cache-Control':'no-store'}});
  };
  return self.navigator?.locks ? self.navigator.locks.request(DEVICE_LOCK,{mode:'shared'},read) : read();
}

self.addEventListener('message', event => {
  if(event.data?.type==='ULTROS_PREPARE_DEVICE_EDITOR'){
    event.waitUntil(stageEditor(event.data.path, event.data.lang).then(async()=>{
      await self.skipWaiting();
      event.ports?.[0]?.postMessage({ready:true});
    },()=>event.ports?.[0]?.postMessage({ready:false})));
    return;
  }
  if (event.data?.type !== 'ULTROS_PREPARE_GUEST_OFFLINE') return;
  event.waitUntil(prepareGuestOffline(event.data).then(
    async () => {
      await self.skipWaiting();
      event.ports?.[0]?.postMessage({ ready: true });
    },
    () => event.ports?.[0]?.postMessage({ ready: false }),
  ));
});

// Static Routing API rules evaluated in order on browsers that support
// `InstallEvent.addRoutes`. Only the narrow set of offline-capable guest list
// navigations and explicitly staged public assets wake the fetch listener;
// every other same-origin request (pages, Topcoat POSTs, /api/*, /ws/*,
// /alerts/websocket, /auth/*, /login, /logout, /static/itemicon/*,
// /static/workspace*, etc.) bypasses the worker thread directly to network.
const STATIC_ROUTES = [
  { condition: { urlPattern: '/list', requestMethod: 'GET', requestMode: 'navigate' }, source: 'fetch-event' },
  { condition: { urlPattern: '/list/', requestMethod: 'GET', requestMode: 'navigate' }, source: 'fetch-event' },
  { condition: { urlPattern: '/list/device/*', requestMethod: 'GET', requestMode: 'navigate' }, source: 'fetch-event' },
  { condition: { urlPattern: '/pkg/*', requestMethod: 'GET' }, source: 'fetch-event' },
  { condition: { urlPattern: '/static/data/*', requestMethod: 'GET' }, source: 'fetch-event' },
  { condition: { urlPattern: '/static/startup/*', requestMethod: 'GET' }, source: 'fetch-event' },
  { condition: { urlPattern: '/api/v1/world_data', requestMethod: 'GET' }, source: 'fetch-event' },
  { condition: { urlPattern: '/*' }, source: 'network' },
];

self.addEventListener('install', event => {
  if (typeof event.addRoutes !== 'function') return;
  try {
    const registration = event.addRoutes(STATIC_ROUTES);
    if (registration && typeof registration.catch === 'function') {
      event.waitUntil(registration.catch(() => {}));
    }
  } catch (_) {}
});

self.addEventListener('activate', event => {
  event.waitUntil(self.clients.claim());
});

self.addEventListener('fetch', event => {
  const request = event.request;
  const url = new URL(request.url);
  if (request.method !== 'GET' || url.origin !== self.location.origin) return;
  if (request.mode === 'navigate' && guestNavigation(url.pathname)) {
    event.respondWith(fetch(request).catch(async () => {
      const preferDevice = url.searchParams.get('full')!=='1' &&
        /^\/list\/device\/device(?::|%3a)[a-f0-9-]+\/?$/i.test(url.pathname);
      const cached = (preferDevice && await cachedEditor()) || await cachedGuestResource(GUEST_SHELL) ||
        (url.searchParams.get('full')!=='1' && await cachedEditor());
      return cached || Response.error();
    }));
  } else if (publicGuestAsset(url.href)) {
    // Public files still use the network online so a deployment is not pinned
    // to an old build. Only explicitly prepared assets are fallback candidates.
    event.respondWith(fetch(request).catch(async () => {
      const cached = (url.pathname.includes('/device/') && await cachedEditor(request)) ||
        await cachedGuestResource(request);
      return cached || Response.error();
    }));
  }
});

self.addEventListener('push', (event) => {
  if (!event.data) return;
  let data;
  try {
    data = event.data.json();
  } catch (_e) {
    data = { title: 'Ultros', body: event.data.text() };
  }
  const title = data.title || 'Ultros';
  const options = {
    body: data.body || '',
    icon: '/static/android-chrome-192x192.png',
    badge: '/static/favicon-32x32.png',
    data: { url: data.url || '/alerts' },
  };
  // The server sets one topic per alert rule (the same string it sends as the
  // push service's `Topic` header). Reusing it as the tag makes a newer
  // notification for that rule replace the one already on screen instead of
  // stacking beside it, so a burst of pushes collapses to one toast per rule.
  if (typeof data.topic === 'string' && data.topic) options.tag = data.topic;
  event.waitUntil(self.registration.showNotification(title, options));
});

self.addEventListener('notificationclick', (event) => {
  event.notification.close();
  const requestedUrl = (event.notification.data && event.notification.data.url) || '/alerts';
  const requestedTarget = new URL(requestedUrl, self.location.origin);
  const target = requestedTarget.origin === self.location.origin
    ? requestedTarget
    : new URL('/alerts', self.location.origin);
  event.waitUntil(
    clients.matchAll({ type: 'window', includeUncontrolled: true }).then(async (wins) => {
      const exactMatch = wins.find((win) => win.url === target.href);
      if (exactMatch && 'focus' in exactMatch) return exactMatch.focus();

      // Installed/mobile app contexts often reuse their one existing window.
      // Explicitly navigate that client so focusing it does not leave the user
      // on whichever page happened to be open when the notification arrived.
      const appWindow = wins.find((win) => new URL(win.url).origin === target.origin);
      if (appWindow && 'navigate' in appWindow) {
        const navigated = await appWindow.navigate(target.href);
        const windowToFocus = navigated || appWindow;
        if ('focus' in windowToFocus) return windowToFocus.focus();
      }

      return clients.openWindow(target.href);
    })
  );
});
