// Loaded on first use. The server owns the list of valid values. A seller
// can pick a world, for example, while a buyer may be allowed a whole DC.
const i18n = () => globalThis.__ultrosI18n;
const loc = () => {
    const fn = i18n()?.locale;
    if (fn) return fn();
    const raw = ((typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en').trim().toLowerCase().replace(/_/g, '-');
    if (raw === 'zh-hans' || raw.startsWith('zh-cn') || raw === 'zh') return 'cn';
    if (raw === 'zh-hant' || raw.startsWith('zh-tw') || raw.startsWith('zh-hk') || raw.startsWith('zh-mo')) return 'tc';
    const base = raw.split('-')[0];
    return ['en', 'ja', 'de', 'fr', 'cn', 'ko', 'tc'].includes(base) ? base : 'en';
};
const t = (key, fallback, vars) => (i18n()?.t && i18n().locale?.() !== 'en') ? i18n().t(key, vars, fallback) : fallback;
const aliases = {'North-America':'na',Europe:'eu',Japan:'jp',Oceania:'oce',中国:'cn',繁中服:'tw',한국:'kr'};
const normalize = s=>s.normalize('NFKC').toLowerCase().replace(/[\s-]/g,'');

export function places(areas, values) {
    const allowed = new Set(values);
    const choices = [];
    function build(info, parents) {
        const {name,id} = info;
        const level = parents.length;
        const kind = ['Region','Datacenter','World'][level];
        const value = [name,kind+'-'+id,JSON.stringify({[kind]:id})].find(v=>allowed.has(v));
        const node = {name,norm:normalize(name),label:name.replaceAll('-',' '),level,parents,value};
        if (value) {
            choices.push(node);
            // A region and its only DC can share a name. Plain name
            // options represent one choice, typed list IDs represent two.
            allowed.delete(value);
        }
        node.children = (info.datacenters || info.worlds || [])
            .map(child=>build(child,[...parents,node])).filter(Boolean);
        return value || node.children.length ? node : null;
    }
    const regions = areas.map(area=>build(area,[])).filter(Boolean);
    return {regions,choices};
}

export function matches(choices, input) {
    const query = normalize(input);
    if (!query) return [];
    // "NA" is an intentional region shortcut, not a partial match for
    // Ragnarok. Keep the three levels together within that region.
    const region = Object.keys(aliases).find(key=>aliases[key]===query);
    if (region) return choices.filter(place=>(place.parents[0] || place).name===region);
    const groups = [[],[],[],[]];
    for (const place of choices) {
        const name = place.norm ?? normalize(place.name);
        if (name === query) groups[0].push(place);
        else if (name.startsWith(query)) groups[1].push(place);
        else if (name.includes(query)) groups[2].push(place);
        else if (place.parents.some(p=>(p.norm ?? normalize(p.name)).includes(query))) groups[3].push(place);
    }
    return groups.flat();
}

function element(tag,cls,text) {
    const el = document.createElement(tag);
    if (cls) el.className = 'wp-'+cls;
    if (text) el.textContent = text;
    return el;
}
export function choose({select,trigger,title,areas,runtime,template,search}) {
    if (document.getElementById('tc-place-dialog')) return;
    const options = Array.from(select.options).filter(o=>!o.matches(':disabled,[hidden]') && !o.closest('optgroup[hidden]'));
    const {regions,choices} = places(areas,options.map(o=>o.value));
    if (!choices.length) throw new Error('Missing world directory');
    const clear = !select.required && options.find(o=>!o.value);
    const current = choices.find(p=>p.value === select.value);
    const homeName = document.querySelector('#tc-world-form [name=home]')?.dataset.value ||
        document.querySelector('[data-home]')?.dataset.home;
    const home = choices.find(p=>p.level===2 && p.name===homeName);
    const last = Math.max(...choices.map(p=>p.level));
    const broad = choices.some(p=>p.level<last);
    // Comparisons exclude the current market. Open near it even when
    // the actual world cannot be selected (e.g. Buy on vs Sell on).
    const nearby = select.form?.querySelector('select[name=world]')?.value ||
        document.querySelector('.tc-market-bar select[name=market], [name=tc-region]:checked')?.value ||
        homeName;
    const adjacent = areas.flatMap(r=>r.datacenters)
        .find(c=>c.name===nearby || c.worlds.some(w=>w.name===nearby));
    const base = regions.flatMap(r=>r.children).find(c=>c.name===adjacent?.name) ||
        regions.find(r=>r.name===nearby);
    const initial = current || base || home;
    let region = initial?.parents[0] || initial || regions[0];
    let dc = initial?.parents[1] || (initial?.level===1 ? initial : region.children[0]);
    const initialStep = initial ? Math.min(initial.level+1,last) : 0;
    const dialog = document.importNode(template,true);
    const get = selector=>dialog.querySelector(selector);
    const levels = [t('region', 'Region'), t('datacenter', 'Data center'), t('world', 'World')];
    const isEn = loc() === 'en';
    if (!broad) {
        if (isEn) get('.wp-title').textContent = ['Choose a region','Choose a data center','Choose a world'][last];
        else if (last === 2) get('.wp-title').textContent = t('choose_world', 'Choose a world');
        else get('.wp-title').textContent = levels[last];
    }
    const path = get('.wp-current');
    path.append(element('span',null,current ? current===home ? t('home_world', 'Home') : (isEn ? 'Current' : title) : title));
    if (current) {
        for (const p of [...current.parents,current]) path.append(element(p===current?'strong':'span',null,p.label));
    } else path.append(element('strong',null,clear?.label || t('choose_world', 'Choose below')));
    const close = get('.wp-head button');
    close.addEventListener('click',()=>dialog.close());
    const find = get('.wp-search input');
    if (isEn) {
        if (last===0) find.placeholder = 'Find a region';
        find.setAttribute('aria-label',['Find a region','Find a data center or region','Find a world, data center or region'][last]);
    } else if (last===0) {
        find.placeholder = t('search', 'Find a region');
    }
    get('.wp-search button').addEventListener('click',()=>{ updateSearch(''); find.focus(); });
    const browse = get('.wp-browse');
    const tabs = get('.wp-tabs');
    const columns = get('.wp-columns');
    columns.style.setProperty('--levels',last+1);
    while (columns.children.length>last+1) columns.lastElementChild.remove();
    while (tabs.children.length>last) tabs.lastElementChild.remove();
    const entire = get('.wp-all');
    const results = get('.wp-results');
    const status = get('.wp-status');
    const list = get('.wp-list');
    const tools = get('.wp-tools');
    const life = new AbortController();
    runtime.mount(dialog,life.signal);
    if(clear)runtime.send(tools,'resetlabel',clear.label);
    if(home && home!==current)runtime.send(tools,'homeworld',home.label);
    get('.wp-reset').onclick=()=>commit('');
    get('.wp-home').onclick=()=>commit(home.value);
    for (const tab of tabs.children) {
        tab.value = String(last);
        tab.addEventListener('click',()=>queueMicrotask(()=>focusLevel(activeLevel())));
    }

    function activeLevel() {
        return Number(columns.querySelector('[data-shown]')?.dataset.level ?? initialStep);
    }
    function showLevel(level) {
        runtime.send(browse,'levelchange',level);
    }
    function updateSearch(value) {
        find.value = value;
        find.dispatchEvent(new Event('input'));
    }

    function commit(value) {
        dialog.close();
        if (!select.isConnected || select.value === value) return;
        const previous = select.selectedIndex;
        select.value = value;
        select.dispatchEvent(new Event('input',{bubbles:true}));
        select.dispatchEvent(new Event('change',{bubbles:true}));
        if (select.closest('.tc-market-bar')) {
            select.form.requestSubmit();
            // Keep the displayed market paired with the prices on screen
            // until the response replaces both (or the request is canceled).
            select.selectedIndex = previous;
            select.dispatchEvent(new Event('ultros:place-reset'));
        }
    }
    // Reuse each choice across searches and drill-downs. Keep normalization
    // and ranking local so typing still works with the network disconnected.
    const targets=new WeakMap();
    const templates = {
        result: get('#wp-result'),
        region: get('#wp-region'),
        leaf: get('#wp-leaf'),
        scope: get('#wp-scope'),
    };
    function option(p,search=false){
        const key=search?'result':'option';
        if(!p[key]){
            const branch=!search && p.children.length;
            const tmpl=search?templates.result:branch?templates.region:templates.leaf;
            const values={label:p.label};
            if(!branch)values.status=p===current?'current':p===home?'home':'';
            if(search)values.parent=[...p.parents.map(parent=>parent.label),...(p.level===2?[]:[levels[p.level]])].join(' › ');
            p[key]=runtime.instantiate(tmpl,values);
            targets.set(p[key],p);
        }
        return p[key];
    }
    function activate(event){
        const p=targets.get(event.target.closest('button'));
        if(!p)return;
        if(event.currentTarget===columns)pick(p);
        else commit(p.value);
    }
    for(const group of [columns,list,entire])group.onclick=activate;
    function pick(p) {
        if (!p.children.length) return commit(p.value);
        if (p.level===0) {
            region = p;
            dc = [current,home].find(place=>place?.parents[0]===p && place.level>=1);
            dc = dc?.parents[1] || dc || p.children[0];
        } else dc = p;
        draw();
        showLevel(p.level+1);
        queueMicrotask(()=>focusLevel(p.level+1));
    }
    function focusLevel(level) {
        const panel = columns.children[level];
        if (!panel) return;
        const focus = ()=>{
            const target = panel.querySelector('[aria-current],[aria-pressed=true]') || panel.querySelector('button');
            target?.focus({preventScroll:true});
            target?.scrollIntoView({block:'nearest'});
        };
        if (level !== activeLevel() && !panel.getClientRects().length) {
            showLevel(level);
            queueMicrotask(focus);
        } else focus();
    }
    function draw() {
        entire.replaceChildren();
        const groups = [regions,region.children,dc?.children];
        const active = [region,dc,current];
        runtime.send(tabs,'region',region.label);
        runtime.send(tabs,'center',dc?.label||'');
        for(let level=0;level<=last;level++){
            const grid=columns.children[level].querySelector('.wp-grid');
            const items=groups[level]||[];
            grid.replaceChildren(...items.map(p=>{
                const btn=option(p);
                if(p.children.length)runtime.send(btn,'selected',p===active[level]);
                return btn;
            }));
            if(!items.length)grid.append(element('p','none',isEn ? 'No available '+levels[level].toLowerCase()+'s here.' : t('no_worlds', 'No available '+levels[level].toLowerCase()+'s here.')));
        }
        for(const p of [region,dc]){
            if(!p?.value || !p.children.length)continue;
            const btn=document.importNode(templates.scope.content.firstElementChild,true);
            btn.textContent=isEn ? 'All of '+p.label : p.label+' ('+levels[p.level]+')';
            if(current===p)btn.setAttribute('aria-current','true');
            targets.set(btn,p);
            entire.append(btn);
        }
    }
    function showResults() {
        if (!find.value.trim()) return;
        const found = matches(choices,find.value);
        runtime.send(status,'matches',found.length);
        list.replaceChildren(...found.map(p=>option(p,true)));
        list.scrollTop = 0;
        if (document.activeElement===find) find.scrollIntoView({block:'nearest'});
    }
    function move(event) {
        if (event.isComposing || event.metaKey || event.ctrlKey || event.altKey) return;
        const input = event.target === find;
        const key = event.key;
        const section = event.target.closest('.wp-column');
        const group = event.target.closest('.wp-grid,.wp-list');
        if (input && key === 'Enter') {
            event.preventDefault();
            if (!results.hidden) list.querySelector('button')?.click();
            return;
        }
        if (input && (key==='ArrowDown' || key==='ArrowUp')) {
            event.preventDefault();
            if (results.hidden) focusLevel(activeLevel());
            else list.querySelector('button')?.focus();
            return;
        }
        if (input) return;
        if (key.length===1 && key!==' ') {
            event.preventDefault();
            find.focus();
            updateSearch(find.value+key);
        } else if (group && ['ArrowDown','ArrowUp','Home','End','ArrowRight','ArrowLeft'].includes(key)) {
            event.preventDefault();
            const buttons = Array.from(group.querySelectorAll('button'));
            const index = buttons.indexOf(event.target);
            const row = buttons[1]?.offsetTop===buttons[0].offsetTop ? 2 : 1;
            if (key==='ArrowLeft' || key==='ArrowRight') {
                const direction = key==='ArrowLeft'?-1:1;
                if (row===2) buttons[index+direction]?.focus();
                else if (section) {
                    if (direction===1 && event.target.hasAttribute('aria-pressed')) event.target.click();
                    else focusLevel(Number(section.dataset.level)+direction);
                }
                return;
            }
            const next = key==='Home' ? 0 : key==='End' ? buttons.length-1 : index + (key==='ArrowUp' ? -row : row);
            if (next<0 && !results.hidden) find.focus();
            else buttons[Math.max(0,Math.min(buttons.length-1,next))]?.focus();
        }
    }
    draw();
    showLevel(initialStep);
    find.addEventListener('input',showResults);
    if (search) updateSearch(search);
    dialog.addEventListener('keydown',move);
    dialog.addEventListener('click',event=>{
        if (event.target!==dialog) return;
        const r = dialog.getBoundingClientRect();
        if (event.clientX<r.left || event.clientX>r.right || event.clientY<r.top || event.clientY>r.bottom) dialog.close();
    });
    // Mobile browsers can shrink only the visual viewport when the
    // keyboard opens. Keep the search and results above it without
    // fighting pinch zoom or scrolling the page behind the sheet.
    const screen = window.visualViewport;
    function fit() {
        const keyboard = screen && screen.scale===1 && screen.height<document.documentElement.clientHeight-60;
        dialog.toggleAttribute('data-keyboard',!!keyboard);
        dialog.style.bottom = keyboard ? Math.max(0,innerHeight-screen.height-screen.offsetTop)+'px' : '';
        dialog.style.maxHeight = keyboard ? screen.height+'px' : '';
    }
    const leave = ()=>dialog.close();
    dialog.addEventListener('close',()=>{
        life.abort();
        screen?.removeEventListener('resize',fit);
        screen?.removeEventListener('scroll',fit);
        window.removeEventListener('popstate',leave);
        trigger.setAttribute('aria-expanded','false');
        dialog.remove();
    },{once:true});
    (select.closest('.app-shell') || document.body).append(dialog);
    try { dialog.showModal(); }
    catch (error) { life.abort(); dialog.remove(); throw error; }
    screen?.addEventListener('resize',fit);
    screen?.addEventListener('scroll',fit);
    fit();
    window.addEventListener('popstate',leave);
    trigger.setAttribute('aria-expanded','true');
    // Keep the OS keyboard out of the way until a touch user taps Search.
    if (search || matchMedia('(hover:hover) and (pointer:fine)').matches) find.focus();
    else close.focus({preventScroll:true});
}
