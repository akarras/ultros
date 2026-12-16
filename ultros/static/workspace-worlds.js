// Loaded on first use. The server owns the list of valid values. A seller
// can pick a world, for example, while a buyer may be allowed a whole DC.
const levels = ['Region', 'Data center', 'World'];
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
        const node = {name,label:name.replaceAll('-',' '),level,parents,value};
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
        const name = normalize(place.name);
        if (name === query) groups[0].push(place);
        else if (name.startsWith(query)) groups[1].push(place);
        else if (name.includes(query)) groups[2].push(place);
        else if (place.parents.some(p=>normalize(p.name).includes(query))) groups[3].push(place);
    }
    return groups.flat();
}

function element(tag,cls,text) {
    const el = document.createElement(tag);
    if (cls) el.className = 'wp-'+cls;
    if (text) el.textContent = text;
    return el;
}
function button(cls,text,run) {
    const el = element('button',cls,text);
    el.type = 'button';
    el.addEventListener('click',run);
    return el;
}

export function choose({select,trigger,title,areas,search}) {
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
    let step = initial ? Math.min(initial.level+1,last) : 0;

    const dialog = element('dialog');
    dialog.id = 'tc-place-dialog';
    dialog.setAttribute('aria-labelledby','wp-title');
    dialog.setAttribute('aria-describedby','wp-current');
    const head = element('div','head');
    const intro = element('div','intro');
    const heading = element('h2','title',broad ? 'Choose a market' :
        ['Choose a region','Choose a data center','Choose a world'][last]);
    heading.id = 'wp-title';
    const path = element('p','current');
    path.id = 'wp-current';
    path.append(element('span',null,current ? current===home ? 'Home' : 'Current' : title));
    if (current) {
        for (const p of [...current.parents,current]) path.append(element(p===current?'strong':'span',null,p.label));
    } else path.append(element('strong',null,clear?.label || 'Choose below'));
    intro.append(heading,path);
    const close = button('close','',()=>dialog.close());
    close.setAttribute('aria-label','Close picker');
    head.append(intro,close);
    const box = element('div','search');
    const find = element('input');
    find.type = 'search';
    find.placeholder = last===0 ? 'Find a region' : 'Search by name';
    find.setAttribute('aria-label',['Find a region','Find a data center or region','Find a world, data center or region'][last]);
    find.autocomplete = 'off';
    find.spellcheck = false;
    find.value = search;
    const erase = button('close','',()=>{ find.value=''; showResults(); find.focus(); });
    erase.setAttribute('aria-label','Clear search');
    box.append(find,erase);
    const viewport = element('div','viewport');
    const browse = element('div','browse');
    const tabs = element('div','tabs');
    const columns = element('div','columns');
    columns.style.setProperty('--levels',last+1);
    const entire = element('div','all');
    browse.append(tabs,columns,entire);
    const results = element('div','results');
    const status = element('p','status');
    status.setAttribute('role','status');
    const list = element('div','list');
    results.append(status,list);
    const tools = element('div','tools');
    if (clear) tools.append(button('reset',clear.label,()=>commit('')));
    if (home && home!==current) {
        const use = button('home','Home · '+home.label,()=>commit(home.value));
        tools.append(use);
    }
    viewport.append(browse,results);
    dialog.append(head,box,viewport,tools);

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
    function mark(btn,p) {
        if (current===p) btn.setAttribute('aria-current','true');
        if (home===p && p!==current) btn.append(element('span','badge','Home'));
        return btn;
    }
    function pick(p) {
        if (!p.children.length) return commit(p.value);
        if (p.level===0) {
            region = p;
            dc = [current,home].find(place=>place?.parents[0]===p && place.level>=1);
            dc = dc?.parents[1] || dc || p.children[0];
        } else dc = p;
        step = p.level+1;
        draw();
        focusLevel(step);
    }
    function focusLevel(level) {
        const panel = columns.children[level];
        if (!panel) return;
        if (level !== step && !panel.getClientRects().length) {
            step = level;
            draw();
        }
        const currentPanel = columns.children[level];
        (currentPanel.querySelector('[aria-current],[aria-pressed=true]') ||
            currentPanel.querySelector('button'))?.focus({preventScroll:true});
        currentPanel.querySelector(':focus')?.scrollIntoView({block:'nearest'});
    }
    function draw() {
        columns.replaceChildren();
        tabs.replaceChildren();
        entire.replaceChildren();
        const groups = [regions,region.children,dc?.children];
        const active = [region,dc,current];
        for (let level=0;level<=last;level++) {
            const items = groups[level] || [];
            const section = element('section','column');
            section.dataset.level = level;
            if (level===step) section.dataset.shown = '';
            const label = element('h3',null,levels[level]);
            label.id = 'wp-level-'+level;
            section.setAttribute('aria-labelledby',label.id);
            const grid = element('div','grid');
            section.append(label,grid);
            if (level<last && active[level]) {
                const tab = button('tab','',()=>{
                    step = step===level ? last : level;
                    draw();
                    focusLevel(step);
                });
                tab.append(element('span',null,levels[level]),element('strong',null,active[level].label));
                tab.setAttribute('aria-expanded',String(step===level));
                section.id = 'wp-group-'+level;
                tab.setAttribute('aria-controls',section.id);
                tabs.append(tab);
            }
            for (const p of items) {
                const btn = button('item',p.label,()=>pick(p));
                if (p.children.length) {
                    btn.setAttribute('aria-pressed',String(p===active[level]));
                } else mark(btn,p);
                grid.append(btn);
            }
            if (!items.length) grid.append(element('p','none','No available '+levels[level].toLowerCase()+'s here.'));
            columns.append(section);
        }
        for (const p of [region,dc]) {
            if (p?.value && p.children.length) {
                const btn = button('scope','All of '+p.label,()=>commit(p.value));
                mark(btn,p);
                entire.append(btn);
            }
        }
    }
    function showResults() {
        const searching = !!find.value.trim();
        erase.hidden = !find.value;
        browse.inert = searching;
        results.hidden = !searching;
        if (!searching) return;
        const found = matches(choices,find.value);
        status.textContent = found.length ? found.length+(found.length===1 ? ' match' : ' matches') :
            'No matches. Try a different name or clear the search.';
        list.replaceChildren();
        for (const p of found) {
            const btn = button('item','',()=>commit(p.value));
            const label = element('span');
            label.append(element('strong',null,p.label),element('small',null,
                [...p.parents.map(parent=>parent.label),...(p.level===2 ? [] : [levels[p.level]])].join(' › ')));
            btn.append(label);
            list.append(mark(btn,p));
        }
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
            if (results.hidden) focusLevel(step);
            else list.querySelector('button')?.focus();
            return;
        }
        if (input) return;
        if (key.length===1 && key!==' ') {
            event.preventDefault();
            find.focus();
            find.value+=key;
            showResults();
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
    showResults();
    find.addEventListener('input',showResults);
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
        screen?.removeEventListener('resize',fit);
        screen?.removeEventListener('scroll',fit);
        window.removeEventListener('popstate',leave);
        trigger.setAttribute('aria-expanded','false');
        dialog.remove();
    },{once:true});
    (select.closest('.app-shell') || document.body).append(dialog);
    try { dialog.showModal(); }
    catch (error) { dialog.remove(); throw error; }
    screen?.addEventListener('resize',fit);
    screen?.addEventListener('scroll',fit);
    fit();
    window.addEventListener('popstate',leave);
    trigger.setAttribute('aria-expanded','true');
    // Keep the OS keyboard out of the way until a touch user taps Search.
    if (search || matchMedia('(hover:hover) and (pointer:fine)').matches) find.focus();
    else close.focus({preventScroll:true});
}
