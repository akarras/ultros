// The Rust chart engine owns the geometry and observations. This module
// handles only the cursor, selection and same-item history navigation.
const date = new Intl.DateTimeFormat('en', {
    timeZone:'UTC', year:'numeric', month:'short', day:'numeric',
    hour:'2-digit', minute:'2-digit', hourCycle:'h23', timeZoneName:'short',
});
const number = new Intl.NumberFormat('en');
const n = v => number.format(v);
const stamp = ts => date.format(ts*1000);
const counted = (v,unit) => n(v)+' '+unit+(v===1?'':'s');

function label(mode,indexed,[,price,units,sales,a,b,c,d]) {
    switch(mode) {
        case 'density': return counted(a,'sale')+' · busiest band '+n(price)+'–'+n(units)+' gil ('+counted(sales,'sale')+')';
        case 'candles': return 'Open '+n(a)+' · high '+n(b)+' · low '+n(c)+' · close '+n(d)+' gil';
        case 'range': return n(a)+'–'+n(c)+' gil · median '+n(b);
        default: return indexed ? (price>0?'+':'')+(price/100).toFixed(2)+'%' : n(price/100)+' gil';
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
function readingSteps(slider, time, total, move) {
    const position=document.createElement('small');
    position.className='tc-reading-index';
    position.setAttribute('aria-hidden','true');
    time.after(position);
    const controls=document.createElement('div');
    controls.className='tc-read-steps';
    const announce=document.createElement('output');
    announce.className='tc-sr';
    function button(by,label) {
        const b=document.createElement('button');
        b.type='button';
        b.className='tc-view-button';
        b.textContent=by<0?'←':'→';
        b.title=label;
        b.setAttribute('aria-label',label);
        b.addEventListener('click',()=>{
            if(b.getAttribute('aria-disabled')==='true')return;
            move(by);
            announce.textContent=slider.getAttribute('aria-valuetext');
        });
        return b;
    }
    const prev=button(-1,'Previous reading');
    const next=button(1,'Next reading');
    slider.before(controls);
    controls.append(prev,slider,next,announce);
    return i=>{
        prev.setAttribute('aria-disabled',String(i===0));
        next.setAttribute('aria-disabled',String(i===total-1));
        position.textContent=n(i+1)+' / '+n(total);
    };
}

function inspect(section) {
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
    const steps=points.length>1 ? readingSteps(slider,time,points.length,move) : null;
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
        if(floor!==null) text.push('Floor '+n(floor)+' gil');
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
        select.addEventListener('click',()=>drawing(!section.classList.contains('tc-drawing')));
        box.querySelector('[data-edge=from]').addEventListener('click',()=>{start=index; selection();});
        box.querySelector('[data-edge=to]').addEventListener('click',()=>{end=index; selection();});
        section.addEventListener('keydown',e=>{if(e.key==='Escape')drawing(false);});
    }
    for(const {scene,width} of charts){
        function point(e){
            const rect=scene.getBoundingClientRect();
            return nearest(points,10*width*(e.clientX-rect.x)/rect.width);
        }
        scene.addEventListener('pointerdown',e=>{
            if(e.button!==0 || !e.isPrimary) return;
            render(point(e));
            if(box && (section.classList.contains('tc-drawing') || e.pointerType==='mouse')){
                scene.setPointerCapture(e.pointerId);
                drag=index;
            }
        });
        scene.addEventListener('pointermove',e=>{
            if(!e.isPrimary || (!e.buttons && e.pointerType==='touch')) return;
            render(point(e));
            if(drag!==null && index!==drag){
                start=drag; end=index;
                selection();
            }
        });
        scene.addEventListener('lostpointercapture',()=>{drag=null;});
    }
    slider.addEventListener('input',()=>render(Number(slider.value)));
    slider.addEventListener('keydown',e=>{
        if(e.key!=='PageUp' && e.key!=='PageDown')return;
        e.preventDefault();
        move(e.key==='PageUp'?10:-10);
    });
    slider.hidden=points.length<2;
    render(Number(slider.value));
}

// Keep forms outside the replaceable panel current, so navigating to a
// different world or quality also keeps the selected type and window.
function refreshLinks(url) {
    const keys=['mode','group','overlays','range','from','to','floor','pressure','sort','cellscale','goal','against'];
    const form=document.querySelector('.tc-market-bar form');
    const set=(key,value)=>{
        const field=form.elements.namedItem(key)||document.createElement('input');
        if(!value){field.remove();return;}
        field.type='hidden';
        field.name=key;
        field.value=value;
        if(!field.isConnected) form.append(field);
    };
    for(const key of [...keys,'hq','view']) set(key,url.searchParams.get(key));
    for(const a of document.querySelectorAll('.tc-market-bar a,.tc-section-tabs a')){
        if(a.getAttribute('href')?.startsWith('#')) continue;
        const target=new URL(a.href);
        const scope=a.closest('.tc-scopes');
        const quality=a.closest('.tc-quality');
        for(const key of [...keys,'show',...(scope?['view','hq']:[quality?'view':'hq'])]){
            const value=url.searchParams.get(key);
            if(value) target.searchParams.set(key,value);
            else target.searchParams.delete(key);
        }
        target.searchParams.delete('values');
        a.href=target.href;
    }
}

export function enableStudy(){
    let section=document.querySelector('.tc-study');
    let current=new URL(location.href);
    let pending;
    const activate=()=>{
        inspect(section);
        section.querySelector('.tc-dates')?.addEventListener('keydown',event=>{
            if(event.key==='Escape'){
                event.currentTarget.open=false;
                event.currentTarget.querySelector('summary').focus();
            }
        });
        section.dataset.active='true';
    };
    activate();
    async function go(url,push,source){
        pending?.abort();
        const request=pending=new AbortController();
        section.setAttribute('aria-busy','true');
        try{
            const response=await fetch(url,{headers:{'X-Ultros-Market':'chart'},signal:request.signal});
            if(!response.ok) throw new Error('Chart unavailable');
            const parsed=new DOMParser().parseFromString(await response.text(),'text/html');
            const next=parsed.body.firstElementChild;
            if(!next?.matches('section.tc-study#market-history') || next.nextElementSibling){
                throw new Error('Expected a chart fragment');
            }
            if(request.signal.aborted) return;
            if(push && url.href!==location.href) history.pushState(null,'',url);
            const key=source?.dataset.study;
            const y=section.getBoundingClientRect().top;
            // On phones return the space to the plot after a selection.
            const fold=source?.closest('.tc-study-options')?.querySelector('summary');
            const folded=fold && fold.getClientRects().length>0;
            if(!folded && section.querySelector('.tc-study-options[open]')){
                next.querySelector('.tc-study-options').open=true;
            }
            // Keep a submitted form reachable for keyboard users. When
            // changing the range or view, collapse it back to its summary.
            if(source?.closest('.tc-study-plan[open]')){
                next.querySelector('.tc-study-plan').open=true;
            }
            section.replaceWith(next);
            section=next;
            current=url;
            section.dispatchEvent(new Event('ultros:content',{bubbles:true}));
            activate();
            refreshLinks(url);
            const focus=[...section.querySelectorAll('[data-study]')].find(a=>
                key && a.dataset.study===(key==='clear-goal'?'goal':key==='clear-peer'?'peer':key) && (!['market','isolate'].includes(key) ||
                a.closest('.tc-series-control')?.textContent===source.closest('.tc-series-control')?.textContent));
            if(source){
                const target=folded?section.querySelector('.tc-study-options summary'):focus;
                (target?.closest('.tc-place')||target||section.querySelector('h2')).focus({preventScroll:true});
            }
            if(push){
                if(url.hash==='#tc-readings') section.querySelector('#tc-readings')?.scrollIntoView({block:'nearest'});
                else if(y< -90 || key==='zoom') section.scrollIntoView({block:'start'});
            }
        }catch{
            if(!request.signal.aborted) {
                if(url.href===location.href) location.reload();
                else location.assign(url);
            }
        }finally{
            if(request===pending) section.removeAttribute('aria-busy');
        }
    }
    section.parentElement.addEventListener('click',event=>{
        const link=event.target.closest('a[data-study][href]');
        if (!link || !section.contains(link) || event.defaultPrevented || event.button!==0 ||
            event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
        const url=new URL(link.href);
        if(url.origin!==location.origin || url.pathname!==location.pathname) return;
        event.preventDefault();
        go(url,true,link);
    });
    window.addEventListener('popstate',()=>{
        const url=new URL(location.href);
        if(url.pathname===current.pathname && url.search!==current.search) go(url,false);
    });
    // A normal GET submission is the fallback when scripting is disabled.
    section.parentElement.addEventListener('submit',event=>{
        const form=event.target;
        if (!section.contains(form)) return;
        if (form.matches('.tc-goal-form,.tc-pair-form')) {
            event.preventDefault();
            const url=new URL(form.action);
            url.search=new URLSearchParams(new FormData(form)).toString();
            go(url,true,form.querySelector('[data-study]'));
            return;
        }
        if (!form.closest('.tc-dates')) return;
        event.preventDefault();
        const data=new FormData(form);
        const from=Date.parse(data.get('from')+'Z'),to=Date.parse(data.get('to')+'Z');
        const field=form.elements.namedItem('from');
        field.setCustomValidity('');
        if(!(from<to && from<Date.now())){
            field.setCustomValidity('Choose a start before the end of the window and before now.');
            field.reportValidity();
            form.addEventListener('input',()=>field.setCustomValidity(''),{once:true});
            return;
        }
        data.set('from',Math.floor(from/1000));
        data.set('to',Math.floor(to/1000));
        const url=new URL(form.action);
        url.search=new URLSearchParams(data).toString();
        go(url,true,form);
    });
    document.addEventListener('click',e=>{
        const details=section.querySelector('.tc-dates[open]');
        if(details && !details.contains(e.target)) details.open=false;
    });
}
