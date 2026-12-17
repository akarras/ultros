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

function landingView(context,el,link,status,current) {
    const {tool,world,lang}=context;
    const holder=el('div','','tc-default-view');
    const note=el('p','','tc-dim');
    const buttons=el('div','','tc-controls');
    const use=el('button','Set as default');
    use.type='button';
    const clear=el('button','Clear default');
    clear.type='button';
    const catalog=tool==='items'||tool==='currency-exchange';
    const path=catalog?context.path:'/'+tool+'/'+encodeURIComponent(world);
    const query=new URLSearchParams();
    if (catalog && world) query.set('world',world);
    if (lang) query.set('lang',lang);
    const url=path+(query.size?'?'+query:'');
    const go=link(url,'Open default');
    buttons.append(use,go,clear);
    holder.append(note,buttons);
    const read=()=>document.cookie.split(';').map(s=>s.trim()).find(s=>s.startsWith('ultros_tc_view_'+tool+'='));
    function refresh(){
        const saved=read();
        if(tool==='items'){
            note.textContent='Use these filters and columns across item categories. The link chooses the category and world.';
        }else if(tool==='currency-exchange'){
            note.textContent='Use these filters and columns for every currency. Enter each balance separately.';
        }else{
            note.textContent=saved?'Your beta default applies on any world. Links with their own filters still open as shared.':
                'Start this analyzer with the current filters and columns on any world. Your classic default stays unchanged.';
        }
        clear.hidden=go.hidden=!saved;
        use.textContent=saved?'Replace default':'Set as default';
    }
    function write(query){
        const cookie=viewCookie(tool,query,location.protocol==='https:');
        if(!cookie){status.textContent='This view is too large for a default. Save it by name instead.';return;}
        try{
            document.cookie=cookie;
            if(query===null ? read()!==undefined : read()!==cookie.split(';')[0])throw Error();
            if(query===null)use.focus();
            refresh();
            status.textContent=query===null?'Beta default cleared.':'Default updated on this device.';
        }catch{status.textContent='Could not update the default. Check your cookie settings.';}
    }
    use.addEventListener('click',()=>write(current().toString()));
    clear.addEventListener('click',()=>write(null));
    try{refresh();}catch{return null;}
    return holder;
}

export function openViews(context, {el, link}) {
    const {tool, path, world, parent} = context;
    const grid = tool === 'items' ? 'item-explorer' : tool;
    const classic = tool === 'flip-finder' ? 'ultros.flipfinder' : 'ultros.grid.' + grid + '-grid';
    const defaults = tool === 'flip-finder' ? classic : 'ultros.grid.' + tool + '-grid';
    // Category and exchange details have different filters on each path.
    const scope = tool === 'items' || tool === 'currency-exchange' ? path : tool;
    const key = 'ultros.topcoat.views.' + scope;
    const dialog = el('dialog');
    dialog.id = 'tc-views';
    dialog.setAttribute('aria-labelledby','tc-views-title');
    const header = el('div','','tc-title');
    const title = el('h2','Saved views');
    title.id = 'tc-views-title';
    const close = el('button','Close');
    close.type = 'button';
    close.addEventListener('click',()=>dialog.close());
    header.append(title, close);
    const note = el('p', 'Save the applied filters and columns on this device.','tc-dim');
    const form = el('form','','tc-controls');
    const label = el('label','View name');
    const field = el('input');
    field.autocomplete = 'off';
    field.required = true;
    field.maxLength = 64;
    label.append(field);
    const save = el('button','Save');
    save.type = 'submit';
    form.append(label);
    const market=el('select');
    if (world) {
        const scope=el('label',tool==='flip-finder'?'Sell on':'Market');
        market.name='view-market';
        market.append(new Option('Always '+world,'pin'),new Option('Current world','follow'));
        scope.append(market);
        form.append(scope);
    }
    form.append(save);
    const status = el('p');
    status.setAttribute('role','status');
    const beta = el('div');
    const original = el('div');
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
    dialog.append(header,note,form,status,beta);
    if ((parent.id==='tc-analysis' && world) || parent.id==='tc-explorer' || parent.id==='tc-exchange') {
        const landing=landingView(context,el,link,status,current);
        if(landing)dialog.append(landing);
    }
    dialog.append(original);
    const unavailable = () => { status.textContent = 'Could not save views. Check your browser storage settings.'; };
    function draw() {
        beta.replaceChildren();
        original.replaceChildren();
        let entries = [];
        try { entries = records(key); } catch {
            save.disabled = true;
            status.textContent = 'Saved filters could not be read. Existing data was left in place.';
        }
        for (const entry of entries) {
            const row = el('div','','tc-view-row');
            const remove = el('button','Remove');
            remove.type = 'button';
            remove.setAttribute('aria-label','Remove ' + entry.name);
            remove.addEventListener('click',()=>{
                try {
                    const next = records(key).filter(v=>v.name !== entry.name || v.query !== entry.query);
                    localStorage.setItem(key,JSON.stringify(next));
                    draw();
                    field.focus();
                    status.textContent = entry.name + ' removed.';
                } catch { unavailable(); }
            });
            const title=el('div');
            title.append(link(viewLink(context,entry,false),entry.name));
            const market=entry.followWorld===true?'Current world':new URLSearchParams(entry.query).get('world');
            if (market) title.append(el('small',market,'tc-dim'));
            row.append(title,remove);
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
            if (!original.querySelector('h3')) {
                original.append(el('h3','Classic views'));
                original.append(el('small','Open here keeps compatible filters and columns. Other views open in the advanced table.','tc-dim'));
            }
            const a = link(href,entry.name + (entry.world ? ' · ' + entry.world : '') + ' ↗');
            a.className = 'tc-view-row';
            const group=el('div','','tc-view-pair');
            const target=new URL(href,location.origin);
            target.searchParams.delete('full');
            target.searchParams.delete('page');
            const here=link(target.pathname+target.search,'Open here');
            here.setAttribute('aria-label','Open '+entry.name+' here');
            group.append(a,here);
            original.append(group);
        }
    }
    form.addEventListener('submit',event=>{
        event.preventDefault();
        const name = field.value.trim();
        if (!name) {
            status.textContent = 'Enter a name for this view.';
            field.focus();
            return;
        }
        const params=current();
        const followWorld=market.value==='follow';
        if(followWorld)params.delete('world');
        const query = params.toString();
        if (query.length > 16384) {
            status.textContent = 'Too many filters. Try a shorter view.';
            return;
        }
        try {
            const entries = records(key);
            if (entries.some(v=>v.name.toLowerCase() === name.toLowerCase())) {
                status.textContent = 'That name is already in use.';
                field.focus();
                return;
            }
            // Older records keep their pinned market, even after an upgrade.
            const entry=followWorld?{name,query,followWorld}:{name,query};
            localStorage.setItem(key,JSON.stringify([...entries,entry]));
            field.value = '';
            draw();
            status.textContent = name + ' saved.';
        } catch { unavailable(); }
    });
    const refresh = event => {
        if (!event.key || [key, classic + '.views', defaults + '.default_view'].includes(event.key)) draw();
    };
    window.addEventListener('storage',refresh);
    dialog.addEventListener('close',()=>{
        window.removeEventListener('storage',refresh);
        dialog.remove();
    },{once:true});
    parent.append(dialog);
    draw();
    dialog.showModal();
}
