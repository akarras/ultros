// Classic grid queries include filters, layout and sometimes a pinned world.
// Replay known columns and filters in the server view. Keep records
// as read-only and keep beta filters in their own namespace.
const validEntry = entry => entry && typeof entry.name === 'string' &&
    typeof entry.query === 'string' && entry.query.length <= 16384;

function records(key) {
    const value = JSON.parse(localStorage.getItem(key) ?? '[]');
    if (!Array.isArray(value) || !value.every(validEntry)) throw new Error('Invalid view data');
    return value;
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

// A default always follows the market selected on entry. Only explicit
// choices write a cookie.
export function viewCookie(tool,query,secure) {
    if (!/^[a-z]+(?:-[a-z]+)*$/.test(tool)) return null;
    const params=new URLSearchParams(query||'');
    for (const k of ['lang','world','full','page']) params.delete(k);
    if (tool==='scrip-sources'||tool==='venture-analyzer') params.delete('item');
    if (tool==='items') params.delete('category');
    if (tool==='currency-exchange') params.delete('currency_amount');
    params.set('page','1');
    const clear=query===null;
    const value=clear?'':encodeURIComponent(params.toString());
    const text='ultros_tc_view_'+tool+'='+value+'; Path=/'+tool+'; SameSite=Lax; Max-Age='+
        (clear?'0':'31536000')+(secure?'; Secure':'');
    return text.length<=3500?text:null;
}

function landingView(context,holder,send,announce,current) {
    const {tool,world,lang}=context;
    const [use,clear]=holder.querySelectorAll('button');
    const catalog=tool==='items'||tool==='currency-exchange';
    const path=catalog?context.path:'/'+tool+'/'+encodeURIComponent(world);
    const query=new URLSearchParams();
    if (catalog && world) query.set('world',world);
    if (lang) query.set('lang',lang);
    const url=path+(query.size?'?'+query:'');
    holder.querySelector('a').href=url;
    const read=()=>document.cookie.split(';').map(s=>s.trim()).find(s=>s.startsWith('ultros_tc_view_'+tool+'='));
    const refresh=()=>send(holder,'landing',read()?'saved':'new');
    function write(query){
        const cookie=viewCookie(tool,query,location.protocol==='https:');
        if(!cookie){announce('This view is too large for a default. Save it by name instead.');return;}
        try{
            document.cookie=cookie;
            if(query===null ? read()!==undefined : read()!==cookie.split(';')[0])throw Error();
            if(query===null)use.focus();
            refresh();
            announce(query===null?'Beta default cleared.':'Default updated on this device.');
        }catch{announce('Could not update the default. Check your cookie settings.');}
    }
    use.addEventListener('click',()=>write(current().toString()));
    clear.addEventListener('click',()=>write(null));
    try{refresh();}catch{ /* Keep defaults hidden if cookie access is blocked. */ }
}

export function openViews(context, {one, el, runtime, template}) {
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
    const announce = text => send(status, 'message', text);
    const beta = one('.tc-saved-views', dialog);
    const legacy = one('.tc-classic-views', dialog);
    const original = legacy.lastElementChild;
    const clone = selector => document.importNode(one(selector, dialog).content.firstElementChild, true);
    send(form, 'tool', tool);
    send(form, 'market', world);
    one('.tc-title button', dialog).addEventListener('click',()=>dialog.close());
    // A classic Flip Finder link can have its sell world in the path and
    // its buy world in ?world=. The mode link has normalized that to ?source=.
    function current(){
        const mode=tool==='flip-finder' && parent.querySelector('.tc-flip-modes a[aria-current=true]');
        const filters=new URLSearchParams(mode?mode.search:location.search);
        for(const k of ['page','full','lang'])filters.delete(k);
        if(tool==='scrip-sources'||tool==='venture-analyzer')filters.delete('item');
        if(world)filters.set('world',world);
        return filters;
    }
    if ((parent.id==='tc-analysis' && world) || parent.id==='tc-explorer' || parent.id==='tc-exchange') {
        landingView(context,one('.tc-default-view', dialog),send,announce,current);
    }
    const unavailable = () => { announce('Could not save views. Check your browser storage settings.'); };
    function draw() {
        beta.replaceChildren();
        original.replaceChildren();
        let entries = [];
        try {
            entries = records(key);
            send(form, 'readable', true);
        } catch {
            send(form, 'readable', false);
            announce('Saved filters could not be read. Existing data was left in place.');
        }
        for (const entry of entries) {
            const row = clone('#tc-saved-row');
            const remove = one('button', row);
            remove.setAttribute('aria-label','Remove ' + entry.name);
            remove.addEventListener('click',()=>{
                try {
                    const next = records(key).filter(v=>v.name !== entry.name || v.query !== entry.query);
                    localStorage.setItem(key,JSON.stringify(next));
                    draw();
                    field.focus();
                    announce(entry.name + ' removed.');
                } catch { unavailable(); }
            });
            const title=one('a',row);
            title.href=viewLink(context,entry,false);
            title.textContent=entry.name;
            const market=entry.followWorld===true?'Current world':new URLSearchParams(entry.query).get('world');
            const subtitle=one('small',row);
            if (market) subtitle.textContent=market;
            else subtitle.remove();
            beta.append(row);
        }
        let views = [];
        try {
            const fallback = localStorage.getItem(defaults + '.default_view');
            if (fallback !== null && fallback.length <= 16384) views.push({name:'My default',query:fallback});
            views.push(...records(classic + '.views'));
        } catch { original.append(el('p','Advanced views could not be read.')); }
        for (const entry of views) {
            const href = viewLink(context,entry,true);
            if (!href) continue;
            const group=clone('#tc-classic-row');
            const [a,here]=group.querySelectorAll('a');
            a.href=href;
            a.textContent=entry.name + (entry.world ? ' · ' + entry.world : '') + ' ↗';
            const target=new URL(href,location.origin);
            target.searchParams.delete('full');
            target.searchParams.delete('page');
            here.href=target.pathname+target.search;
            here.setAttribute('aria-label','Open '+entry.name+' here');
            original.append(group);
        }
        send(legacy, 'entries', !!one('.tc-view-pair',original));
    }
    form.addEventListener('submit',event=>{
        event.preventDefault();
        const name = field.value.trim();
        if (!name) {
            announce('Enter a name for this view.');
            field.focus();
            return;
        }
        const params=current();
        const followWorld=market.value==='follow';
        if(followWorld)params.delete('world');
        const query = params.toString();
        if (query.length > 16384) {
            announce('Too many filters. Try a shorter view.');
            return;
        }
        try {
            const entries = records(key);
            if (entries.some(v=>v.name.toLowerCase() === name.toLowerCase())) {
                announce('That name is already in use.');
                field.focus();
                return;
            }
            // Older records keep their pinned market, even after an upgrade.
            const entry=followWorld?{name,query,followWorld}:{name,query};
            localStorage.setItem(key,JSON.stringify([...entries,entry]));
            field.value = '';
            draw();
            announce(name + ' saved.');
        } catch { unavailable(); }
    });
    const refresh = event => {
        if (!event.key || [key, classic + '.views', defaults + '.default_view'].includes(event.key)) draw();
    };
    window.addEventListener('storage',refresh,{signal:life.signal});
    const dispose = ()=>{life.abort();dialog.remove();};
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
