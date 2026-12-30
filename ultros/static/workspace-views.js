// Classic grid queries include filters, layout and sometimes a pinned world.
// Replay known columns and filters in the server view. Keep records
// as read-only and keep beta filters in their own namespace.
const i18n = () => globalThis.__ultrosI18n;
const loc = () => i18n()?.locale?.() || (typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en';
const t = (key, fallback, vars) => i18n()?.t?.(key, vars, '') || fallback;
const validEntry = entry => entry && typeof entry.name === 'string' &&
    typeof entry.query === 'string' && entry.query.length <= 16384;

// A denied scope stays in memory for this document. Never copy its edits
// over a collection we could not read, even if storage becomes available.
const temporary = new Map();
const temporaryNotice = {
    en:'Browser storage is blocked. View changes last until you leave or reload this page.',
    ja:'ブラウザーのストレージがブロックされています。ビューの変更はこのページを離れるか再読み込みするまで有効です。',
    de:'Der Browserspeicher ist blockiert. Änderungen an Ansichten bleiben erhalten, bis du die Seite verlässt oder neu lädst.',
    fr:'Le stockage du navigateur est bloqué. Les modifications des vues restent disponibles jusqu’à ce que vous quittiez ou rechargiez cette page.',
    ko:'브라우저 저장소가 차단되었습니다. 보기 변경 사항은 이 페이지를 떠나거나 새로고침할 때까지 유지됩니다.',
    cn:'浏览器存储已被禁用。对视图的更改仅在离开或重新加载此页面前有效。',
    tc:'瀏覽器儲存空間已遭封鎖。檢視變更只會保留到您離開或重新載入此頁面為止。'
};
function records(key, fallback) {
    if (temporary.has(key)) return temporary.get(key);
    let raw;
    try { raw = localStorage.getItem(key); }
    catch (error) {
        if (!fallback) throw error;
        temporary.set(key, fallback);
        return fallback;
    }
    // Corrupt data must still block editing.
    const value = JSON.parse(raw ?? '[]');
    if (!Array.isArray(value) || !value.every(validEntry)) throw new Error('Invalid view data');
    return value;
}

function storeViews(key, entries) {
    if (!temporary.has(key)) {
        try { localStorage.setItem(key, JSON.stringify(entries)); return; }
        catch (error) {
            if (error.name !== 'SecurityError' && error.name !== 'NotAllowedError') throw error;
        }
    }
    temporary.set(key, entries);
}

export function viewLink(context, entry, advanced) {
    const {tool, path, world, lang, worlds} = context;
    const params = new URLSearchParams(entry.query);
    params.delete('lang');
    params.delete('full');
    if (lang) params.set('lang', lang);
    let destination = path;
    if (advanced) {
        params.set('full', '1');
        params.set('v', '1');
        if (tool !== 'flip-finder') params.delete('world');
        if (tool === 'items' || tool === 'currency-exchange') {
            if (world) params.set('world', world);
        } else {
            const pinned = tool === 'flip-finder' && entry.world;
            if (pinned && !worlds.includes(pinned)) return null;
            const selected = pinned || world;
            destination = '/' + tool + (selected ? '/' + encodeURIComponent(selected) : '');
        }
    } else {
        // A stored string can only select filters on this tool. Never use
        // localStorage as a URL or a path to navigate to.
        params.delete('page');
        // Carry only the applied market across views. In Flip Finder the
        // independently selected buying market lives in the source field.
        if (entry.followWorld === true) {
            params.delete('world');
            if (world) params.set('world',world);
        }
        if (tool==='scrip-sources'||tool==='venture-analyzer') params.delete('item');
        if (tool !== 'items' && tool !== 'currency-exchange') destination = '/' + tool;
        // An intentionally empty saved view must not restore a default.
        if (![...params.keys()].some(k=>k!=='world'&&k!=='lang'))params.set('page','1');
    }
    const query = params.toString();
    return destination + (query ? '?' + query : '');
}

function landingView(context,holder,{send,invalidatePrefetches},announce,prefs,signal) {
    const {tool,world,lang}=context;
    const [use,clear]=holder.querySelectorAll('button');
    const catalog=tool==='items'||tool==='currency-exchange';
    const path=catalog?context.path:'/'+tool+'/'+encodeURIComponent(world);
    const query=new URLSearchParams();
    if (catalog && world) query.set('world',world);
    if (lang) query.set('lang',lang);
    const url=path+(query.size?'?'+query:'');
    holder.querySelector('a').href=url;
    function refresh() {
        let state = '';
        try { state = prefs.hasDefault(tool) ? 'saved' : 'new'; }
        catch { /* Hide defaults when cookie access is blocked. */ }
        send(holder,'landing',state);
    }
    function write(query){
        try{
            if(!prefs.write(tool,query,invalidatePrefetches)){
                announce('view_too_long','Too many filters. Try a shorter view.');
                return;
            }
            if(query===null)use.focus();
            refresh();
            if(query===null)announce('view_default_cleared','Beta default cleared.');
            else announce('default_saved','Default updated on this device.');
        }catch{announce('view_default_failed','Could not update the default. Check your browser’s cookie and storage settings.');}
    }
    use.addEventListener('click',()=>write(prefs.current(context)));
    clear.addEventListener('click',()=>write(null));
    // Small defaults only update a cookie, so no storage event fires.
    window.addEventListener('focus',refresh,{signal});
    window.addEventListener('pageshow',event=>{if(event.persisted)refresh();},{signal});
    refresh();
}

export function viewContext(parent) {
    const select = parent.querySelector('select[name=world]');
    const path = location.pathname, tool = path.split('/')[1];
    const world = select?.querySelector('option[selected]')?.value ?? select?.options[0]?.value ?? '';
    return {
        parent, tool, path, world,
        worlds:select ? Array.from(select.options, option => option.value) : [],
        lang:new URLSearchParams(location.search).get('lang')
    };
}

export function openViews(context, {one, el, runtime, template, pageSignal, prefs}) {
    const {tool, path, world, parent} = context;
    const grid = tool === 'items' ? 'item-explorer' : tool;
    const classic = tool === 'flip-finder' ? 'ultros.flipfinder' : 'ultros.grid.' + grid + '-grid';
    const defaults = tool === 'flip-finder' ? classic : 'ultros.grid.' + tool + '-grid';
    // Category and exchange details have different filters on each path.
    const scope = tool === 'items' || tool === 'currency-exchange' ? path : tool;
    const key = 'ultros.topcoat.views.' + scope;
    const dialog = document.importNode(template, true);
    const life = new AbortController();
    const {send} = runtime;
    runtime.mount(dialog, life.signal);
    const form = one('form', dialog);
    const field = one('input', form);
    const market = one('select', form);
    const status = one('[role=status]', dialog);
    // The dialog and the dictionary load independently. Refresh labels on
    // the current rows without replacing focused controls or reading storage.
    let report;
    const announce = (key, fallback, vars) => {
        report = () => send(status, 'message', loc()==='en' ? fallback : t(key, fallback, vars));
        report();
    };
    let pendingLabels;
    if (loc() !== 'en' && !i18n()?.ready?.()) {
        pendingLabels = [];
        document.addEventListener('ultros:translations', () => {
            report?.();
            for (const update of pendingLabels) update();
            pendingLabels = null;
        }, {once:true, signal:life.signal});
    }
    function localizedRow(template, fields, labels) {
        const row = runtime.instantiate(template, {...fields, ...labels()});
        pendingLabels?.push(() => {
            for (const [key, value] of Object.entries(labels())) send(row, key, value);
        });
        return row;
    }
    const beta = one('.tc-saved-views', dialog);
    const legacy = one('.tc-classic-views', dialog);
    const original = legacy.lastElementChild;
    const saved=one('#tc-saved-row',dialog), classicRow=one('#tc-classic-row',dialog);
    const entriesByRow=new WeakMap();
    // Keep already displayed views if the browser revokes access mid-edit.
    let displayed = [];
    const readViews = () => records(key, displayed);
    beta.onclick=event=>{
        const entry=entriesByRow.get(event.target.closest('button')?.closest('.tc-view-row'));
        if(!entry)return;
        try {
            const next=readViews().filter(v=>v.name!==entry.name || v.query!==entry.query);
            storeViews(key,next);
            draw();
            field.focus();
            if (!temporary.has(key)) announce('view_removed', entry.name+' removed.', {name:entry.name});
        } catch { unavailable(); }
    };
    send(form, 'tool', tool);
    send(form, 'market', world);
    one('.tc-title button', dialog).addEventListener('click',()=>dialog.close());
    if ((parent.id==='tc-analysis' && world) || parent.id==='tc-explorer' || parent.id==='tc-exchange') {
        landingView(context,one('.tc-default-view', dialog),runtime,announce,prefs,life.signal);
    }
    const unavailable = () => { announce('view_storage_failed','Could not save views. Check your browser storage settings.'); };
    function draw() {
        if (pendingLabels) pendingLabels.length = 0;
        beta.replaceChildren();
        original.replaceChildren();
        try {
            displayed = readViews();
            send(form, 'readable', true);
            if (temporary.has(key)) announce('view_temporary', temporaryNotice[loc()] ?? temporaryNotice.en);
        } catch {
            displayed = [];
            send(form, 'readable', false);
            announce('view_read_failed','Saved filters could not be read. Existing data was left in place.');
        }
        for (const entry of displayed) {
            const row = localizedRow(saved, {title:entry.name, url:viewLink(context,entry,false)}, () => ({
                label:(loc()==='en'?'Remove':t('delete_view','Remove'))+' '+entry.name,
                market:entry.followWorld===true?t('view_follow','Current world'):new URLSearchParams(entry.query).get('world')||''
            }));
            entriesByRow.set(row,entry);
            beta.append(row);
        }
        let views = [];
        try {
            const fallback = localStorage.getItem(defaults + '.default_view');
            if (fallback !== null && fallback.length <= 16384) views.push({query:fallback});
            views.push(...records(classic + '.views'));
        } catch {
            const warning = el('p');
            const update = () => { warning.textContent = t('view_classic_failed','Advanced views could not be read.'); };
            update();
            pendingLabels?.push(update);
            original.append(warning);
        }
        for (const entry of views) {
            const href = viewLink(context,entry,true);
            if (!href) continue;
            const target=new URL(href,location.origin);
            target.searchParams.delete('full');
            target.searchParams.delete('page');
            original.append(localizedRow(classicRow, {url:href, local:target.pathname+target.search}, () => {
                const name = entry.name ?? t('view_default','My default');
                return {
                    title:name+(entry.world?' · '+entry.world:''),
                    label:t('view_open','Open '+name+' here',{name}),
                };
            }));
        }
        send(legacy, 'entries', !!one('.tc-view-pair',original));
    }
    form.addEventListener('submit',event=>{
        event.preventDefault();
        const name = field.value.trim();
        if (!name) {
            announce('view_name_required','Enter a name for this view.');
            field.focus();
            return;
        }
        const params=prefs.current(context);
        const followWorld=market.value==='follow';
        if(followWorld)params.delete('world');
        const query = params.toString();
        if (query.length > 16384) {
            announce('view_too_long','Too many filters. Try a shorter view.');
            return;
        }
        try {
            const entries = readViews();
            if (entries.some(v=>v.name.toLowerCase() === name.toLowerCase())) {
                announce('view_duplicate','That name is already in use.');
                field.focus();
                return;
            }
            // Older records keep their pinned market, even after an upgrade.
            const entry=followWorld?{name,query,followWorld}:{name,query};
            storeViews(key,[...entries,entry]);
            field.value = '';
            draw();
            if (!temporary.has(key)) announce('view_saved', name + ' saved.', {name});
        } catch { unavailable(); }
    });
    const refresh = event => {
        if (!event.key || [key, classic + '.views', defaults + '.default_view'].includes(event.key)) draw();
    };
    window.addEventListener('storage',refresh,{signal:life.signal});
    const dispose = ()=>{life.abort();dialog.remove();};
    pageSignal.addEventListener('abort',dispose,{once:true,signal:life.signal});
    dialog.addEventListener('close',dispose,{once:true});
    try {
        parent.append(dialog);
        draw();
        runtime.flush();
        dialog.showModal();
    } catch (error) {
        dispose();
        throw error;
    }
}
