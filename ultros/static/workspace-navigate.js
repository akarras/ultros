// A page opts into particular same-tool GETs. The server resolves every
// URL. Keep the mounted document until a complete replacement is ready.
const revision = new URL(import.meta.url);
const samePage = (a,b) => a.pathname === b.pathname && a.search === b.search;
const sameTab = target => !target || target.toLowerCase() === '_self';

function formURL(form, button) {
    // Named controls can shadow form.method, form.action or form.target.
    const attr = key => button?.getAttribute('form'+key) ?? form.getAttribute(key);
    if ((attr('method') || 'get').toLowerCase() !== 'get' || !sameTab(attr('target'))) return;
    const url = new URL(attr('action') || location.href, document.baseURI);
    const data = new FormData(form,button);
    if ([...data.values()].some(value=>typeof value !== 'string')) return;
    url.search = new URLSearchParams(data);
    return url;
}

// Only styles named by this build can be added. The current sheet stays in
// place (a source map or advanced filter panel is scoped to that panel).
async function styles(names) {
    await Promise.all(names.map(name=>{
        if (!/^[a-z-]+$/.test(name)) throw new Error();
        const href = '/static/workspace-'+name+'.css'+revision.search;
        let link = document.querySelector('link[rel=stylesheet][href="'+CSS.escape(href)+'"]');
        if (link?.sheet) return;
        return new Promise((resolve,reject)=>{
            if (!link) {
                link = document.createElement('link');
                link.rel = 'stylesheet';
                link.href = href;
            }
            link.addEventListener('load',resolve,{once:true});
            link.addEventListener('error',()=>{link.remove(); reject();},{once:true});
            if (!link.isConnected) document.head.append(link);
        });
    }));
}

async function read(url, signal, tools, headers) {
    const response = await fetch(url, {
        signal, mode:'same-origin', redirect:'error', cache:'no-store',
        headers:{...headers, 'X-Ultros-Navigate':'1', 'X-Ultros-Viewer':tools.dataset.viewer || 'guest'}
    });
    if (!response.ok || !response.headers.get('content-type')?.startsWith('application/json')) throw new Error();
    const data = await response.json();
    if (signal.aborted || data.version !== revision.searchParams.get('v') ||
        String(data.readonly) !== tools.dataset.readonly || !data.title || !data.primary ||
        !data.canonical || !data.classic || new URL(data.classic,url).origin !== location.origin) throw new Error();
    const fragment = document.createDocumentFragment();
    for (const part of ['primary','secondary','deferred']) {
        if (typeof data[part] !== 'string') throw new Error();
        if (!data[part]) continue;
        const template = document.createElement('template');
        template.innerHTML = data[part];
        const section = document.createElement('div');
        section.className = 'tc-'+part;
        section.append(template.content);
        fragment.append(section);
    }
    if (fragment.querySelector('script,base,meta,link')) throw new Error();
    await styles(data.styles);
    return {fragment,data};
}

function updateHead(data) {
    document.title = data.title;
    for (const [name,value] of [['title',data.title],['description',data.description]]) {
        for (const tag of document.querySelectorAll('meta[name="'+name+'"],meta[property="og:'+name+'"]')) {
            tag.content = value;
        }
    }
    document.querySelector('link[rel=canonical]')?.setAttribute('href',data.canonical);
    document.querySelector('.tc-tools .tc-mode')?.setAttribute('href',data.classic);
}

// Remember the activating control, never the values typed into a form.
function position(page) {
    const active = document.activeElement;
    const focus = active?.matches('.tc-place') ? active.querySelector('select') : active;
    const selector = !page.contains(focus) ? null : focus.id ? '#'+CSS.escape(focus.id) :
        focus.matches('a[href]') ? 'a[href="'+CSS.escape(focus.getAttribute('href'))+'"]' :
        focus.name ? focus.localName+'[name="'+CSS.escape(focus.name)+'"]' : null;
    const table = page.querySelector('#tc-table-page, #listings .tc-scroll');
    return {top:scrollY, left:scrollX, selector, x:table?.scrollLeft, y:table?.scrollTop};
}

function restore(page, target, from, saved) {
    const prior = saved?.selector && page.querySelector(saved.selector);
    if (prior?.getClientRects().length) target = prior;
    target = target?.closest('.tc-place') || target;
    if (target?.isConnected) {
        if (target.tabIndex < 0 && !target.hasAttribute('tabindex')) target.tabIndex = -1;
        target.focus({preventScroll:true});
    }
    if (saved) {
        const table = page.querySelector('#tc-table-page, #listings .tc-scroll');
        if (table && saved.x != null) table.scrollTo({left:saved.x,top:saved.y,behavior:'instant'});
        scrollTo({top:saved.top,left:saved.left,behavior:'instant'});
    } else if (target?.isConnected) {
        const rect = target.getBoundingClientRect();
        // Keep corresponding controls under the pointer. A pager instead
        // takes the reader to the first new row, not the bottom of the book.
        if (from != null && from >= 0 && from < innerHeight && rect.height < innerHeight / 2) {
            scrollBy({top:rect.top-from,behavior:'instant'});
        } else if (rect.top < 0 || rect.bottom > innerHeight-56) {
            target.scrollIntoView({block:'start',behavior:'instant'});
        }
    }
}

export function navigate({key,accept,apply,headers}) {
    const page = document.getElementById('tc-page');
    const tools = document.querySelector('.tc-tools');
    if (!page || !tools || page.dataset.navigate || !window.AbortController) return;
    page.dataset.navigate = key;
    const feedback = document.createElement('span');
    feedback.className = 'tc-sr';
    feedback.setAttribute('role','status');
    page.after(feedback);
    let displayed = new URL(location.href);
    let pending;
    const positions = new Map();

    function cancel() {
        pending?.controller.abort();
        pending?.control?.removeAttribute('aria-busy');
        page.removeAttribute('data-updating');
        pending = null;
        feedback.textContent = '';
    }
    async function load(url, control, trigger) {
        cancel();
        const back = !control;
        const controller = new AbortController();
        const request = pending = {controller,control};
        const delay = setTimeout(()=>{
            if (pending !== request) return;
            page.dataset.updating = '';
            control?.setAttribute('aria-busy','true');
            feedback.textContent = 'Updating results…';
        },180);
        const timeout = setTimeout(()=>controller.abort(),30000);
        let committed = false;
        try {
            const {fragment,data} = await read(url,controller.signal,tools,headers?.(url));
            if (request !== pending) return;
            if (controller.signal.aborted || !accept(url,control)) throw new Error();
            const before = position(page);
            const from = trigger?.getBoundingClientRect().top;
            const finish = apply(fragment,url,control);
            if (finish === false) throw new Error();
            if (!back) {
                history.scrollRestoration = 'manual';
                if (location.href !== url.href) history.pushState({ultros:key},'',url);
            }
            committed = true;
            positions.set(displayed.href,before);
            if (positions.size > 48) positions.delete(positions.keys().next().value);
            displayed = url;
            updateHead(data);
            page.dispatchEvent(new Event('ultros:content'));
            const target = finish?.();
            restore(page,target,from,back && positions.get(url.href));
            cancel();
            feedback.textContent = 'Updated '+data.title.replace(/ • Ultros$/,'')+'.';
        } catch {
            if (request !== pending) return;
            cancel();
            // A different renderer, session, release, or invalid response
            // always gets the original GET with ordinary browser semantics.
            if (back || committed) location.reload();
            else location.assign(url);
        } finally {
            clearTimeout(delay);
            clearTimeout(timeout);
        }
    }

    function visit(event, url, control, trigger) {
        if (!url || url.origin !== location.origin || url.username || url.password ||
            url.searchParams.has('full') || !accept(url,control)) return;
        event.preventDefault();
        load(url,control,trigger);
    }
    document.addEventListener('click',event=>{
        const a = event.target.closest?.('a[href]');
        if (!a || event.defaultPrevented || event.button !== 0 || event.ctrlKey || event.metaKey ||
            event.altKey || event.shiftKey || !sameTab(a.target) || a.hasAttribute('download')) return;
        cancel();
        if (!page.contains(a) || a.relList.contains('external')) return;
        const url = new URL(a.href);
        if (samePage(url,displayed) && url.hash) return;
        visit(event,url,a,a);
    });
    document.addEventListener('submit',event=>{
        if (event.defaultPrevented) return;
        cancel();
        if (!page.contains(event.target)) return;
        const form = event.target;
        const url = formURL(form,event.submitter);
        visit(event,url,form,event.submitter || document.activeElement);
    });
    const stop = ()=>{ if (pending?.control) cancel(); };
    page.addEventListener('input',stop);
    page.addEventListener('ultros:pick',stop);
    page.addEventListener('reset',stop);
    window.addEventListener('keydown',event=>{ if (event.key === 'Escape') stop(); });
    window.addEventListener('pagehide',cancel);
    window.addEventListener('popstate',()=>{
        const url = new URL(location.href);
        cancel();
        if (samePage(url,displayed)) {
            displayed = url;
            return;
        }
        if (accept(url,null)) load(url,null);
        else location.reload();
    });
}
