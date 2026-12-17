// The server owns data, links and forms. Enhancements never parse user
// content as markup. Editors keep their existing Leptos event handlers.
const one = (selector, root = document) => root.querySelector(selector);
const all = (selector, root = document) => [...root.querySelectorAll(selector)];
const revision = new URL(import.meta.url).search;
const tools = one('#ultros-workspace');
const page = one('#tc-page');
const find = one('#tc-find');
const places = ()=>import('./workspace-locations.js' + revision);
let inspectRanking;
const panels = new Map();
const signals = () => import('./workspace-signals.js' + revision);
async function dialogControl(name) {
    const [runtime,response] = await Promise.all([
        signals(), fetch(new URL('./workspace-controls/' + name + '.html' + revision, import.meta.url), {redirect:'error'}),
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
// Streamed pages can activate the toolbar while the server is still
// producing the market table or chart. Only the later DOM needs to wait.
function afterParse(fn) {
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', fn, {once:true});
    else fn();
}
function shortcuts() {
    const focus = () => { find.focus(); find.select(); };
    document.addEventListener('keydown', event => {
        if (event.isComposing || event.altKey || event.defaultPrevented || event.target.closest('dialog[open]')) return;
        const command = event.metaKey || event.ctrlKey;
        if ((command && event.key.toLowerCase() === 'k') ||
            (!command && event.key === '/' && !event.target.closest('input,select,textarea,[contenteditable]'))) {
            event.preventDefault();
            focus();
        }
    });
    one('.side-nav-item-hero')?.addEventListener('click', focus);
    const shell = one('.app-shell');
    const aside = one('.side-nav', shell);
    one('.side-nav-collapse', aside)?.addEventListener('click', event => {
        const collapsed = shell.classList.toggle('app-shell-collapsed');
        event.currentTarget.setAttribute('aria-pressed', String(collapsed));
        document.cookie = 'side_nav_collapsed=' + collapsed + '; Path=/; Max-Age=31536000; SameSite=Lax' +
            (location.protocol === 'https:' ? '; Secure' : '');
    });
    afterParse(() => mobileMenu(shell, aside, focus));
}
function mobileMenu(shell, aside, focus) {
    // Keep Apply and Reset above the fixed bar when the form fits. On a
    // short screen keep the summary in view so the user can still close it.
    const filters = one('#tc-filter-fold');
    filters?.addEventListener('toggle', () => {
        if (filters.open && matchMedia('(max-width: 720px)').matches &&
            filters.getBoundingClientRect().height < innerHeight - 80) {
            filters.scrollIntoView({block:'nearest'});
        }
    });
    all('.mobile-bar-slot')[1]?.addEventListener('click', focus);
    const menu = one('.mobile-bar button');
    if (!menu) return;
    const drawer = el('dialog', '', 'tc-nav-dialog');
    drawer.id = 'tc-mobile-nav';
    drawer.setAttribute('aria-label', 'Site navigation');
    menu.setAttribute('aria-haspopup','dialog');
    menu.setAttribute('aria-controls',drawer.id);
    const close = el('button', 'Close menu');
    drawer.append(close);
    shell.append(drawer);
    menu.addEventListener('click', () => {
        drawer.append(aside);
        drawer.showModal();
        menu.setAttribute('aria-expanded','true');
    });
    close.addEventListener('click', () => drawer.close());
    drawer.addEventListener('close', () => {
        menu.setAttribute('aria-expanded','false');
        shell.insertBefore(aside, one('main', shell));
    });
    drawer.addEventListener('click', e => {
        if (e.target.closest('.side-nav-item-hero')) {
            drawer.close();
            focus();
        } else if (e.target === drawer && e.clientX > drawer.getBoundingClientRect().right) drawer.close();
    });
    matchMedia('(min-width: 1024px)').addEventListener('change', e => {
        if (e.matches && drawer.open) drawer.close();
    });
}

function appearance() {
    const menu = one('#tc-appearance');
    if (!menu) return;
    const root = document.documentElement;
    const system = matchMedia('(prefers-color-scheme: dark)');
    const mode = one('#tc-theme-mode');
    const palette = one('#tc-theme-palette');
    let settings;
    const apply = () => {
        if (settings) {
            settings.elements.mode.value = mode.value;
            settings.elements.palette.value = palette.value;
        }
        root.dataset.palette = palette.value;
        root.dataset.theme = mode.value === 'system' ? (system.matches ? 'dark' : 'light') : mode.value;
    };
    let current = document.cookie.match(/(?:^|;\s*)theme_mode=([^;]+)/)?.[1];
    try { current = localStorage.getItem('theme.mode') || current; } catch { /* optional */ }
    mode.value = current === 'system' ? current : root.dataset.theme;
    palette.value = root.dataset.palette;
    menu.hidden = false;
    system.addEventListener('change', apply);
    const save = () => {
        apply();
        for (const [key,value] of [['mode',mode.value],['palette',palette.value]]) {
            try { localStorage.setItem('theme.' + key, value); } catch { /* cookies still work */ }
            document.cookie = 'theme_' + key + '=' + encodeURIComponent(value) + '; Path=/; SameSite=Lax; Max-Age=31536000' +
                (location.protocol === 'https:' ? '; Secure' : '');
        }
        if (settings) one('#tc-theme-status').textContent = 'Appearance saved';
    };
    menu.addEventListener('change',save);
    afterParse(()=>{
        settings = one('#tc-preferences #appearance');
        if (!settings) return;
        apply();
        one('button[type=submit]',settings).hidden = true;
        settings.addEventListener('change',()=>{
            mode.value = settings.elements.mode.value;
            palette.value = settings.elements.palette.value;
            save();
        });
    });
    document.addEventListener('pointerdown', e => { if (!menu.contains(e.target)) menu.open = false; });
    document.addEventListener('keydown', e => {
        if (menu.open && e.key === 'Escape') {
            menu.open = false;
            one('summary',menu).focus();
        }
    });
}

function suggestions() {
    const box = el('div', '', 'tc-suggestions');
    box.id = 'tc-suggestions';
    box.setAttribute('role', 'listbox');
    box.setAttribute('aria-label', 'Search suggestions');
    find.form.append(box);
    find.setAttribute('role', 'combobox');
    find.setAttribute('aria-controls', box.id);
    find.setAttribute('aria-autocomplete', 'list');
    let timer, request, index;
    function clear() {
        clearTimeout(timer);
        request?.abort();
        box.hidden = true;
        box.replaceChildren();
        index = -1;
        find.removeAttribute('aria-activedescendant');
        find.setAttribute('aria-expanded', 'false');
    }
    clear();
    find.addEventListener('input', event => {
        clear();
        const text = find.value.trim();
        if (event.isComposing || text.length < 2) return;
        timer = setTimeout(async () => {
            request = new AbortController();
            const { signal } = request;
            try {
                const res = await fetch('/api/v1/search?q=' + encodeURIComponent(text), { signal });
                if (!res.ok) return;
                const results = await res.json();
                if (signal.aborted || !Array.isArray(results)) return;
                for (const hit of results.slice(0, 8)) {
                    const url = new URL(hit.url, location.origin);
                    if (url.origin !== location.origin) continue;
                    const option = link(url.href, hit.title);
                    option.id = 'tc-hit-' + box.childElementCount;
                    option.setAttribute('role', 'option');
                    option.tabIndex = -1;
                    option.append(el('small', hit.category || hit.result_type));
                    box.append(option);
                }
                box.hidden = !box.childElementCount;
                find.setAttribute('aria-expanded', String(!box.hidden));
            } catch { /* The GET form is always available. */ }
        }, 160);
    });
    find.addEventListener('keydown', e => {
        if (e.isComposing) return;
        if (e.key === 'Escape') { clear(); return; }
        if (box.hidden) return;
        if (e.key === 'Enter' && index >= 0) {
            e.preventDefault();
            box.children[index].click();
            return;
        }
        if (!['ArrowDown','ArrowUp'].includes(e.key)) return;
        e.preventDefault();
        const n = box.childElementCount;
        index = e.key === 'ArrowDown' ? (index + 1) % n : index <= 0 ? n - 1 : index - 1;
        [...box.children].forEach((a,i) => a.setAttribute('aria-selected', String(i === index)));
        const choice = box.children[index];
        find.setAttribute('aria-activedescendant', choice.id);
        choice.scrollIntoView({ block: 'nearest' });
    });
    document.addEventListener('focusin', e => { if (!find.form.contains(e.target)) clear(); });
    document.addEventListener('pointerdown', e => { if (!find.form.contains(e.target)) clear(); });
}

function lists() {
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
        });
        addEventListener('pageshow',()=>{submit.disabled=false;});
    }
    guardProject(one('#tc-manage-list'),one('#tc-manage-list output'));
    if (one('#tc-set')) afterParse(()=>import('./workspace-gear.js'+revision)
        .then(({enable})=>enable({one,all,revision,guardProject}))
        .catch(()=>{ /* All market prices and public project forms work without this module. */ }));
    if (one('#tc-plan')) afterParse(()=>import('./workspace-plan.js'+revision)
        .then(({enable})=>enable({one,all,el,revision,guardProject}))
        .catch(()=>{one('#tc-plan-message').textContent='Private planning is unavailable. Use the public plan or Classic view.';}));
    if(one('.tc-tools').dataset.device) afterParse(()=>{
        const destination=one('[data-craft-request]');
        if(destination)import('./workspace-project.js'+revision)
            .then(({deviceTarget})=>deviceTarget({one,el},destination,one('.tc-tools').dataset.device))
            .catch(()=>{ /* Keep the full editor link if local storage is unavailable. */ });
    });
    const here = location.pathname.match(/^\/list\/(?:device\/device(?:%3a|:)[\w-]+|\d+)$/i);
    if (here) storageSet('ultros.workspace.active.' + (viewer || 'device'), here[0].replace('device:','device%3A'));
    function load() {
        menu.removeEventListener('toggle', load);
        import('./workspace-lists.js' + revision).then(({enableLists}) => {
            return enableLists({one, all, el, link, read, storageSet, pendingLocalEdits, checkCopies, revision, afterParse, tabStrip});
        }).catch(() => {
            one('#tc-lists').textContent = 'Lists unavailable. Open Manage lists to retry.';
        });
    }
    if (menu.open || one('#tc-devices, #tc-shopping, #tc-project')) load();
    else menu.addEventListener('toggle', load);
    const slot = one('#tc-add-slot');
    if (slot) {
        let picker;
        registerListActions((items,title)=>{
            picker ??= Promise.all([import('./workspace-picker.js' + revision), dialogControl('add')])
                .then(([{enablePicker}, control])=>enablePicker({
                    one,link,read,storageSet,pendingLocalEdits,checkCopies,slot,...control
                }));
            picker.then(open=>open(items,title)).catch(()=>{
                // The original account and local editors are still available.
                location.assign(title ? '/list' : items[0].href);
            });
        });
    }
    const local = one('#tc-device');
    if (local) import(one('.tc-tools').dataset.device)
        .then(({openDevice})=>openDevice(local))
        .catch(()=>{one('[role=status]',local)?.replaceChildren('Local editor unavailable. Open the full editor below.');});
    window.addEventListener('pageshow', e => { if (e.persisted) menu.open = false; });
    document.addEventListener('pointerdown', e => { if (!menu.contains(e.target)) menu.open = false; });
    document.addEventListener('keydown', e => {
        if (menu.open && e.key === 'Escape') {
            menu.open = false;
            one('summary', menu).focus();
        }
    });
}

function worldSettings() {
    const dialog = one('#tc-worlds');
    if (!dialog?.showModal) return;
    const form = one('#tc-world-form');
    const message = one('p', dialog);
    const {home, zone} = form.elements;
    let loading = false;
    one('.tc-world').addEventListener('click', async event => {
        if (event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
        event.preventDefault();
        dialog.showModal();
        if (loading) return;
        if (!form.hidden) { (home.closest('.tc-place') || home).focus(); return; }
        loading = true;
        try {
            const {locations,regions:load} = await places();
            const regions = await load();
            for (const region of regions) {
                zone.add(new Option(region.name + ' · Region',region.name));
                for (const dc of region.datacenters) {
                    zone.add(new Option(dc.name + ' · Data center',dc.name));
                    const group = document.createElement('optgroup');
                    group.label = region.name.replaceAll('-',' ') + ' · ' + dc.name;
                    for (const w of dc.worlds) group.append(new Option(w.name,w.name));
                    home.append(group);
                    zone.append(group.cloneNode(true));
                }
            }
            for (const field of [home,zone]) {
                const value = field.dataset.value;
                if (value && ![...field.options].some(o=>o.value === value)) {
                    field.add(new Option(value,value));
                }
                field.value = value;
                field.selectedOptions[0].defaultSelected = true;
            }
            message.textContent = 'Your home world sets the default for analyzers. The price zone controls item and gear prices.';
            form.hidden = false;
            locations(form);
            if (dialog.open) (home.closest('.tc-place') || home).focus();
        } catch { message.textContent = 'Worlds could not be loaded. Try again or open Settings.'; }
        finally { loading = false; }
    });
    dialog.addEventListener('close',()=>form.reset());
    form.addEventListener('submit', event => {
        event.preventDefault();
        if (home.value === home.dataset.value && zone.value === zone.dataset.value) {
            dialog.close();
            return;
        }
        for (const [field,key,sameSite] of [[home,'HOME_WORLD','Lax'],[zone,'PRICE_ZONE','Strict']]) {
            if (field.value === field.dataset.value) continue;
            document.cookie = key + '=' + encodeURIComponent(field.value) + '; Path=/; SameSite=' + sameSite +
                '; Max-Age=' + (field.value ? 31536000 : 0) + (location.protocol === 'https:' ? '; Secure' : '');
        }
        location.reload();
    });
}

function item() {
    const root = one('[data-item][data-scope]');
    if (root) {
        const recent = read('recently_viewed');
        const ids = Array.isArray(recent) ? recent.filter(Number.isInteger) : [];
        const id = Number(root.dataset.item);
        if (recent === null || Array.isArray(recent)) {
            storageSet('recently_viewed', [id,...ids.filter(value => value !== id)].slice(0,1000));
        }
        afterParse(() => {
            if (one('.tc-study')) {
                import('./workspace-study.js' + revision)
                    .then(({enableStudy}) => enableStudy())
                    .catch(() => {}); // Server links, dates and readings still work.
                return;
            }
            Promise.all([import('./workspace-item.js' + revision),import('./workspace-navigate.js' + revision)])
                .then(([{market},{navigate}]) => market({one,all,revision,read,storageSet,tabStrip,enhanceMaps,navigate}))
                .catch(() => {}); // The same links and forms also work without this module.
        });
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
        window.addEventListener('hashchange', jump);
        jump();
    }
    if (one('#tc-home')) afterParse(renderRecents);
}
function renderRecents() {
    const recents = one('#tc-recents');
    const recent = read('recently_viewed');
    const ids = Array.isArray(recent) ? recent.filter(Number.isInteger) : [];
    if (recents && ids.length) {
        recents.className = 'tc-links';
        recents.append(link('/history','Recently viewed →'));
        for (const id of ids.slice(0,10)) {
            const a = link('/item/' + id,'');
            const img = document.createElement('img');
            img.src = '/static/itemicon/' + id + '?size=Small';
            img.width = img.height = 32;
            img.alt = 'Item ' + id;
            a.append(img);
            recents.append(a);
        }
    }
}

let views;
function savedViews() {
    const tool = location.pathname.split('/')[1];
    const root = one('#tc-analysis, #tc-explorer, #tc-exchange');
    if (!root) return;
    const title = one('.tc-title',root);
    const target = one('.tc-links',title) || title;
    const select = one('select[name=world]',root);
    // Capture the applied market, even if a player changes the form later.
    const context = {
        parent:root, tool, path:location.pathname, world:select?.value || '',
        worlds:select ? Array.from(select.options,option=>option.value) : [],
        lang:new URLSearchParams(location.search).get('lang')
    };
    const button = el('button','Saved views','tc-view-button');
    button.type = 'button';
    button.setAttribute('aria-haspopup','dialog');
    button.addEventListener('click',async()=>{
        if (button.getAttribute('aria-busy') === 'true') return;
        button.setAttribute('aria-busy','true');
        try {
            views ??= Promise.all([import('./workspace-views.js' + revision), dialogControl('views')]);
            const [{openViews}, control] = await views;
            if (!button.isConnected) return;
            button.textContent = 'Saved views';
            openViews(context, {one,el,...control});
        } catch {
            views = null;
            button.textContent = 'Retry saved views';
        } finally { button.removeAttribute('aria-busy'); }
    });
    target.append(button);
}
if (tools && find && one('meta#ultros-plugin-document')) {
    // Consent documents never start account polling, sockets or guest editors.
    shortcuts();
    appearance();
    enhanceCopy();
    if (one('#tc-plugin [data-plugin-controls]')) {
        import('./workspace-plugin.js' + revision).then(({enable}) => enable({one, all, el}))
            .catch(() => { one('#tc-plugin-status').textContent = 'Could not load connection controls. Reload this page to try again.'; });
    }
} else if (tools && find) {
    suggestions();
    lists();
    if (page) {
        const seen = one('.tc-tools').dataset.changelog;
        if (seen) document.cookie = 'CHANGELOG_SEEN=' + encodeURIComponent(seen) +
            '; Path=/; SameSite=Lax; Max-Age=31536000' + (location.protocol === 'https:' ? '; Secure' : '');
        shortcuts();
        appearance();
        worldSettings();
        enhancePlaces();
        item();
        savedViews();
        afterParse(enhanceResults);
        const viewer=one('.tc-tools').dataset.viewer;
        const alerts=one('#tc-alerts');
        if (viewer || alerts || read('ultros.guest_alerts.v1')?.length || read('ultros.inbox.local.v1')?.length) {
            import('./workspace-inbox.js'+revision).then(({notifications})=>{
                afterParse(()=>notifications({one,all,el,link,viewer,read,revision}));
            }).catch(()=>{
                if(alerts)one('#tc-alert-message').textContent='Browser notifications are unavailable. Open Classic view to retry.';
            });
        }
    } else {
        classicLinks();
    }
}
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
function enhanceCopy(root = document) {
    if (navigator.clipboard) for (const button of all('.tc-copy',root)) {
        button.hidden = false;
        button.addEventListener('click', async () => {
            const name = button.dataset.copy;
            try {
                await navigator.clipboard.writeText(name);
                button.textContent = 'Copied';
                one('#tc-copy-status').textContent = name + ' copied.';
            } catch {
                const selection = window.getSelection();
                const target = one('.tc-target, a, h1',button.parentElement);
                if (target) selection?.selectAllChildren(target);
                button.textContent = 'Select & copy';
                one('#tc-copy-status').textContent = 'Clipboard unavailable. Copy the selected text.';
            }
            const output = one('#tc-copy-status');
            const message = output.textContent;
            setTimeout(() => {
                button.textContent = 'Copy';
                if (output.textContent === message) output.textContent = '';
            }, 2600);
        });
    }
}
function enhanceMaps(root) {
    for (const box of all('.tc-map',root)) {
        const activate = () => {
            if (!(box.open || (box.hasAttribute('popover') && box.matches(':popover-open')))) return;
            box.removeEventListener('toggle', activate);
            import('./workspace-map.js' + revision).then(({enableMap}) => enableMap(box))
                .catch(() => { /* The pin and coordinates are available without scripting. */ });
        };
        box.addEventListener('toggle', activate);
        activate();
    }
}

// A streamed toolbar is usable before analytics finish. Pick up any
// additional comparison fields once the rest of the document arrives.
function enhancePlaces() {
    if (!one('select[data-place]',page)) {
        if (document.readyState === 'loading') afterParse(enhancePlaces);
        return;
    }
    places().then(({locations})=>{
        locations(page);
        if (document.readyState === 'loading') afterParse(()=>locations(page));
        page.addEventListener('ultros:content',event=>locations(event.target));
    }).catch(()=>{ /* Standard form fields still work. */ });
}
function enhanceResults() {
    enhanceMaps(document);
    const runner = one('#tc-runner');
    if (runner) import('./workspace-reference.js' + revision)
        .then(({enable}) => enable(runner)).catch(() => {
            const status = one('#tc-result-status',runner);
            if (status) status.textContent = 'The request console could not load. The cURL example still works in a terminal.';
        });
    if (!one('#overview[data-item]') || one('.tc-study')) all('.tc-tabs').forEach(tabStrip);
    if (one('.tc-copy-access, #tc-group[data-watch=true]')) {
        import('./workspace-access.js' + revision)
            .catch(()=>{ /* The original links and refresh action still work. */ });
    }
    if (one('#tc-characters')) {
        if (one('#tc-wallet-charts .tc-plot')) import('./workspace-chart.js' + revision)
            .then(({exploreChart})=>all('#tc-wallet-charts > section').forEach(root=>exploreChart(one,all,root)))
            .catch(()=>{ /* Chart values are always available as text. */ });
        if (one('#tc-consent')) import('./workspace-wallet.js' + revision)
            .then(({walletControls})=>walletControls({one,all}))
            .catch(()=>{ /* Consent actions remain available in Classic view. */ });
    }
    if (one('#tc-manage .tc-position')) {
        import('./workspace-retainers.js' + revision)
            .then(({enableReorder})=>enableReorder())
            .catch(()=>{ /* The position buttons submit without scripting. */ });
    }
    if (one('#tc-history')) {
        import('./workspace-history.js' + revision).catch(()=>{
            one('#tc-history-status').textContent = 'History could not load. Try refreshing the page.';
        });
    }
    enhanceCopy();
    if (one('#tc-live-toggle[data-feed]')) {
        import('./workspace-live.js' + revision)
            .then(({watchSales})=>watchSales({one}))
            .catch(()=>{ /* The snapshot and refresh link stay available. */ });
    }
    if (one('#tc-retainer-report[data-subscription]:not([data-subscription=""])')) {
        import('./workspace-live.js' + revision)
            .then(({watchRetainers})=>watchRetainers({one,enhanceCopy}))
            .catch(()=>{ /* The report and refresh link work without live updates. */ });
    }
    enhanceRanking();
    if (one('#tc-explorer, #tc-exchange')) {
        Promise.all([import('./workspace-browse.js' + revision),import('./workspace-navigate.js' + revision)])
            .then(([{browse},{navigate}]) => browse({one,enhanceRanking,savedViews,navigate}))
            .catch(() => {}); // Browsing works with the original GETs too.
    }
    const inventory=()=>import('./workspace-inventory.js'+revision);
    for(const button of all('[data-stock-open]')){
        button.hidden=false;
        button.setAttribute('aria-haspopup','dialog');
        button.addEventListener('click',()=>inventory().then(({edit})=>edit(button)).catch(()=>{
            button.textContent='Retry opening stock';
        }));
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
                ? Promise.all([inventory(),import('./workspace-basket.js'+revision),signals()])
                    .then(([stock,{enableBasket},runtime])=>enableBasket(basket,stock,runtime))
                : inventory().then(({pricing})=>pricing({enhanceRanking}));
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
            addEventListener('ultros:stock',activate);
            addEventListener('storage',changed);
        }
    }
    if (one('link[rel=preload][href*="adsbygoogle"]')) import('./workspace-ads.js' + revision);
}
// Only user-opened server controls need the signal runtime. Keep in-flight
// imports tied to their own form, including during Back and rapid re-sorts.
function mountPanel(form, adapter) {
    if (!form.isConnected || panels.has(form)) return;
    const controller = new AbortController();
    panels.set(form, controller);
    const {signal} = controller;
    Promise.all([signals(), adapter()])
        .then(([runtime, setup]) => {
            if (signal.aborted || !form.isConnected) return;
            runtime.mount(form.closest('.tc-column-panel') || form, signal);
            setup(form, {one, all, el, runtime, lifetime:signal});
        })
        .catch(() => {
            controller.abort();
            // Blocked scripts and native GET forms share the same server markup.
        });
}
function enhanceRanking(){
    for (const [form, controller] of panels) {
        if (!form.isConnected) {
            controller.abort();
            panels.delete(form);
        }
    }
    // Keep the same layout when pricing replaces the table, without tying
    // density to filters, shared URLs or the current account.
    const density=one('#tc-dense');
    if (density && !density.dataset.ready) {
        density.dataset.ready = 'true';
        const key = 'ultros.topcoat.dense.v1';
        if (!density.checked && read(key) === true) density.checked = true;
        density.addEventListener('change', () => storageSet(key,density.checked));
        const grid = one('#tc-trades, #tc-explorer table.tc-compact, #tc-exchange table.tc-compact');
        // Native focus scrolling accepts a sliver at the right edge and
        // cannot see the pinned left column. Use the scroller's padding to
        // reveal the whole target. Never move a link under a pointer press.
        grid?.addEventListener('focusin',({target})=>{
            if (density.checked && target.matches(':focus-visible') &&
                target.closest('td,th')?.cellIndex > 0 && grid.offsetWidth > grid.parentElement.clientWidth) {
                target.scrollIntoView({block:'nearest',inline:'nearest',behavior:'instant'});
            }
        });
    }
    const rule=one('#tc-add-rule');
    if (rule && !rule.dataset.ready) {
        rule.dataset.ready = 'true';
        const enhance = () => mountPanel(rule, async () =>
            (await import('./workspace-filters.js' + revision)).setupRule);
        const drawer = rule.closest('details');
        // Closed details can still report layout rectangles. Only Explorer
        // exposes a closed form via CSS, including after rotating a phone.
        if (drawer && !drawer.open && !rule.checkVisibility?.()) {
            const show=()=>{
                drawer.removeEventListener('toggle',show);
                rule.removeEventListener('focusin',show);
                enhance();
            };
            drawer.addEventListener('toggle',show);
            rule.addEventListener('focusin',show);
        } else enhance();
    }
    const columns = one('#tc-columns');
    columns?.addEventListener('beforetoggle', () => {
        mountPanel(columns, async () =>
            (await import('./workspace-columns.js' + revision)).setupColumns);
    }, {once:true});
    if (one('#tc-analysis') && one('#tc-results')) {
        const helpers = {one,all,el,link,enhanceRanking,revision,savedViews};
        if (inspectRanking) inspectRanking(helpers);
        else import('./workspace-analysis.js' + revision)
            .then(({inspector})=>{ inspectRanking = inspector; inspector(helpers); })
            .catch(()=>{ /* Table links and pagination work without enhancements. */ });
    }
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

// Bind lightweight buttons as each table arrives. The picker and storage
// code wait for an explicit add, including on anonymous item visits.
function registerListActions(open) {
    const add = one('#overview .tc-add-link');
    if (add) {
        const {item,name} = one('#overview').dataset;
        add.setAttribute('aria-haspopup', 'dialog');
        add.addEventListener('click',event=>{
            if (event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
            event.preventDefault();
            open([{id:Number(item), name, quantity:1, quality:add.dataset.listQuality, href:add.href}]);
        });
    }
    // Analyzer results may arrive after the rest of the page.
    function enhanceRows(root) {
        const groups = new Map();
        for (const cell of all('th[data-list-item]',root)) {
            const anchor = one('a',cell);
            const {listItem,listQuality} = cell.dataset;
            const item = {
                id:Number(listItem), get quantity(){return Number(cell.dataset.listQuantity || 1);}, quality:listQuality,
                name:(one('span',anchor)?.firstChild || anchor).textContent.trim(),
                href:anchor.pathname+'?full=1#item-add-to-list'
            };
            const button = el('button','','tc-list-pick');
            button.type = 'button';
            button.title = 'Add ' + item.name + ' to a list';
            button.setAttribute('aria-label', button.title);
            button.setAttribute('aria-haspopup','dialog');
            button.addEventListener('click',()=>open([item]));
            const choice = el('div','','tc-list-choice');
            anchor.replaceWith(choice);
            choice.append(anchor,button);
            const table = cell.closest('[data-list-batch]');
            if (!table) continue;
            if (!groups.has(table)) groups.set(table,[]);
            groups.get(table).push(item);
        }
        for (const [table, items] of groups) {
            const label = table.dataset.listBatch;
            const button = el('button',label,'tc-view-button tc-list-batch');
            button.type = 'button';
            button.setAttribute('aria-haspopup','dialog');
            button.addEventListener('click',()=>open(items.filter(item=>item.quantity>0),label));
            table.closest('.tc-scroll').before(button);
        }
    }
    afterParse(()=>enhanceRows(document));
    document.addEventListener('ultros:offers',event=>enhanceRows(event.target));
}
