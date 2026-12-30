// Topcoat owns the comparison, labels and constraints. This adapter reads
// the selected option's saved values and converts civil time for FormData.
const i18n = () => globalThis.__ultrosI18n;
const loc = () => i18n()?.locale?.() || (typeof document !== 'undefined' && (document.documentElement?.dataset?.locale || document.documentElement?.lang)) || 'en';
const bcp = () => i18n()?.bcp47?.() || (loc() === 'cn' ? 'zh-Hans' : loc() === 'tc' ? 'zh-Hant' : loc());
const fmtNum = (n, opts) => i18n()?.fmtNum ? i18n().fmtNum(n, opts) : new Intl.NumberFormat(bcp(), opts).format(n);
const t = (key, fallback, vars) => i18n()?.t ? i18n().t(key, vars, fallback) : fallback;
export function setupRule(form, {runtime,lifetime}) {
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
        }, {signal:lifetime});
        form.addEventListener('formdata',event=>{
            if(!editingDates)return;
            for(const n of inputs)if(n.value && !n.disabled){
                const saved=originals.get(n);
                const date=new Date(n.value);
                if(saved?.local===n.value)event.formData.set(n.name,saved.utc);
                else if(Number.isFinite(date.getTime()))event.formData.set(n.name,date.toISOString().slice(0,19));
            }
        }, {signal:lifetime});
    }
    form.querySelector('.tc-within')?.addEventListener('click',event=>{
        const shortcut=event.target.closest('button');
        if(!shortcut)return;
        bound.value=shortcut.value;
        upper.value='';
        updatePreview();
        submit.focus();
    }, {signal:lifetime});
    function change(){
        const absolute=op.value==='dates';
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
    }
    function select(initial=false){
        // Keep server validation errors and input typed while this script
        // was still loading. Only untouched controls receive saved values.
        const choice=field.selectedOptions[0];
        const submitted=initial && (choice?.defaultSelected || field.selectedIndex>0 ||
            !op.selectedOptions[0]?.defaultSelected || inputs.some(n=>n.value!==n.defaultValue));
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
        // The runtime's EventTarget exposes the current value but not
        // selectedOptions. Send both values together on initial load too.
        runtime.send(op,'fieldkind',data.kind||'');
        // If a native submission paired an incompatible operator and
        // field, let the new bindings settle before checking availability.
        if(submitted)queueMicrotask(()=>{
            if(op.selectedOptions[0]?.disabled){
                op.value=data.kind==='text'?'contains':'range';
                op.dispatchEvent(new Event('change'));
            }
        });
        change();
        if(editingDates)inputs.forEach((n,i)=>originals.set(n,{local:n.value,utc:values[i]}));
    }
    const preview = form.querySelector('.tc-rule-preview') || (() => {
        const node = document.createElement('small');
        node.className = 'tc-rule-preview tc-dim';
        node.setAttribute('aria-live', 'polite');
        submit?.after(node);
        return node;
    })();
    const fmt = n => fmtNum(n, { maximumFractionDigits: 2 });
    // Match ultros_grid_core::units::parse_input. Both amounts and durations can
    // be numeric fields, but only amounts accept million/billion suffixes.
    function parseShorthand(raw, {kind, unit}) {
        const s = raw.trim();
        if (!s || kind === 'text' || !['range','lt','eq','ne'].includes(op.value)) return '';
        if (unit === 'gil' || unit === 'plain') {
            const num = s.replace(/[, _\u00a0]/g, '').match(/^([+-]?(?:\d+(?:\.\d*)?|\.\d+))([kmb])$/i);
            if (!num) return '';
            const mult = { k: 1e3, m: 1e6, b: 1e9 }[num[2].toLowerCase()];
            return fmt(Number(num[1]) * mult);
        }
        if (!['seconds','hours','timestamp'].includes(unit)) return '';
        const relative = unit === 'timestamp';
        const duration = relative ? s.replace(/^-\s*/, '') : s;
        const dur = duration.match(/^(\d+(?:\.\d*)?|\.\d+)\s*(s|secs?|seconds?|m|mins?|minutes?|h|hrs?|hours?|d|days?|w|wks?|weeks?)$/i);
        if (!dur) return '';
        const val = Number(dur[1]);
        const label = {s:'sec', m:'min', h:'hr', d:'day', w:'wk'}[dur[2][0].toLowerCase()];
        return fmt(val) + ' ' + label + (val === 1 ? '' : 's') + (relative ? ' ago' : '');
    }
    function updatePreview() {
        const data = field.selectedOptions[0]?.dataset || {};
        const a = parseShorthand(bound.value, data);
        const b = op.value === 'range' ? parseShorthand(upper.value, data) : '';
        const prefix = loc() === 'en' ? 'Interpreted: ' : t('preview', 'Preview') + ': ';
        if (a && b) preview.textContent = prefix + a + ' – ' + b;
        else if (a) preview.textContent = prefix + a;
        else if (b) preview.textContent = prefix + (loc() === 'en' ? 'up to ' : '≤ ') + b;
        else preview.textContent = '';
    }
    for (const input of inputs) input.addEventListener('input', updatePreview, { signal: lifetime });
    field.addEventListener('change',()=>{ select(); updatePreview(); }, {signal:lifetime});
    op.addEventListener('change',()=>{ change(); updatePreview(); }, {signal:lifetime});
    select(true);
    updatePreview();
}
