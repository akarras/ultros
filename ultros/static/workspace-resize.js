// Optional, loaded from Columns → Widths. Preview against the visible rows
// and commit through the same bounded GET form as the numeric editor.
const i18n = () => globalThis.__ultrosI18n;
const loc = () => i18n()?.locale?.() || (typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en';
const t = (key, fallback, vars) => i18n()?.t ? i18n().t(key, vars, fallback) : fallback;
export function resize(form, wrap, {one,all,el}) {
    const columnFields = new Map(all('.tc-size-field',form).map(n=>[n.id.slice('tc-size-'.length),n]));
    const columns = all('thead th[data-width-key]',wrap).flatMap(header=>{
        const key=header.dataset.widthKey;
        const field=columnFields.get(key);
        if(!field)return [];
        return [{
            field,key,header,original:header.style.minWidth,value:field.value,
            label:header.dataset.rankLabel||header.textContent.replace(/[↑↓]/g,'').trim(),
            grip:el('span','','tc-size-grip'),
        }];
    });
    if(!columns.length || wrap.classList.contains('tc-resizing'))return;
    const initial=wrap.style.getPropertyValue('--tc-item-min');
    const offset=wrap.scrollLeft;
    const density=one('#tc-dense');
    const narrow=matchMedia('(max-width: 720px)');
    const picker=one('button[popovertarget=tc-columns]');
    const bar=el('div','','tc-size-bar');
    const hint=el('span','Drag a divider or use ← →. Delete restores automatic sizing.');
    hint.id='tc-resize-hint';
    const live=el('strong');
    live.setAttribute('role','status');
    const cancel=el('button',t('cancel','Cancel'),'tc-view-button');
    const apply=el('button',loc()==='en'?'Apply columns':t('confirm','Confirm'),'tc-button');
    apply.type=cancel.type='button';
    bar.append(hint,live,cancel,apply);
    const life=new AbortController();
    const opts={signal:life.signal};
    let drag,frame,autoFrame=0,scrollFrame=0,rootFont=16;
    const px=n=>Math.max(60,Math.min(800,Math.round(n)));
    function name(c){
        const numeric=Number(c.value);
        const now=numeric||px(c.width);
        const pinned=c.key==='item' && density?.checked;
        // Mirrors CSS clamp(10rem, var(--tc-item-min, 21rem), 43vw) so drag
        // frames never force a synchronous layout read after mutating styles.
        const shown=pinned && (numeric
            ? Math.round(Math.max(10*rootFont,Math.min(numeric,innerWidth*0.43)))
            : Math.round(c.width));
        const capped=c.value && shown && shown<now-1;
        c.grip.setAttribute('aria-valuenow',String(now));
        const label=!c.value?'Auto':capped?now+' px · '+shown+' px here':now+' px minimum';
        c.grip.setAttribute('aria-valuetext',!c.value?'Automatic':label.replaceAll('px','pixels'));
        return c.label+' · '+label;
    }
    function preview(c,value){
        c.value=value;
        const size=value?value+'px':'';
        c.header.style.minWidth=size;
        if(c.key==='item')wrap.style.setProperty('--tc-item-min',size);
        live.textContent=name(c);
        if(!value){
            cancelAnimationFrame(autoFrame);
            autoFrame=requestAnimationFrame(()=>{
                autoFrame=0;
                if(life.signal.aborted || c.value)return;
                c.width=c.header.getBoundingClientRect().width;
                c.grip.setAttribute('aria-valuenow',String(px(c.width)));
            });
        }
    }
    function release(){
        if(!drag)return;
        cancelAnimationFrame(frame);
        const {c,id}=drag;
        drag=null;
        if(c.grip.hasPointerCapture(id))c.grip.releasePointerCapture(id);
    }
    function finish(save=false,focus=true){
        if(life.signal.aborted)return;
        release();
        cancelAnimationFrame(autoFrame);
        cancelAnimationFrame(scrollFrame);
        life.abort();
        observer.disconnect();
        bar.remove();
        wrap.classList.remove('tc-resizing');
        wrap.style.setProperty('--tc-item-min',initial);
        for(const c of columns){
            c.header.classList.remove('tc-grip-relative');
            c.grip.remove();
            c.header.style.minWidth=c.original;
            if(save && c.field.value!==c.value){
                c.field.value=c.value;
                c.field.dispatchEvent(new Event('input',{bubbles:true}));
            }
        }
        if(save)form.requestSubmit();
        // A live table takes the widths in place, so stay where we were.
        if(!save || one('#tc-results[data-live], #tc-grid')) {
            wrap.scrollLeft=offset;
            // On a phone the picker is inside the closed table options.
            if(focus)(picker?.offsetParent ? picker : one('.tc-view-options'))?.focus();
        }
    }
    // Switching market inputs may replace the entire results subtree.
    const observer=new MutationObserver(()=>{
        if(!wrap.isConnected || !form.isConnected)finish(false,false);
    });
    observer.observe(one('#tc-page'),{childList:true,subtree:true});
    form.hidePopover();
    one('#tc-view-options:popover-open')?.hidePopover();
    wrap.before(bar);
    wrap.classList.add('tc-resizing');
    // Batch layout reads before mutating headers to avoid O(N) forced reflows.
    rootFont = parseFloat(getComputedStyle(document.documentElement).fontSize) || 16;
    const measured = columns.map(c => ({
        c,
        isStatic: getComputedStyle(c.header).position === 'static',
        width: c.header.getBoundingClientRect().width,
    }));
    for(const {c, isStatic, width} of measured){
        c.width = width;
        const {grip,header}=c;
        if(isStatic)header.classList.add('tc-grip-relative');
        grip.setAttribute('role','slider');
        grip.setAttribute('aria-label','Minimum width for '+c.label);
        grip.setAttribute('aria-describedby',hint.id);
        grip.setAttribute('aria-valuemin','60');
        grip.setAttribute('aria-valuemax','800');
        grip.tabIndex=0;
        grip.title='Drag to resize '+c.label+' · Double-click for automatic width';
        header.append(grip);
        const now = Number(c.value) || px(width);
        const size = c.value ? c.value + 'px' : '';
        header.style.minWidth = size;
        if (c.key === 'item') wrap.style.setProperty('--tc-item-min', size);
        grip.setAttribute('aria-valuenow', String(now));
        grip.setAttribute('aria-valuetext', !c.value ? 'Automatic' : now + ' pixels minimum');
        grip.onfocus=()=>{
            live.textContent=name(c);
            if(grip.matches(':focus-visible'))grip.scrollIntoView({block:'nearest',inline:'nearest'});
        };
        grip.onkeydown=event=>{
            const step=event.shiftKey?1:8;
            const key=event.key;
            const current=Number(c.value)||(c.width=header.getBoundingClientRect().width);
            const next={
                ArrowLeft:current-step,ArrowRight:current+step,ArrowDown:current-step,ArrowUp:current+step,
                PageUp:current+50,PageDown:current-50,Home:60,End:800,Delete:null,Backspace:null,
            }[key];
            if(key==='Enter'){event.preventDefault();finish(true);return;}
            if(next===undefined)return;
            event.preventDefault();
            preview(c,next===null?'':String(px(next)));
        };
        grip.ondblclick=()=>preview(c,'');
        // A native long-press contextmenu can follow pointerdown even after
        // capture. Keep it out of the enclosing header's column menu.
        grip.oncontextmenu=event=>event.preventDefault();
        grip.onpointerdown=event=>{
            if(drag || event.button!==0 || !event.isPrimary)return;
            event.preventDefault();
            const start=header.getBoundingClientRect().width;
            c.width=start;
            grip.focus({preventScroll:true});
            grip.setPointerCapture(event.pointerId);
            drag={c,id:event.pointerId,x:event.clientX,start,before:c.value};
        };
        function move(event){
            if(drag?.id!==event.pointerId || drag.c!==c)return;
            const dx=event.clientX-drag.x;
            cancelAnimationFrame(frame);
            const value=dx===0?drag.before:String(px(drag.start+dx));
            if(event.type==='pointerup'){
                release();
                preview(c,value);
            }else frame=requestAnimationFrame(()=>preview(c,value));
        }
        grip.onpointermove=grip.onpointerup=move;
        grip.onlostpointercapture=grip.onpointercancel=event=>{
            if(drag?.id!==event.pointerId)return;
            preview(c,drag.before);
            release();
        };
    }
    if (columns.length) live.textContent = name(columns[0]);
    cancel.onclick=()=>finish();
    apply.onclick=()=>finish(true);
    form.addEventListener('beforetoggle',e=>{if(e.newState==='open')finish(false,false);},opts);
    document.addEventListener('keydown',e=>{
        // Escape dismisses the column menu before it cancels pending widths.
        if(e.key!=='Escape' || e.defaultPrevented || one(':popover-open, dialog[open]'))return;
        e.preventDefault();
        finish();
    },opts);
    const check=()=>{if(narrow.matches && !density?.checked)finish();};
    density?.addEventListener('change',check,opts);
    narrow.addEventListener('change',check,opts);
    window.addEventListener('pagehide',()=>finish(false,false),opts);
    columns[0].grip.focus({preventScroll:true});
    // Open on a complete first value column, even if the pinned name was
    // already visible above a partially scrolled result.
    wrap.scrollLeft=0;
    scrollFrame=requestAnimationFrame(()=>{
        scrollFrame=0;
        if(life.signal.aborted)return;
        const rect=bar.getBoundingClientRect();
        if(rect.top<0 || rect.bottom+240>innerHeight)bar.scrollIntoView({block:'start'});
    });
}
