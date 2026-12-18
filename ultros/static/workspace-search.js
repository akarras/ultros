// Topcoat owns the request, cancellation and option markup. The browser
// manages combobox focus, including while a new query is being composed.
export function setup(find, {mount,send}, signal) {
    const box = find.form.querySelector('#tc-suggestions');
    box.replaceChildren(find.form.querySelector('#tc-search-panel').content.cloneNode(true));
    mount(box,signal);
    const panel = box.firstElementChild;
    find.setAttribute('role','combobox');
    find.setAttribute('aria-controls',box.id);
    find.setAttribute('aria-autocomplete','list');
    let term, index;
    const options = () => [...panel.querySelectorAll('a[role=option]')];
    function select(i) {
        index = i;
        const list = options();
        const active = list[i];
        for (const a of list) a.setAttribute('aria-selected',String(a === active));
        if (!active) return find.removeAttribute('aria-activedescendant');
        find.setAttribute('aria-activedescendant',active.id);
        active.scrollIntoView({block:'nearest'});
    }
    function refresh() {
        box.hidden = !term || panel.firstElementChild?.dataset.query !== term;
        find.setAttribute('aria-expanded',String(!box.hidden));
        select(-1);
    }
    const observer = new MutationObserver(refresh);
    observer.observe(panel,{childList:true,subtree:true,attributeFilter:['data-query']});
    signal.addEventListener('abort',()=>observer.disconnect(),{once:true});
    find.addEventListener('keydown', e => {
        if (e.isComposing || box.hidden) return;
        const list = options();
        const n = list.length;
        if (!n) return;
        if (e.key === 'Enter' && index >= 0) {
            e.preventDefault();
            list[index].click();
        } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
            e.preventDefault();
            select(e.key === 'ArrowDown' ? (index + 1) % n : index <= 0 ? n - 1 : index - 1);
        }
    }, {signal});
    return {
        hide() { term = ''; refresh(); },
        show(text) { term = text; send(panel,'suggest',text); refresh(); },
    };
}
