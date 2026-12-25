// The existing select remains the successful form control. Making just
// that visual label inert prevents the OS menu from opening on touch. The
// same field still submits normally and works natively without this module.
const rev = new URL(import.meta.url).search;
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
function controlUrl(name) {
    const u = new URL('./workspace-controls/' + name + '.html' + rev, import.meta.url);
    const current = loc();
    if (current !== 'en') u.searchParams.set('lang', current);
    return u;
}
let directory, sheet, picker, pickerLocale;
export function regions() {
    return directory ??= fetch('/api/v1/world_data',{redirect:'error'})
        .then(async response=>{
            if (!response.ok) throw new Error();
            const data = await response.json();
            if (!data.regions?.length) throw new Error();
            return data.regions;
        }).catch(error=>{ directory = null; throw error; });
}

function styles() {
    if (!document.querySelector('link[data-worlds]')) sheet = null;
    return sheet ??= new Promise((resolve,reject)=>{
        const link = document.createElement('link');
        link.rel = 'stylesheet';
        link.dataset.worlds = '';
        link.href = new URL('./workspace-worlds.css'+rev,import.meta.url);
        link.onload = resolve;
        link.onerror = ()=>{ sheet = null; link.remove(); reject(); };
        document.head.append(link);
    });
}

async function loadPicker() {
    const currentLocale = loc();
    if (picker && pickerLocale !== currentLocale) picker = null;
    if (picker) await styles();
    pickerLocale = currentLocale;
    return picker ??= Promise.all([
        import('./workspace-worlds.js'+rev), import('./workspace-runtime.js'+rev),
        fetch(controlUrl('worlds'),{redirect:'error'}),
        styles(),
    ]).then(async ([{choose},runtime,response])=>{
        const template = await runtime.template(response, 'tc-place-dialog');
        return {choose,runtime,template};
    }).catch(error=>{ picker = null; throw error; });
}

function prepare(select,load,signal) {
    if (select.closest('.tc-place') || select.multiple || select.disabled || select.inert) return;
    const label = select.labels?.[0];
    const title = select.getAttribute('aria-label') || label?.firstChild?.textContent?.trim() || t('world', 'Market');
    const trigger = document.createElement('span');
    trigger.className = 'tc-place';
    trigger.tabIndex = 0;
    trigger.setAttribute('role','button');
    trigger.setAttribute('aria-haspopup','dialog');
    trigger.setAttribute('aria-expanded','false');
    const focused = document.activeElement === select;
    select.inert = true;
    select.replaceWith(trigger);
    trigger.append(select);
    if (focused) trigger.focus({preventScroll:true});
    const sync = ()=>{
        const text = select.selectedOptions[0]?.textContent || t('choose_world', 'Choose');
        trigger.setAttribute('aria-label',title+', '+text);
        trigger.title = title+' · '+text;
        trigger.removeAttribute('aria-invalid');
    };
    sync();
    select.addEventListener('change',sync, {signal});
    // Back can restore the entire live picker, including a submitted choice
    // from a different market. Match the results in the restored document.
    if (select.autocomplete === 'off') window.addEventListener('pageshow',event=>{
        if (!event.persisted) return;
        const applied = select.querySelector('option[selected]');
        if (applied) select.value = applied.value;
        sync();
    }, {signal});
    const reset = ()=>queueMicrotask(sync);
    const form = select.form;
    // Avoid one listener per redraw on forms that stay mounted.
    if (form && !form.dataset.places) {
        form.dataset.places = 'true';
        form.addEventListener('reset',()=>{
            for (const field of form.querySelectorAll('.tc-place select')) field.dispatchEvent(new Event('ultros:place-reset'));
        }, {signal});
    }
    select.addEventListener('ultros:place-reset',reset, {signal});

    const clickLabel = event=>{
        if (trigger.contains(event.target) || event.target.closest('a,button')) return;
        event.preventDefault();
        open();
    };
    label?.addEventListener('click',clickLabel, {signal});
    const useNative = ()=>{
        label?.removeEventListener('click',clickLabel);
        trigger.replaceWith(select);
        select.inert = false;
        if (document.activeElement===document.body) select.focus({preventScroll:true});
    };
    let pending;
    const cancel = ()=>{
        clearTimeout(pending?.timer);
        pending = null;
        trigger.removeAttribute('aria-busy');
    };
    const open = async (key='')=>{
        if (select.disabled || !trigger.isConnected) return;
        if (pending) { pending.search+=key; return; }
        trigger.focus({preventScroll:true});
        trigger.setAttribute('aria-busy','true');
        // Do not strand an otherwise usable form on a stalled connection.
        const request = pending = {search:key, timer:setTimeout(()=>{
            cancel();
            if (trigger.isConnected) useNative();
        },10000)};
        try {
            const [{choose,runtime,template},areas] = await Promise.all([loadPicker(),load()]);
            // Escape restores focus before the browser dispatches close. Keep
            // buffering typed characters until the previous scope is disposed.
            const previous = document.getElementById('tc-place-dialog');
            if (previous && !previous.open) {
                await new Promise(resolve=>previous.addEventListener('close',resolve,{once:true}));
            }
            if (pending!==request || !trigger.isConnected || document.activeElement!==trigger || select.disabled) return;
            choose({select, trigger, title, areas, runtime, template, search:request.search});
        } catch {
            if (pending===request && trigger.isConnected) useNative();
        } finally { if (pending===request) cancel(); }
    };
    trigger.addEventListener('blur',cancel, {signal});
    trigger.addEventListener('click',event=>{ event.preventDefault(); open(); }, {signal});
    trigger.addEventListener('keydown',event=>{
        if (event.defaultPrevented || event.ctrlKey || event.metaKey || event.isComposing) return;
        if (event.key==='Escape' && pending) {
            event.preventDefault();
            cancel();
        } else if (['Enter',' ','ArrowDown','ArrowUp'].includes(event.key)) {
            event.preventDefault();
            open();
        } else if (!event.altKey && event.key.length===1 && event.key!=='/') {
            event.preventDefault();
            open(event.key);
        }
    }, {signal});
    select.addEventListener('invalid',event=>{
        if (!select.inert) return;
        event.preventDefault();
        trigger.setAttribute('aria-invalid','true');
        if (select === form?.querySelector('input:invalid, select:invalid, textarea:invalid')) {
            trigger.scrollIntoView({block:'nearest'});
            open();
        }
    }, {signal});
}

export function locations(root,load=regions,signal) {
    if (!window.HTMLDialogElement?.prototype.showModal || !('inert' in HTMLElement.prototype)) return;
    for (const field of root.querySelectorAll('select[data-place]')) prepare(field,load,signal);
}
