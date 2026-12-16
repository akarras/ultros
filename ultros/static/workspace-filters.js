// Optional enhancements for the server's GET form. The selected field
// already contains any editable values in Classic's units.
export function setupRule(form) {
    const {field,op,bound,upper}=form.elements;
    const submit=form.querySelector('button[type=submit]');
    const dates=op.querySelector('[value=dates]');
    const nativeDates=dates && typeof FormDataEvent==='function';
    const inputs=[bound,upper];
    let calendar,amounts,editingDates=false;
    function localStamp(d){
        return new Date(d.getTime()-d.getTimezoneOffset()*60000).toISOString().slice(0,19);
    }
    function asLocal(utc){
        if(!nativeDates || !utc)return utc;
        const d=new Date(utc+'Z');
        return Number.isFinite(d.getTime())?localStamp(d):'';
    }
    // During a fall-back hour two instants can share one wall time.
    // Keep the original instant when the reader leaves that side alone.
    const originals=new Map();
    if(nativeDates){
        dates.textContent='Date range (local)';
        for(const input of inputs)input.addEventListener('input',()=>{
            if(!editingDates)return;
            const d=new Date(input.value);
            const valid=!input.value || Number.isFinite(d.getTime()) && localStamp(d).startsWith(input.value);
            input.setCustomValidity(valid?'':'Choose a valid time in your local time zone.');
        });
        form.addEventListener('formdata',event=>{
            if(!editingDates)return;
            for(const n of inputs)if(n.value && !n.disabled){
                const saved=originals.get(n);
                const date=new Date(n.value);
                if(saved?.local===n.value)event.formData.set(n.name,saved.utc);
                else if(Number.isFinite(date.getTime()))event.formData.set(n.name,date.toISOString().slice(0,19));
            }
        });
    }
    const shortcuts=document.createElement('div');
    if(dates){
        shortcuts.className='tc-within';
        shortcuts.setAttribute('role','group');
        shortcuts.setAttribute('aria-label','Set time range');
        shortcuts.append('Last');
        for(const span of ['24h','3d','7d','30d']){
            const button=document.createElement('button');
            button.type='button';
            button.textContent=span;
            button.setAttribute('aria-label','Last '+span);
            button.onclick=()=>{
                bound.value=span;
                upper.value='';
                submit.focus();
            };
            shortcuts.append(button);
        }
        form.append(shortcuts);
    }
    function change(){
        const hasField=!!field.value;
        const kind=field.selectedOptions[0]?.dataset.kind;
        const text=kind==='text', mixed=kind==='mixed', time=kind==='time';
        for (const option of op.options) {
            const unavailable={
                contains:!(text || mixed), range:text, dates:!time, needed:!mixed,
                lt:time||text, eq:time, ne:time
            }[option.value] || false;
            option.hidden=option.disabled=unavailable;
        }
        if(op.selectedOptions[0]?.disabled)op.value=text?'contains':'range';
        const absolute=op.value==='dates';
        const range=op.value==='range'||absolute;
        const value=hasField&&!['present','missing','needed'].includes(op.value);
        if(absolute!==editingDates){
            inputs.forEach((n,i)=>{
                (editingDates?calendar:amounts)[i]=n.value;
                n.setCustomValidity('');
                n.type=absolute && nativeDates?'datetime-local':'text';
                n.step=absolute?'1':'any';
                n.value=(absolute?calendar:amounts)[i];
            });
            editingDates=absolute;
        }
        shortcuts.hidden=!time||op.value!=='range';
        op.closest('label').hidden=op.disabled=!hasField;
        bound.closest('label').hidden=bound.disabled=!value;
        upper.closest('label').hidden=upper.disabled=!hasField||!range;
        bound.closest('label').firstChild.textContent=time?'From':range?'Min':'Value';
        upper.closest('label').firstChild.textContent=time?'Through':'Max';
        bound.required=value&&!range;
        bound.placeholder=absolute?'UTC date and time':time?'e.g. 7d':
            range?'Any':text?'Text':mixed&&op.value!=='lt'?'Gil or needed':'Amount';
        upper.placeholder=absolute?'UTC date and time':time?'e.g. 1d':'Any';
        op.querySelector('[value=range]').textContent=time?'Time ago':'Range';
        submit.textContent=hasField?'Apply filter':'Set history';
    }
    function select(initial=false){
        // Keep server validation errors and input typed while this script
        // was still loading. Only untouched controls receive saved values.
        const choice=field.selectedOptions[0];
        const submitted=initial && (choice?.defaultSelected || field.selectedIndex>0 ||
            op.selectedIndex>0 && !op.selectedOptions[0].defaultSelected || inputs.some(n=>n.value!==n.defaultValue));
        const data=choice?.dataset||{};
        const values=submitted?inputs.map(n=>n.value):[data.lower||'',data.upper||''];
        if(!submitted)op.value=data.op || (data.kind==='text'?'contains':'range');
        originals.clear();
        amounts=op.value==='dates'?['','']:values;
        calendar=op.value==='dates'?values.map(asLocal):['',''];
        editingDates=false;
        inputs.forEach((n,i)=>{
            n.type='text';
            n.setCustomValidity('');
            n.value=amounts[i];
        });
        change();
        if(editingDates)inputs.forEach((n,i)=>originals.set(n,{local:n.value,utc:values[i]}));
    }
    field.addEventListener('change',()=>select());
    op.addEventListener('change',change);
    select(true);
}
