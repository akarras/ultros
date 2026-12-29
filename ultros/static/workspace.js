// The server owns data, links and forms. Enhancements never parse user
// content as markup. Editors keep their existing Leptos event handlers.
const one = (selector, root = document) => root.querySelector(selector);
const all = (selector, root = document) => [...root.querySelectorAll(selector)];
const revision = new URL(import.meta.url).search;
const pageLocale = () => {
    const raw = (document.documentElement?.dataset?.locale || document.documentElement?.lang || 'en').trim().toLowerCase().replace(/_/g, '-');
    if (raw === 'zh-hans' || raw.startsWith('zh-cn') || raw === 'zh') return 'cn';
    if (raw === 'zh-hant' || raw.startsWith('zh-tw') || raw.startsWith('zh-hk') || raw.startsWith('zh-mo')) return 'tc';
    const base = raw.split('-')[0];
    return ['en', 'ja', 'de', 'fr', 'cn', 'ko', 'tc'].includes(base) ? base : 'en';
};
const t = (key, fallback, vars) => (globalThis.__ultrosI18n?.t && globalThis.__ultrosI18n.locale?.() !== 'en')
    ? globalThis.__ultrosI18n.t(key, vars, fallback) : fallback;
let i18nLoaded = false;
function syncI18n() {
    if (pageLocale() !== 'en') {
        i18nLoaded = true;
        import('./workspace-i18n.js' + revision).then(m => m.loadStrings(revision)).catch(() => {});
    } else if (i18nLoaded) {
        globalThis.__ultrosI18n?.loadStrings?.(revision)?.catch?.(() => {});
    }
}
function controlUrl(name) {
    const u = new URL('./workspace-controls/' + name + '.html' + revision, import.meta.url);
    const loc = pageLocale();
    if (loc !== 'en') u.searchParams.set('lang', loc);
    return u;
}
const places = ()=>import('./workspace-locations.js' + revision);
const state = () => import('./workspace-runtime.js' + revision);
// Show the result of a save in place, or load it if the runtime cannot.
const visit = href => state().then(runtime => runtime.visit(href))
    .catch(() => href ? location.assign(href) : location.reload());
async function dialogControl(name) {
    const [runtime,response] = await Promise.all([
        state(), fetch(controlUrl(name), {redirect:'error'}),
    ]);
    return {runtime, template:await runtime.template(response, 'tc-' + name)};
}

function el(tag, text, className) {
    const node = document.createElement(tag);
    node.textContent = text;
    if (className) node.className = className;
    return node;
}
function link(href, title) {
    const a = el('a', title);
    a.href = href;
    return a;
}
function read(key) {
    try { return JSON.parse(localStorage.getItem(key)); } catch { return null; }
}
function storageSet(key, value) {
    try { localStorage.setItem(key, JSON.stringify(value)); } catch { /* Storage is optional. */ }
}
const THEME_BG = Object.assign(Object.create(null), {
    ultros: { dark: '#100c19', light: '#f7f5fb' },
    violet: { dark: '#100c19', light: '#f7f5fb' },
    maelstrom: { dark: '#10151c', light: '#f5f6f8' },
    'twin-adder': { dark: '#0d1813', light: '#f8f7ee' },
    emerald: { dark: '#0d1813', light: '#f8f7ee' },
    ascian: { dark: '#130d13', light: '#f8f4f4' },
    rose: { dark: '#130d13', light: '#f8f4f4' },
    ishgard: { dark: '#0d151f', light: '#f4f7fa' },
    sky: { dark: '#0d151f', light: '#f4f7fa' },
    crystarium: { dark: '#131024', light: '#f7f4fb' },
    sharlayan: { dark: '#0e1522', light: '#faf8f0' },
    tuliyollal: { dark: '#1c1311', light: '#fbf4e9' },
    'immortal-flames': { dark: '#171411', light: '#f7f3ed' },
    uldah: { dark: '#1b151b', light: '#faf5eb' },
    amber: { dark: '#1b151b', light: '#faf5eb' },
    limsa: { dark: '#0c1921', light: '#f3f9fa' },
    teal: { dark: '#0c1921', light: '#f3f9fa' },
    garlemald: { dark: '#14171b', light: '#f3f4f5' },
});
function shortcuts(find, signal) {
    // These two links live in the shared Classic shell. Only opt them in
    // on pages where Topcoat owns navigation.
    if (one('#tc-runtime')) {
        for (const a of all('.side-nav-brand-link[href="/"], .mobile-bar a[href="/items"]')) a.dataset.topcoatLink ||= 'intent';
    }
    const focus = () => { find.focus(); find.select(); };
    document.addEventListener('keydown', event => {
        if (event.isComposing || event.altKey || event.defaultPrevented || event.target.closest('dialog[open]')) return;
        const command = event.metaKey || event.ctrlKey;
        if ((command && event.key.toLowerCase() === 'k') ||
            (!command && event.key === '/' && !event.target.closest('input,select,textarea,[contenteditable]'))) {
            event.preventDefault();
            focus();
        }
    }, {signal});
    one('.side-nav-item-hero')?.addEventListener('click', focus, {signal});
    const shell = one('.app-shell');
    const aside = one('.side-nav', shell);
    one('.side-nav-collapse', aside)?.addEventListener('click', event => {
        const collapsed = shell.classList.toggle('app-shell-collapsed');
        event.currentTarget.setAttribute('aria-pressed', String(collapsed));
        document.cookie = 'side_nav_collapsed=' + collapsed + '; Path=/; Max-Age=31536000; SameSite=Lax' +
            (location.protocol === 'https:' ? '; Secure' : '');
    }, {signal});
    mobileMenu(shell, aside, focus, signal);
}
function mobileMenu(shell, aside, focus, signal) {
    all('.mobile-bar-slot')[1]?.addEventListener('click', focus, {signal});
    const menu = one('.mobile-bar button');
    if (!menu) return;
    menu.setAttribute('aria-haspopup','dialog');
    menu.setAttribute('aria-controls','tc-mobile-nav');
    let drawer;
    menu.addEventListener('click', () => {
        if (!drawer) {
            drawer = el('dialog', '', 'tc-nav-dialog');
            drawer.id = 'tc-mobile-nav';
            drawer.setAttribute('aria-label', t('menu', 'Site navigation'));
            const close = el('button', '× ' + t('close', 'Close menu'));
            close.type = 'button';
            drawer.append(close);
            shell.append(drawer);
            signal.addEventListener('abort', () => {
                if (drawer.contains(aside)) shell.prepend(aside);
                drawer.remove();
            }, {once:true});
            close.addEventListener('click', () => drawer.close(), {signal});
            drawer.addEventListener('close', () => {
                menu.setAttribute('aria-expanded','false');
                shell.insertBefore(aside, one('main', shell));
            }, {signal});
            drawer.addEventListener('click', e => {
                if (e.target.closest('.side-nav-item-hero')) {
                    drawer.close();
                    focus();
                } else if (e.target === drawer && e.clientX > drawer.getBoundingClientRect().right) drawer.close();
            }, {signal});
            matchMedia('(min-width: 1024px)').addEventListener('change', e => {
                if (e.matches && drawer.open) drawer.close();
            }, {signal});
        }
        drawer.append(aside);
        drawer.showModal();
        menu.setAttribute('aria-expanded','true');
    }, {signal});
}

function appearance(signal) {
    const menu = one('#tc-appearance');
    if (!menu) return;
    const root = document.documentElement;
    const system = matchMedia('(prefers-color-scheme: dark)');
    const mode = one('#tc-theme-mode');
    const palette = one('#tc-theme-palette');
    const settings = one('#tc-preferences #appearance');
    let colorFrame = 0;
    signal?.addEventListener('abort', () => { if (colorFrame) cancelAnimationFrame(colorFrame); }, {once:true});
    const apply = (changedByUser = false) => {
        if (settings) {
            if (settings.elements.mode.value !== mode.value) settings.elements.mode.value = mode.value;
            if (settings.elements.palette.value !== palette.value) settings.elements.palette.value = palette.value;
        }
        const nextPalette = palette.value;
        const nextTheme = mode.value === 'system' ? (system.matches ? 'dark' : 'light') : mode.value;
        const changed = root.dataset.palette !== nextPalette || root.dataset.theme !== nextTheme;
        if (root.dataset.palette !== nextPalette) root.dataset.palette = nextPalette;
        if (root.dataset.theme !== nextTheme) root.dataset.theme = nextTheme;
        const meta = document.querySelector('meta[name="theme-color"]');
        if (meta) {
            const bg = THEME_BG[nextPalette]?.[nextTheme];
            if (bg) {
                if (meta.content !== bg) meta.content = bg;
            } else if (changed || changedByUser || !meta.content) {
                if (colorFrame) cancelAnimationFrame(colorFrame);
                colorFrame = requestAnimationFrame(() => {
                    colorFrame = 0;
                    if (signal?.aborted) return;
                    const computed = getComputedStyle(root).getPropertyValue('--color-background').trim();
                    if (computed && meta.content !== computed) meta.content = computed;
                });
            }
        }
    };
    let current = document.cookie.match(/(?:^|;\s*)theme_mode=([^;]+)/)?.[1];
    try { current = localStorage.getItem('theme.mode') || current; } catch { /* optional */ }
    const initialMode = current === 'system' ? current : root.dataset.theme;
    if (mode.value !== initialMode) mode.value = initialMode;
    if (palette.value !== root.dataset.palette) palette.value = root.dataset.palette;
    menu.hidden = false;
    apply(false);
    system.addEventListener('change', () => apply(true), {signal});
    const save = () => {
        apply(true);
        for (const [key,value] of [['mode',mode.value],['palette',palette.value]]) {
            try { localStorage.setItem('theme.' + key, value); } catch { /* cookies still work */ }
            document.cookie = 'theme_' + key + '=' + encodeURIComponent(value) + '; Path=/; SameSite=Lax; Max-Age=31536000' +
                (location.protocol === 'https:' ? '; Secure' : '');
        }
        if (settings) one('#tc-theme-status').textContent = t('saved', 'Appearance saved');
    };
    menu.addEventListener('change',save, {signal});
    if (settings) {
        one('button[type=submit]',settings).hidden = true;
        settings.addEventListener('change',()=>{
            mode.value = settings.elements.mode.value;
            palette.value = settings.elements.palette.value;
            save();
        }, {signal});
    }
    document.addEventListener('pointerdown', e => { if (!menu.contains(e.target)) menu.open = false; }, {signal});
    document.addEventListener('keydown', e => {
        if (menu.open && e.key === 'Escape') {
            menu.open = false;
            one('summary',menu).focus();
        }
    }, {signal});
}

// On first focus start the immutable index alongside the search module.
// The module caches the parsed index across visits. Share an in-flight read
// too, even when a navigation replaces the input before the import finishes.
let searchDownload;
function suggestions(find, signal, prefetch) {
    let ready, api, pending;
    function load() {
        if (ready) return ready;
        const module = import('./workspace-search.js' + revision);
        const url = find.dataset.searchIndex;
        if (url && searchDownload?.url !== url) {
            const response = fetch(url, {credentials:'omit', referrerPolicy:'no-referrer'}).catch(() => null);
            searchDownload = {url, response};
        }
        const index = searchDownload?.response;
        ready = module.then(({setup}) => {
            if (signal.aborted) return null;
            api = setup(find, state, signal, index, prefetch);
            return api;
        }).catch(() => { ready = null; return null; }); // Native GET still works.
        return ready;
    }
    function update(text) {
        if (!text && !pending && !api) return;
        pending = text;
        if (api) {
            if (!text) api.hide();
            else api.search(text);
            return;
        }
        const typedAt = performance.now();
        load().then(panel => {
            if (!panel || signal.aborted || pending !== text) return;
            if (!text) panel.hide();
            else panel.search(text, performance.now() - typedAt);
        });
    }
    const warm = () => {
        load();
        const text = find.value.trim();
        if (text.length >= 2) update(text);
    };
    const input = e => {
        const text = find.value.trim();
        update(!e.isComposing && text.length >= 2 ? text : '');
    };
    const cancelSearch = one('.tc-search-cancel', find.form);
    cancelSearch?.addEventListener('click', () => {
        find.value = '';
        update('');
        find.blur();
    }, {signal});
    find.addEventListener('focus', warm, {signal});
    find.addEventListener('input', input, {signal});
    find.addEventListener('compositionend', input, {signal});
    find.addEventListener('keydown', e => { if (e.key === 'Escape' && !e.isComposing) update(''); }, {signal});
    const outside = e => { if (!find.form.contains(e.target)) update(''); };
    document.addEventListener('focusin', outside, {signal});
    document.addEventListener('pointerdown', outside, {signal});
    addEventListener('pagehide', () => update(''), {signal});
    if (document.activeElement === find) warm();
}

// A row's menu closes like a native one. Without this file it still opens and
// closes from its own button.
function rowMenus(signal) {
    const shut = except => {
        for (const menu of all('.tc-menu[open]')) if (!menu.contains(except)) menu.open = false;
    };
    document.addEventListener('pointerdown', e => shut(e.target), {signal});
    document.addEventListener('focusin', e => shut(e.target), {signal});
    document.addEventListener('keydown', e => {
        const menu = e.key === 'Escape' && document.activeElement?.closest('.tc-menu[open]');
        if (!menu) return;
        menu.open = false;
        one('summary', menu).focus();
    }, {signal});
}

function lists(signal) {
    const menu = one('.tc-dock');
    const viewer = one('.tc-tools').dataset.viewer;
    // A snapshot can survive a failed index write. Authorize only the
    // exact bytes checked on this page, and reread the keys before edits.
    const verified = new Map();
    function pendingLocalEdits() {
        try {
            const saved = JSON.parse(localStorage.getItem('ultros.listdoc.index.v1.' + viewer))?.lists;
            return id => {
                const key = viewer + '.' + id;
                try {
                    if (localStorage.getItem('ultros.listdoc.write-paused.v1.' + key) === '1') return true;
                    const copy = localStorage.getItem('ultros.listdoc.v1.' + key);
                    return copy === null ? !!saved?.[id]?.has_snapshot : verified.get(String(id)) !== copy;
                } catch { return true; }
            };
        } catch { return () => true; }
    }
    async function checkCopies(lists,doc) {
        const bundle = one('.tc-tools').dataset.device;
        if (!viewer || !bundle) return;
        const ids = lists.map(String).filter(pendingLocalEdits());
        if (!ids.length) return;
        try {
            const {verify} = await import('./workspace-copies.js' + revision);
            await verify({ids,doc,bundle,viewer,verified});
        } catch { /* The unstamped copies remain in the recovery editor. */ }
    }
    function guardProject(form,notice) {
        if (!form) return;
        const submit = one('button[type=submit]',form);
        let checking = false;
        form.addEventListener('submit', async event => {
            const id = form.elements.list.value;
            if (checking) { event.preventDefault(); return; }
            if (!pendingLocalEdits()(id)) { submit.disabled=true; return; }
            event.preventDefault();
            submit.disabled = checking = true;
            notice.textContent = 'Checking your saved copy…';
            await checkCopies([id]);
            submit.disabled = checking = false;
            notice.textContent = '';
            if (form.elements.list.value !== id) return;
            if (!pendingLocalEdits()(id)) form.requestSubmit(submit);
            else notice.replaceChildren('This list has local changes. ',link('/list/'+id+'?full=1','Sync the list first.'));
        }, {signal});
        addEventListener('pageshow',()=>{submit.disabled=false;}, {signal});
    }
    guardProject(one('#tc-manage-list'),one('#tc-manage-list output'));
    if (one('#tc-set')) {
        guardProject(one('#tc-set-save form[method=post]'),one('#tc-set-status'));
        if (one('#tc-set-owned')) Promise.all([import('./workspace-gear.js'+revision),state()])
            .then(([{enable},runtime])=>{ if (!signal.aborted) enable({one,all,revision,signal},runtime); })
            .catch(()=>{ /* Server-rendered prices remain available. */ });
    }
    if (one('#tc-plan')) {
        const note=one('#tc-plan-message');
        guardProject(one('#tc-plan-save form[method=post]'),note);
        Promise.all([import('./workspace-plan.js'+revision),state()])
            .then(([{enable},runtime])=>{ if (!signal.aborted) enable({one,all,el,revision,lifetime:signal},runtime); })
            .catch(()=>{note.textContent='Private planning is unavailable. Use the public plan or Classic view.';});
    }
    if(one('.tc-tools').dataset.device) {
        const destination=one('[data-craft-request]');
        if(destination)import('./workspace-project.js'+revision)
            .then(({deviceTarget})=>{ if (!signal.aborted) deviceTarget({one,el},destination,one('.tc-tools').dataset.device); })
            .catch(()=>{ /* Keep the full editor link if local storage is unavailable. */ });
    }
    const here = location.pathname.match(/^\/list\/(?:device\/device(?:%3a|:)[\w-]+|\d+)$/i);
    if (here) storageSet('ultros.workspace.active.' + (viewer || 'device'), here[0].replace('device:','device%3A'));
    function load() {
        menu.removeEventListener('toggle', load);
        import('./workspace-lists.js' + revision).then(({enableLists}) => {
            if (!signal.aborted) return enableLists({one, all, el, link, read, storageSet, pendingLocalEdits, checkCopies, revision, tabStrip, visit, signal});
        }).catch(() => {
            if (!signal.aborted) one('#tc-lists').textContent = 'Lists unavailable. Open Manage lists to retry.';
        });
    }
    if (menu.open || one('#tc-devices, #tc-shopping, #tc-project')) load();
    else menu.addEventListener('toggle', load, {signal});
    const slot = one('#tc-add-slot');
    if (slot) {
        let picker;
        registerListActions(signal, (items,title)=>{
            picker ??= Promise.all([import('./workspace-picker.js' + revision), dialogControl('add')])
                .then(([{enablePicker}, control])=>enablePicker({
                    one,link,read,storageSet,pendingLocalEdits,checkCopies,slot,...control
                }));
            picker.then(open=>{if(!signal.aborted)open(items,title);}).catch(()=>{
                // The original account and local editors are still available.
                location.assign(title ? '/list' : items[0].href);
            });
        });
    }
    const local = one('#tc-device');
    if (local) import(one('.tc-tools').dataset.device)
        .then(({openDevice})=>openDevice(local))
        .catch(()=>{one('[role=status]',local)?.replaceChildren('Local editor unavailable. Open the full editor below.');});
    window.addEventListener('pageshow', e => { if (e.persisted) menu.open = false; }, {signal});
    document.addEventListener('pointerdown', e => { if (!menu.contains(e.target)) menu.open = false; }, {signal});
    document.addEventListener('keydown', e => {
        if (menu.open && e.key === 'Escape') {
            menu.open = false;
            one('summary', menu).focus();
        }
    }, {signal});
}

function worldSettings(signal) {
    const slot = one('#tc-defaults');
    if (!slot || !window.HTMLDialogElement?.prototype.showModal) return;
    const button = one('.tc-world');
    let dialog;
    button.addEventListener('click', async event => {
        if (event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
        event.preventDefault();
        try {
            const runtime = await state();
            if (signal.aborted) return;
            if (!dialog) {
                // Opening is local to this dialog. Do not transfer its open
                // flag to a fresh, still-empty shard on the next page.
                const panel = document.importNode(slot.content,true);
                runtime.mount(panel,signal);
                dialog = one('#tc-worlds',panel);
                slot.replaceWith(panel);
                bindDefaults(dialog,signal);
            }
            dialog.showModal();
            one('.tc-place,select',dialog)?.focus();
        } catch { if (!signal.aborted) location.assign(button.href); }
    }, {signal});
}

function bindDefaults(dialog,signal) {
    const observer = new MutationObserver(async () => {
        const form = one('#tc-world-form',dialog);
        if (!form) return;
        observer.disconnect();
        const picker = await places().catch(()=>null);
        if (signal.aborted) return;
        picker?.locations(form,undefined,signal);
        if (dialog.open) one('.tc-place,select',dialog)?.focus();
    });
    observer.observe(dialog,{childList:true});
    signal.addEventListener('abort',()=>observer.disconnect(),{once:true});
    dialog.addEventListener('close',()=>one('#tc-world-form',dialog)?.reset(), {signal});
    dialog.addEventListener('submit', event => {
        if (event.target.id!=='tc-world-form') return;
        event.preventDefault();
        const {home,zone}=event.target.elements;
        if (home.value === home.dataset.value && zone.value === zone.dataset.value) {
            dialog.close();
            return;
        }
        for (const [field,key,sameSite] of [[home,'HOME_WORLD','Lax'],[zone,'PRICE_ZONE','Strict']]) {
            if (field.value === field.dataset.value) continue;
            document.cookie = key + '=' + encodeURIComponent(field.value) + '; Path=/; SameSite=' + sameSite +
                '; Max-Age=' + (field.value ? 31536000 : 0) + (location.protocol === 'https:' ? '; Secure' : '');
        }
        dialog.close();
        // The world changes nearly everything here, but not the page itself.
        visit();
    }, {signal});
}

function item(signal) {
    const root = one('[data-item][data-scope]');
    if (root) {
        const recent = read('recently_viewed');
        const ids = Array.isArray(recent) ? recent.filter(Number.isInteger) : [];
        const id = Number(root.dataset.item);
        if (recent === null || Array.isArray(recent)) {
            storageSet('recently_viewed', [id,...ids.filter(value => value !== id)].slice(0,1000));
        }
        if (one('.tc-study')) {
            import('./workspace-study.js' + revision)
                .then(({enableStudy}) => { if (!signal.aborted) enableStudy(signal); })
                .catch(() => {}); // Server links, dates and readings still work.
        } else {
            import('./workspace-item.js' + revision)
                .then(({market}) => { if (!signal.aborted) market({one,all,revision,read,storageSet,signal}); })
                .catch(() => {}); // The same links and forms also work without this module.
        }
        const aliases = { history: 'sales', sources: 'sources', related: 'sources', 'bulk-basket': 'basket', 'item-verdicts': 'verdicts' };
        function jump() {
            const section = location.hash.slice(1);
            const url = new URL(location.href);
            const view = Object.hasOwn(aliases,section) ? aliases[section] : null;
            if (view && url.searchParams.get('view') !== view) {
                url.searchParams.delete('page');
                url.searchParams.set('view', view);
                location.replace(url);
            }
        }
        window.addEventListener('hashchange', jump, {signal});
        jump();
    }
    if (one('#tc-home')) renderRecents(signal);
}
// Same address as the hover card, so the browser keeps one copy for both.
async function recentPrice(market, id, lang, signal) {
    try {
        const response = await fetch('/market-beta/item-card/' + encodeURIComponent(market) + '/' + id
            + (lang !== 'en' ? '?lang=' + encodeURIComponent(lang) : ''), {credentials: 'omit', signal});
        const card = response.ok ? await response.json() : null;
        const amount = offer => Number(offer.price).toLocaleString(document.documentElement.lang || 'en');
        const prices = [card?.nq && amount(card.nq), card?.hq && t('hq', 'HQ') + ' ' + amount(card.hq)].filter(Boolean);
        return prices.length ? el('small', prices.join(' · '), 'tc-gil') : null;
    } catch { return null; }
}
function renderRecents(signal) {
    const recents = one('#tc-recents');
    const recent = read('recently_viewed');
    const ids = Array.isArray(recent) ? recent.filter(id => Number.isInteger(id) && id > 0) : [];
    if (!recents || !ids.length) return;
    const market = recents.dataset.market || '';
    const version = recents.dataset.version || '';
    const lang = recents.dataset.lang || pageLocale();
    const blockWidth = Number(recents.dataset.block) || 0;
    recents.className = 'tc-recents';
    const header = el('div', '', 'tc-title');
    header.append(el('h2', t('recently_viewed', 'Recently viewed')), link('/history', t('all_history', 'All history') + ' →'));
    const list = el('div', '', 'tc-recents-grid');
    const blocks = new Map();
    for (const id of ids.slice(0, 8)) {
        const href = market ? '/item/' + encodeURIComponent(market) + '/' + id : '/item/' + id;
        const a = link(href, '');
        a.className = 'tc-recent-card';
        a.dataset.topcoatLink = 'intent';
        const img = document.createElement('img');
        img.src = '/static/itemicon/' + id + '?size=Small';
        img.width = img.height = 28;
        img.alt = '';
        const label = el('span', t('item', 'Item') + ' ' + id);
        const text = el('span', '', 'tc-recent-text');
        text.append(label);
        a.append(img, text);
        list.append(a);
        if (market) recentPrice(market, id, lang, signal).then(price => { if (price && !signal?.aborted) text.append(price); });
        if (version && blockWidth > 0) {
            const block = Math.floor(id / blockWidth);
            if (!blocks.has(block)) blocks.set(block, []);
            blocks.get(block).push([id, label]);
        }
    }
    recents.replaceChildren(header, list);
    for (const [block, entries] of blocks) {
        fetch('/static/item-names/' + encodeURIComponent(version) + '/' + encodeURIComponent(lang) + '/' + block, {
            credentials: 'omit',
            referrerPolicy: 'no-referrer',
            signal,
        }).then(r => r.ok ? r.json() : null).then(data => {
            if (!data || signal?.aborted) return;
            for (const [id, label] of entries) {
                const name = data[id % blockWidth];
                if (typeof name === 'string' && name) label.textContent = name;
            }
        }).catch(() => {});
    }
}

// Fetch the first ranking for each analyzer as soon as its page opens,
// including in-place visits. The board keeps its own data on later visits.
// Filtered URLs can use a wider result, so let openBoard choose their URL.
const openedTools = new Set();
function prepareRanking(results) {
    if (!results || navigator.connection?.saveData) return;
    const {board, tool} = results.dataset;
    if (!board?.startsWith('/market-beta/') || openedTools.has(tool)) return;
    openedTools.add(tool);
    if (/[?&](q|gf|source)=/.test(board)) return;
    document.head.append(Object.assign(document.createElement('link'), {
        rel:'preload', as:'fetch', href:board, crossOrigin:'anonymous'
    }));
}

function tables(signal) {
    const analysis = one('#tc-analysis');
    if (!analysis && !one('#tc-explorer, #tc-exchange')) return;
    const board = analysis && one('#tc-results[data-board]');
    if (board) {
        // Let the controls get ahead of the queue of item thumbnails.
        if (navigator.connection?.saveData) delete board.dataset.board;
        else {
            prepareRanking(board);
            preloadModule('board', 'high');
        }
    }
    Promise.all([
        import('./workspace-tables.js' + revision),
        analysis && import('./workspace-analysis.js' + revision),
        state(),
    ]).then(([{setupTables}, tool, runtime]) => {
        if (signal.aborted) return;
        setupTables({one,all,el,link,read,storageSet,revision,state,dialogControl,signal},
            tool && (ctx => tool.inspector(ctx, runtime)));
    }).catch(()=>{ /* Native table links and GET forms remain usable. */ });
}

const loadingSheets = new WeakMap();
function loadedSheet(node) {
    if (node.disabled) {
        node.media = 'not all';
        node.disabled = false;
    }
    if (node.sheet) return;
    if (loadingSheets.has(node)) return loadingSheets.get(node);
    const loaded = new Promise(resolve => {
        const finish = event => {
            node.removeEventListener('load', finish);
            node.removeEventListener('error', finish);
            if (event.type === 'error' && node.media === 'not all') node.remove();
            resolve();
        };
        for (const type of ['load', 'error']) node.addEventListener(type, finish);
    });
    loadingSheets.set(node, loaded);
    return loaded;
}

// A quick click shouldn't wait for another copy of the shared styles.
// Insert them before the destination's own rules until both links load.
function carryStyles(next) {
    const inline = one('#tc-initial-css');
    if (inline) one('head > link[href^="/static/workspace.css?"]', next)?.after(inline.cloneNode(true));
}

// Give the next page's assets a head start on the background cache fill.
// Switch all sheets together when idle. Keep the inline rules on failure.
function cacheInitialStyles(signal) {
    const inline = one('#tc-initial-css');
    if (!inline || navigator.connection?.saveData) return;
    const page = one('#tc-initial-page');
    const nodes = all('head > link[rel=stylesheet][href^="/static/workspace"]:is([disabled],:not([id]))');
    function prepare() {
        if (signal.aborted) return;
        Promise.all(nodes.map(loadedSheet)).then(() => {
            if (window.requestIdleCallback) requestIdleCallback(activate);
            else activate();
        });
    }
    function activate() {
        if (signal.aborted || !inline.isConnected || !nodes.every(node => node.sheet)) return;
        for (const node of nodes) node.removeAttribute('media');
        inline.remove();
        page?.remove();
        // The marker is just a hint. Evicted files load normally next time.
        document.cookie = 'TC_CSS=' + encodeURIComponent(inline.dataset.version) +
            '; Path=/; SameSite=Lax; Max-Age=31536000' + (location.protocol === 'https:' ? '; Secure' : '');
    }
    const schedule = () => setTimeout(prepare, 250);
    if (document.readyState === 'complete') schedule();
    else window.addEventListener('load', schedule, {once:true, signal});
}

// Keep speculative sheets inactive until the runtime morphs them in place
// by id. A preload and a click share the same wait.
function sheet(id, href) {
    let node = document.getElementById(id);
    if (!node) {
        node = Object.assign(document.createElement('link'), {id, rel:'stylesheet', href, media:'not all', fetchPriority:'high'});
        const last = all('head > link[rel=stylesheet]').at(-1);
        if (last) last.after(node); else document.head.append(node);
    }
    return loadedSheet(node);
}

// Preloading a module fetches it without executing a speculative page's code.
function preloadModule(name, fetchPriority = 'low') {
    const href = '/static/workspace-' + name + '.js' + revision;
    if (!one('head > link[rel=modulepreload][href="' + href + '"]')) {
        document.head.append(Object.assign(document.createElement('link'), {rel:'modulepreload', href, fetchPriority}));
    }
}

// Follow the same hints as a direct load. Only styles need to finish
// before the runtime can show the server HTML.
function pageAssets(html) {
    const end = html.indexOf('</head>');
    if (end < 0) return;
    const head = html.slice(0, end);
    for (const [,name,media] of head.matchAll(/<link rel="modulepreload" href="\/static\/workspace-([\w-]+)\.js[^"]*"(?: media="([^"]+)")?/g)) {
        if (!media || matchMedia(media).matches) preloadModule(name);
    }
    if (!navigator.connection?.saveData && html.includes(' data-board="/market-beta/')) {
        preloadModule('board', 'high');
    }
    const sheets = [];
    for (const [,id,href] of head.matchAll(/<link id="(tc-css-[\w-]+)" rel="stylesheet" href="([^"]+)"/g)) {
        sheets.push(sheet(id,href));
    }
    if (!sheets.some(Boolean)) return;
    // Don't stall navigation on a missing stylesheet. Late downloads can
    // still finish populating the cache for the next document.
    return new Promise(resolve => {
        const timer = setTimeout(resolve, 1000);
        Promise.all(sheets).then(() => { clearTimeout(timer); resolve(); });
    });
}

// A click without a preceding hover (touch, keyboard, a submitted filter or
// Back) should not pay another round trip for styles and controls. These
// are hints only. The returned document decides which sheets to apply.
function routeAssets(url) {
    const load = (...names) => {
        for (const name of names) sheet('tc-css-' + name, '/static/workspace-' + name + '.css' + revision);
    };
    const [, section, sub, id, detail] = url.pathname.split('/');
    if (section === 'item') {
        load('item');
        const item = id || sub;
        if (/^\d+$/.test(item) && one('#overview')?.dataset.item !== item) {
            // Result rows use the small icon. The item heading needs the large one.
            const image = new Image();
            image.fetchPriority = 'low';
            image.src = '/static/itemicon/' + item + '?size=Large';
        }
        const view = url.searchParams.get('view');
        if (view === 'sources') load('map', 'sources');
        const study = view === 'overlay' || view === 'grid' || (!view && url.searchParams.has('range'));
        if (study) load('study');
        preloadModule(study ? 'study' : 'item');
    } else if (section === 'items') {
        if (sub === 'jobset') return load(detail === 'set' ? 'gear' : 'explorer');
        if (!url.searchParams.get('search')?.trim()) {
            load('grid');
            preloadModule('tables');
        }
        if (url.searchParams.has('research') || url.searchParams.get('metrics')?.includes('market-')) load('fields');
        load('explorer');
    } else if (section === 'currency-exchange') {
        if (sub) {
            load('grid', 'fields', 'explorer');
            preloadModule('tables');
        }
        load('exchange');
    } else if (section === 'npc') {
        load('map');
    } else if (section === 'api-docs') {
        load('account', 'reference');
        if (url.searchParams.has('op')) preloadModule('reference');
    } else if (section === 'history') {
        preloadModule('history');
    } else if (section === 'recipe') {
        load('plan');
    } else if (['profile','settings','welcome','alerts','groups','retainers'].includes(section)) {
        load('account');
    } else if (section === 'list') {
        if (!sub || sub === 'device') load('local');
        else if (/^\d+$/.test(sub)) load(url.searchParams.get('share') === '1' ? 'account' : 'project');
    } else if (one('#tc-runtime')?.dataset.browse?.split(' ').includes('/' + section + '/{world}')) {
        // Analyzer tools register both /tool and /tool/{world}.
        load('grid', 'fields');
        preloadModule('tables');
        preloadModule('analysis');
    }
}

// Spend one of Topcoat's two concurrent reads on likely next steps. The
// other stays free for actual intent.
let previousBrowse;
function nextPages(signal, prefetch) {
    // Only the public router supplies prefetch. Forget the previous URL
    // when crossing a private page, even if it also has public links.
    const back = previousBrowse;
    previousBrowse = prefetch && location.href;
    // Ranking flips doesn't imply opening the first three items. Those
    // snapshots preload the item, market and plot modules. The existing
    // intent links still warm an item on hover, focus or touch.
    if (!prefetch || location.pathname.split('/')[1] === 'flip-finder') return;
    const listing = one('#tc-search-results, #tc-explorer, #tc-exchange-results, #tc-trades');
    const query = listing?.id === 'tc-explorer' && new URLSearchParams(location.search).get('q')?.trim().toLowerCase();
    const root = listing || one('#history, .tc-shortcuts, .tc-guide-grid');
    if (!root && !back) return;
    const allowed = () => !signal.aborted && !document.hidden && navigator.onLine !== false &&
        !navigator.connection?.saveData && !/2g$/.test(navigator.connection?.effectiveType);
    async function warm() {
        if (!allowed()) return;
        const links = root ? all(listing
            ? ':is(li, th[scope=row], th[role=rowheader]) a[data-topcoat-link=intent][href^="/item/"]'
            : ':scope > a[data-topcoat-link=intent]:not([aria-current=true])', root) : [];
        if (back) {
            // A fresh read with this page's signals can serve Back. Never
            // retain a snapshot across navigation or restore stale filters.
            const previous = link(back);
            previous.dataset.topcoatLink = 'intent';
            links.unshift(previous);
        }
        // Give the exact item priority over Back and partial name matches.
        if (query) {
            const exact = links.find(a => one('span', a)?.firstChild?.textContent.trim().toLowerCase() === query);
            if (exact) links.unshift(exact);
        }
        const here = location.href.split('#')[0];
        const seen = new Set();
        for (const a of links) {
            const href = a.href.split('#')[0];
            if (href === here || seen.has(href)) continue;
            seen.add(href);
            if (!allowed() || !await prefetch(a) || seen.size === 3) break;
        }
    }
    const schedule = () => {
        if (window.requestIdleCallback) requestIdleCallback(warm);
        else setTimeout(warm, 50);
    };
    // A filtered result can be tapped as soon as the toolbar appears.
    // Wait for this visit to commit, without waiting for an idle frame.
    if (query) queueMicrotask(warm);
    else if (document.readyState === 'complete') schedule();
    else window.addEventListener('load', schedule, {once:true, signal});
}

function enhance(signal = new AbortController().signal, prefetch) {
    cacheInitialStyles(signal);
    syncI18n();
    const find = one('#tc-find');
    if (!find) return;
    if (one('meta#ultros-plugin-document')) {
        shortcuts(find,signal);
        appearance(signal);
        rowMenus(signal);
        enhanceCopy(document,signal);
        if (one('#tc-plugin [data-plugin-controls]')) {
            import('./workspace-plugin.js' + revision).then(({enable}) => enable({one, all, el}))
                .catch(() => { one('#tc-plugin-status').textContent = 'Could not load connection controls. Reload this page to try again.'; });
        }
        return;
    }
    suggestions(find,signal,prefetch);
    lists(signal);
    const page = one('#tc-page');
    if (!page) return classicLinks();
    const {viewer,changelog} = one('.tc-tools').dataset;
    if (changelog) document.cookie = 'CHANGELOG_SEEN=' + encodeURIComponent(changelog) +
        '; Path=/; SameSite=Lax; Max-Age=31536000' + (location.protocol === 'https:' ? '; Secure' : '');
    shortcuts(find,signal);
    appearance(signal);
    rowMenus(signal);
    worldSettings(signal);
    if (one('select[data-place]',page)) {
        places().then(({locations})=>{
            if (!signal.aborted) locations(page,undefined,signal);
        }).catch(()=>{ /* Native selects still work. */ });
    }
    if (one('form.tc-bar',page)) {
        import('./workspace-bar.js' + revision).then(({enableBar})=>{
            if (!signal.aborted) enableBar({one,all,signal});
        }).catch(()=>{ /* The form keeps its own submit button. */ });
    }
    item(signal);
    tables(signal);
    enhanceResults(signal);
    nextPages(signal, prefetch);
    const alerts=one('#tc-alerts');
    if (viewer || alerts || read('ultros.guest_alerts.v1')?.length || read('ultros.inbox.local.v1')?.length) {
        import('./workspace-inbox.js'+revision).then(({notifications})=>{
            if (!signal.aborted) notifications({one,all,el,link,viewer,read,revision,state,visit,signal});
        }).catch(()=>{
            if(alerts && !signal.aborted)one('#tc-alert-message').textContent='Browser notifications are unavailable. Open Classic view to retry.';
        });
    }
}

// Parse the complete streamed document before Topcoat hydrates its signals.
// Consent, device editors and Classic never start a second document router.
function start() {
    prepareRanking(one('#tc-results[data-board]'));
    if (one('#tc-runtime')) state().then(runtime => runtime.start(enhance, {route:routeAssets, ready:pageAssets, carry:carryStyles}), () => enhance());
    else enhance();
}
if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded',start,{once:true});
else start();

function tabStrip(strip) {
    const edges = () => {
        const left = strip.scrollLeft;
        const right = strip.scrollWidth - strip.clientWidth - left;
        strip.classList.toggle('tc-more-left', left > 1);
        strip.classList.toggle('tc-more-right', right > 1);
    };
    const align = () => {
        // Adjust only the strip. Scrolling the document instead would
        // override a deep link or back navigation.
        const active = one('a[aria-current=true]', strip);
        if (active && strip.scrollWidth > strip.clientWidth) {
            const tab = active.getBoundingClientRect();
            const bounds = strip.getBoundingClientRect();
            if (tab.left < bounds.left || tab.right > bounds.right) {
                strip.scrollLeft += tab.left - bounds.left - (strip.clientWidth - tab.width) / 2;
            }
        }
        edges();
    };
    strip.addEventListener('scroll', edges, {passive:true});
    // Initial notification follows layout and catches later phone rotations.
    const observer = window.ResizeObserver && new ResizeObserver(align);
    if (observer) observer.observe(strip);
    else align();
    return () => {
        observer?.disconnect();
        strip.removeEventListener('scroll', edges);
    };
}
// The visit failed but this page is intact. A new visit clears the message.
let unreachable;
document.addEventListener('ultros:unreachable', ({detail:retry}) => {
    unreachable?.remove();
    if (!retry) return;
    const button = el('button', t('retry', 'Retry'));
    button.type = 'button';
    button.addEventListener('click', retry);
    unreachable = showToast(t('load_failed', 'That page did not load. Check your connection and try again.'), button);
});
window.addEventListener('online', () => { if (unreachable?.isConnected) one('button', unreachable).click(); });
function showToast(message, action) {
    let stack = document.getElementById('tc-toast-stack');
    if (!stack) {
        stack = el('div', '', 'tc-toast-stack');
        stack.id = 'tc-toast-stack';
        stack.setAttribute('aria-live', 'polite');
        (document.querySelector('.app-shell') || document.body).append(stack);
    }
    while (stack.childElementCount >= 3) stack.firstElementChild.remove();
    const toast = el('div', message, 'tc-toast-item');
    toast.setAttribute('role', 'status');
    if (action) toast.append(action);
    stack.append(toast);
    if (!action) setTimeout(() => toast.remove(), 2400);
    return toast;
}
function enhanceCopy(root = document, signal) {
    if (!navigator.clipboard) return;
    for (const button of all('.tc-copy', root)) button.hidden = false;
    root.addEventListener('click', async event => {
        const button = event.target.closest?.('.tc-copy, .tc-copy-row');
        if (!button || !root.contains(button)) return;
        event.preventDefault();
        event.stopPropagation();
        const name = button.dataset.copy;
        if (!name) return;
        const isRow = button.classList.contains('tc-copy-row');
        const originalLabel = isRow ? '' : (button.dataset.copyLabel ??= button.textContent || t('copy', 'Copy'));
        const output = one('#tc-copy-status');
        try {
            await navigator.clipboard.writeText(name);
            if (isRow) {
                button.dataset.copied = 'true';
                showToast(t('copied', 'Copied') + ' "' + name + '"');
            } else {
                button.textContent = t('copied', 'Copied');
            }
            if (output) output.textContent = pageLocale() === 'en' ? name + ' copied.' : name + ' · ' + t('copied', 'Copied');
        } catch {
            if (!isRow) {
                const selection = window.getSelection();
                const target = one('.tc-target, a, h1', button.parentElement);
                if (target) selection?.selectAllChildren(target);
                button.textContent = t('copy', 'Select & copy');
            }
            if (output) output.textContent = 'Clipboard unavailable. Copy the selected text.';
        }
        const message = output?.textContent;
        setTimeout(() => {
            if (isRow) delete button.dataset.copied;
            else button.textContent = originalLabel;
            if (output && output.textContent === message) output.textContent = '';
        }, 2200);
    }, { signal });
}
function wireTooltips(page, signal) {
    if (!page) return;
    let loading = false;
    let target, clientX;
    const onFirstHover = event => {
        // A mouse can hover even when the primary input is a touchscreen.
        if (event.pointerType !== 'mouse') return;
        target = event.target.closest?.('svg[data-spark], a[href*="/item/"]');
        clientX = event.clientX;
        if (!target || loading) return;
        loading = true;
        // Follow the pointer while the first hover loads the module.
        page.addEventListener('pointermove', onFirstHover, { signal });
        import('./workspace-tooltip.js' + revision)
            .then(({ enableTooltips }) => {
                page.removeEventListener('pointerover', onFirstHover);
                if (!signal.aborted) enableTooltips(page, signal, target?.matches(':hover') ? target : null, clientX);
            })
            .catch(() => { loading = false; })
            .finally(() => page.removeEventListener('pointermove', onFirstHover));
    };
    page.addEventListener('pointerover', onFirstHover, { signal });
}
function enhanceMaps(root,signal) {
    for (const box of all('.tc-map',root)) {
        const activate = () => {
            if (!(box.open || (box.hasAttribute('popover') && box.matches(':popover-open')))) return;
            box.removeEventListener('toggle', activate);
            import('./workspace-map.js' + revision).then(({enableMap}) => enableMap(box))
                .catch(() => { /* The pin and coordinates are available without scripting. */ });
        };
        box.addEventListener('toggle', activate, {signal});
        activate();
    }
}

function enhanceResults(signal) {
    enhanceMaps(document,signal);
    const runner = one('#tc-runner');
    if (runner) import('./workspace-reference.js' + revision)
        .then(({enable}) => enable(runner)).catch(() => {
            const status = one('#tc-result-status',runner);
            if (status) status.textContent = 'The request console could not load. The cURL example still works in a terminal.';
        });
    for (const strip of all('.tc-tabs')) signal.addEventListener('abort',tabStrip(strip),{once:true});
    if (one('.tc-copy-access, #tc-sync, form[data-quiet]')) {
        import('./workspace-access.js' + revision)
            .then(({enableAccess})=>{ if (!signal.aborted) enableAccess(signal); })
            .catch(()=>{ /* The original links and refresh action still work. */ });
    }
    if (one('#tc-characters')) {
        if (one('#tc-wallet-charts .tc-plot')) import('./workspace-chart.js' + revision)
            .then(({exploreChart}) => {
                if (!signal.aborted) all('#tc-wallet-charts > section').forEach(root => exploreChart(one, all, root, signal));
            })
            .catch(()=>{ /* Chart values are always available as text. */ });
        if (one('#tc-consent')) import('./workspace-wallet.js' + revision)
            .then(({walletControls})=>{ if (!signal.aborted) walletControls({one,all,visit}); })
            .catch(()=>{ /* Consent actions remain available in Classic view. */ });
    }
    if (one('#tc-manage .tc-position')) {
        import('./workspace-retainers.js' + revision)
            .then(({enableReorder})=>{ if (!signal.aborted) enableReorder(); })
            .catch(()=>{ /* The position buttons submit without scripting. */ });
    }
    if (one('#tc-history')) {
        import('./workspace-history.js' + revision)
            .then(({ enableHistory }) => { if (!signal.aborted) enableHistory(signal); })
            .catch(()=>{
                one('#tc-history-status').textContent = t('history_unavailable', 'History could not load. Try refreshing the page.');
            });
    }
    enhanceCopy(document,signal);
    wireTooltips(one('#tc-page'), signal);
    if (one('#tc-live-toggle[data-feed]')) {
        import('./workspace-live.js' + revision)
            .then(({watchSales})=>!signal.aborted && watchSales({one,signal}))
            .catch(()=>{ /* The snapshot and refresh link stay available. */ });
    }
    if (one('#tc-retainer-report[data-subscription]')) {
        import('./workspace-live.js' + revision)
            .then(({watchRetainers})=>!signal.aborted && watchRetainers({one,enhanceCopy,signal}))
            .catch(()=>{ /* The report and refresh link work without live updates. */ });
    }
    const inventory=()=>import('./workspace-inventory.js'+revision);
    for(const button of all('[data-stock-open]')){
        button.hidden=false;
        button.setAttribute('aria-haspopup','dialog');
        button.addEventListener('click',()=>inventory().then(({edit})=>edit(button)).catch(()=>{
            button.textContent=t('retry', 'Retry opening stock');
        }), {signal});
    }
    const basket=one('#tc-basket-stock');
    if (basket || one('#tc-stock-scan,#tc-stock-craft')) {
        // Empty stock does not need the editor and pricing module. The
        // first save or a change in another tab must still take effect.
        const key='ultros.craft.on_hand.v1';
        const note=one('#tc-stock-note');
        const activate=()=>{
            removeEventListener('ultros:stock',activate);
            removeEventListener('storage',changed);
            const task=basket
                ? Promise.all([inventory(),import('./workspace-basket.js'+revision),state()])
                    .then(([stock,{enableBasket},runtime])=>{
                        if (!signal.aborted) enableBasket(basket,stock,runtime,signal);
                    })
                : inventory().then(({pricing})=>!signal.aborted && pricing(signal));
            task.catch(()=>{
                if(note)note.textContent='Could not load on-hand items. Try refreshing.';
            });
        };
        const changed=e=>{ if (e.key===key) activate(); };
        let empty=false;
        try { empty=[null,'{}'].includes(localStorage.getItem(key)); } catch { /* pricing explains blocked storage */ }
        if (!empty || one('#tc-stock-results')) activate();
        else {
            if(note)note.textContent='Add materials to deduct them from crafting costs.';
            addEventListener('ultros:stock',activate, {signal});
            addEventListener('storage',changed, {signal});
        }
    }
    if (one('link[rel=preload][href*="adsbygoogle"]')) import('./workspace-ads.js' + revision)
        .then(({ads})=>{if (!signal.aborted) ads(signal);});
}
function classicLinks() {
    // Let same-page editor state and query updates stay in the router.
    // Cross-route links need the server to select the rendering mode.
    document.addEventListener('click', e => {
        const a = e.target.closest?.('a[href]');
        if (!a || a.target || a.hasAttribute('download') || a.origin !== location.origin) return;
        if (a.pathname !== location.pathname || a.classList.contains('tc-mode')) a.relList.add('external');
    }, true);
    window.addEventListener('ultros:hydrated', () => {
        if (location.hash === '#item-add-to-list') {
            requestAnimationFrame(() => one('#item-add-to-list button')?.click());
        }
    }, {once:true});
}

// Price shards and server-rendered tables share one handler. Read adjusted
// quantities at the time of the click, including gear already on hand.
function registerListActions(signal, open) {
    const add=one('#overview .tc-add-link');
    add?.setAttribute('aria-haspopup','dialog');
    one('#tc-add-slot').dataset.ready='';
    function item(cell){
        const anchor=one('a',cell);
        const {listItem,listQuality,listQuantity}=cell.dataset;
        return {id:Number(listItem),quantity:Number(listQuantity||1),quality:listQuality,
            name:(one('span',anchor)?.firstChild||anchor).textContent.trim(),
            href:anchor.pathname+'?full=1#item-add-to-list'};
    }
    document.addEventListener('click',event=>{
        const button=event.target.closest('.tc-list-pick,.tc-list-batch,.tc-add-link');
        if(!button || event.defaultPrevented)return;
        if(button===add){
            if(event.ctrlKey||event.metaKey||event.altKey||event.shiftKey)return;
            event.preventDefault();
            const {item:id,name}=one('#overview').dataset;
            open([{id:Number(id),name,quantity:1,quality:add.dataset.listQuality,href:add.href}]);
        }else if(button.matches('.tc-list-batch')){
            open(all('th[data-list-item]',button.nextElementSibling).map(item).filter(row=>row.quantity>0),button.textContent);
        }else if(button.closest('th[data-list-item]')){
            open([item(button.closest('th[data-list-item]'))]);
        }
    },{signal});
}
