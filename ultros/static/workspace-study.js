// The Rust chart engine owns the geometry and observations. This module
// handles only the cursor and range selection.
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
const bcp = () => i18n()?.bcp47?.() || (loc() === 'cn' ? 'zh-Hans' : loc() === 'tc' ? 'zh-Hant' : loc());
const _nf = new Map();
const fmtNum = (v, opts) => {
    if (i18n()?.fmtNum) return i18n().fmtNum(v, opts);
    const tag = bcp(), k = opts ? tag + '|' + JSON.stringify(opts) : tag;
    let f = _nf.get(k);
    if (!f) { if (_nf.size > 16) _nf.clear(); _nf.set(k, f = new Intl.NumberFormat(tag, opts)); }
    return f.format(v);
};
const _df = new Map();
const fmtDate = (d, opts) => {
    if (i18n()?.fmtDate) return i18n().fmtDate(d, opts);
    const v = d instanceof Date ? d : new Date(d);
    if (Number.isNaN(v.getTime())) return '';
    const tag = bcp(), k = opts ? tag + '|' + JSON.stringify(opts) : tag;
    let f = _df.get(k);
    if (!f) { if (_df.size > 16) _df.clear(); _df.set(k, f = new Intl.DateTimeFormat(tag, opts)); }
    return f.format(v);
};
const t = (key, fallback, vars) => (i18n()?.t && i18n().locale?.() !== 'en') ? i18n().t(key, vars, fallback) : fallback;
const DATE_OPTS = {
    timeZone:'UTC', year:'numeric', month:'short', day:'numeric',
    hour:'2-digit', minute:'2-digit', hourCycle:'h23', timeZoneName:'short',
};
const PCT_OPTS = {minimumFractionDigits:2, maximumFractionDigits:2, useGrouping:false};
const n = v => fmtNum(v);
const stamp = ts => fmtDate(ts*1000, DATE_OPTS);
const counted = (v,unit) => n(v)+' '+(loc() !== 'en' && unit === 'unit' ? t('units', 'units') : unit+(v===1?'':'s'));

function label(mode,indexed,[,price,units,sales,a,b,c,d]) {
    const gilWord = t('gil', 'gil');
    switch(mode) {
        case 'density': return counted(a,'sale')+' · busiest band '+n(price)+'–'+n(units)+' '+gilWord+' ('+counted(sales,'sale')+')';
        case 'candles': return 'Open '+n(a)+' · high '+n(b)+' · low '+n(c)+' · close '+n(d)+' '+gilWord;
        case 'range': return n(a)+'–'+n(c)+' '+gilWord+' · median '+n(b);
        default: return indexed ? (price>0?'+':'')+fmtNum(price/100, PCT_OPTS)+'%' : n(price/100)+' '+gilWord;
    }
}

function nearest(points,x) {
    let a=0,b=points.length-1;
    while(a<b){
        const mid=(a+b)>>>1;
        if(points[mid][1]<x) a=mid+1;
        else b=mid;
    }
    return a && x-points[a-1][1]<=points[a][1]-x ? a-1 : a;
}

// The slider visits observations, not equally spaced dates. Individual
// listing updates can sit very close together on a time-scaled plot.
function readingSteps(probe, slider, time, total, move, signal) {
    let position = probe.querySelector('.tc-reading-index');
    if (position) {
        position.hidden = false;
    } else {
        position = document.createElement('small');
        position.className = 'tc-reading-index';
        position.setAttribute('aria-hidden', 'true');
        time.after(position);
    }
    let controls = probe.querySelector('.tc-read-steps');
    let prev, next, announce;
    const wire = (b, by) => {
        b.addEventListener('click', () => {
            if (b.getAttribute('aria-disabled') === 'true') return;
            move(by);
            announce.textContent = slider.getAttribute('aria-valuetext');
        }, {signal});
    };
    if (controls) {
        controls.hidden = false;
        [prev, next] = controls.querySelectorAll('button');
        announce = controls.querySelector('output');
        wire(prev, -1);
        wire(next, 1);
    } else {
        controls = document.createElement('div');
        controls.className = 'tc-read-steps';
        announce = document.createElement('output');
        announce.className = 'tc-sr';
        function button(by, label) {
            const b = document.createElement('button');
            b.type = 'button';
            b.className = 'tc-view-button';
            b.textContent = by < 0 ? '←' : '→';
            b.title = label;
            b.setAttribute('aria-label', label);
            wire(b, by);
            return b;
        }
        prev = button(-1, t('back', 'Previous reading'));
        next = button(1, t('next_page', 'Next reading'));
        slider.before(controls);
        controls.append(prev, slider, next, announce);
    }
    return i => {
        prev.setAttribute('aria-disabled', String(i === 0));
        next.setAttribute('aria-disabled', String(i === total - 1));
        position.textContent = n(i + 1) + ' / ' + n(total);
    };
}

function inspect(section, signal) {
    const probe=section.querySelector('.tc-probe');
    if(!probe) return;
    const {mode,indexed,unit}=probe.dataset;
    const points=JSON.parse(probe.dataset.points);
    const names=JSON.parse(probe.dataset.series);
    const slider=probe.querySelector('input');
    const time=probe.querySelector('time');
    const reading=probe.querySelector('span');
    const figures=[...section.querySelectorAll('.tc-study-plot')];
    const charts=figures.map(figure=>{
        const scene=figure.querySelector('.tc-scene');
        const marker=document.createElement('i');
        marker.className='tc-guide';
        const band=document.createElement('i');
        band.className='tc-drag-band';
        band.hidden=true;
        scene.append(marker,band);
        const width=scene.querySelector('svg').viewBox.baseVal.width;
        return {scene,marker,band,width,caption:figure.querySelector('figcaption span')};
    });
    const box=section.querySelector('.tc-slice');
    const select=box?.querySelector('.tc-slice-mode');
    const zoom=box?.querySelector('a');
    const density=mode==='density';
    const perChart=charts[0].caption;
    // Keep a single comparison fully readable at large text sizes. An
    // overlay with many series gets a keyboard-scrollable reading instead.
    if(!perChart && names.length>2) reading.tabIndex=0;
    let start=null, end=null, drag=null, index;
    const position=(i,width)=>Math.max(0,Math.min(100,points[i][1]*10/width));

    const move=delta=>render(Math.max(0,Math.min(points.length-1,index+delta)));
    const steps=points.length>1 ? readingSteps(probe,slider,time,points.length,move,signal) : null;
    function render(i) {
        if (i===index) return;
        index=i;
        const [ts,,floor,pressure,values]=points[i];
        const text=[];
        const cellValues=new Map();
        for(const row of values){
            const value=label(mode,indexed==='true',row);
            const name=names[row[0]];
            const volume=density?'':' · '+counted(row[2],'unit')+' · '+counted(row[3],'sale');
            text.push((name?name+' · ':'')+value+volume);
            cellValues.set(row[0],value);
        }
        if(floor!==null) text.push('Floor '+n(floor)+' '+t('gil', 'gil'));
        if(pressure){
            const [state,cuts,trims,sellers]=pressure;
            text.push(['','Calm','Churn','Price war'][state]+' · '+counted(cuts,'cut')+' · '+counted(trims,'trim')+' · '+counted(sellers,'seller'));
        }
        time.textContent=stamp(ts);
        reading.textContent=perChart?counted(values.length,'market')+' with sales':text.join(' / ');
        slider.value=i;
        steps?.(i);
        const ordinal=steps?'Reading '+n(i+1)+' of '+n(points.length)+' · ':'';
        slider.setAttribute('aria-valuetext',ordinal+time.textContent+' · '+text.join(' / '));
        for (const [j,{marker,width,caption}] of charts.entries()){
            marker.style.left=position(i,width)+'%';
            if(caption) caption.textContent=cellValues.get(j)||'—';
        }
    }

    function selection(){
        if(!box) return;
        const a=start??end, b=end??start;
        const both=start!==null && end!==null;
        zoom.hidden=!both;
        for(const {band,width} of charts){
            band.hidden=a===null;
            if(a===null) continue;
            const left=position(Math.min(a,b),width);
            band.style.left=left+'%';
            band.style.width=Math.max(.2,position(Math.max(a,b),width)-left)+'%';
        }
        for(const [edge,value] of [['from',start],['to',end]]){
            const button=box.querySelector('[data-edge='+edge+']');
            button.setAttribute('aria-pressed',String(value!==null));
            button.title=value===null?'':stamp(points[value][0]);
        }
        if(!both) return;
        // Reuse a canonical link for this scope and layout. The last
        // bucket starts at its timestamp and must be included in full.
        const url=new URL(section.querySelector('a[data-study="7d"]').href);
        url.searchParams.delete('range');
        url.searchParams.set('from',Math.max(0,points[Math.min(a,b)][0]));
        const last=points[Math.max(a,b)];
        url.searchParams.set('to',last[0]+(last[4].length?Math.max(1,Number(unit)):1));
        zoom.href=url.href;
        zoom.setAttribute('aria-label','Zoom from '+stamp(points[Math.min(a,b)][0])+' to '+stamp(points[Math.max(a,b)][0]));
    }
    function drawing(on){
        section.classList.toggle('tc-drawing',on);
        select?.setAttribute('aria-pressed',String(on));
        if(!on){start=end=drag=null;selection();}
    }
    if(box){
        box.hidden=false;
        select.addEventListener('click',()=>drawing(!section.classList.contains('tc-drawing')), {signal});
        box.querySelector('[data-edge=from]').addEventListener('click',()=>{start=index; selection();}, {signal});
        box.querySelector('[data-edge=to]').addEventListener('click',()=>{end=index; selection();}, {signal});
        section.addEventListener('keydown',e=>{if(e.key==='Escape')drawing(false);}, {signal});
    }
    for(const {scene,width} of charts){
        let cachedRect = null;
        let moveRaf = 0;
        let pendingX = 0;
        const invalidate = () => { cachedRect = null; };
        window.addEventListener('resize', invalidate, {signal, passive:true});
        window.addEventListener('scroll', invalidate, {signal, passive:true});
        function pointAt(clientX){
            const rect = cachedRect || (cachedRect = scene.getBoundingClientRect());
            return nearest(points,10*width*(clientX-rect.x)/rect.width);
        }
        scene.addEventListener('pointerenter',()=>{ cachedRect = scene.getBoundingClientRect(); }, {signal});
        scene.addEventListener('pointerdown',e=>{
            if(e.button!==0 || !e.isPrimary) return;
            cachedRect = scene.getBoundingClientRect();
            render(pointAt(e.clientX));
            if(box && (section.classList.contains('tc-drawing') || e.pointerType==='mouse')){
                scene.setPointerCapture(e.pointerId);
                drag=index;
            }
        }, {signal});
        scene.addEventListener('pointermove',e=>{
            if(!e.isPrimary || (!e.buttons && e.pointerType==='touch')) return;
            pendingX = e.clientX;
            if (moveRaf) return;
            moveRaf = requestAnimationFrame(() => {
                moveRaf = 0;
                render(pointAt(pendingX));
                if(drag!==null && index!==drag){
                    start=drag; end=index;
                    selection();
                }
            });
        }, {signal});
        scene.addEventListener('lostpointercapture',()=>{
            if (moveRaf) { cancelAnimationFrame(moveRaf); moveRaf = 0; }
            drag=null;
        }, {signal});
    }
    slider.addEventListener('input',()=>render(Number(slider.value)), {signal});
    slider.addEventListener('keydown',e=>{
        if(e.key!=='PageUp' && e.key!=='PageDown')return;
        e.preventDefault();
        move(e.key==='PageUp'?10:-10);
    }, {signal});
    slider.hidden=points.length<2;
    render(Number(slider.value));
}

// Keep forms outside the replaceable panel current, so navigating to a
// different world or quality also keeps the selected type and window.
export function enableStudy(signal){
    const section=document.querySelector('.tc-study');
    inspect(section, signal);
    section.dataset.active='true';
    const dates=section.querySelector('.tc-dates');
    if (!dates) return;
    dates.addEventListener('keydown',event=>{
        if(event.key==='Escape'){
            dates.open=false;
            dates.querySelector('summary').focus();
        }
    }, {signal});
    document.addEventListener('click',event=>{
        if(dates.open && !dates.contains(event.target)) dates.open=false;
    }, {signal});
    const form=dates.querySelector('form');
    const field=form.elements.namedItem('from');
    form.addEventListener('input',()=>field.setCustomValidity(''), {signal});
    form.addEventListener('submit',event=>{
        const data=new FormData(form);
        const from=Date.parse(data.get('from')+'Z'),to=Date.parse(data.get('to')+'Z');
        if(!(from<to && from<Date.now())){
            event.preventDefault();
            field.setCustomValidity('Choose a start before the end of the window and before now.');
            field.reportValidity();
        }
    }, {signal});
}
