// The same form powers the arrow buttons and optional pointer reordering.
// Only accept drops within the current group, including during a browser drag
// initiated outside the page. The server checks the displayed order again.
export function enableReorder() {
    for (const group of document.querySelectorAll('.tc-roster')) {
        let source, target;
        const mark = row => {
            target?.classList.remove('tc-drop-before','tc-drop-after');
            target=row;
            if (row) row.classList.add(source.compareDocumentPosition(row) & Node.DOCUMENT_POSITION_FOLLOWING ?
                'tc-drop-after' : 'tc-drop-before');
        };
        const clear = () => {
            mark(null);
            source?.classList.remove('tc-dragging');
            source=null;
        };
        for (const form of group.querySelectorAll('.tc-position')) {
            const row=form.closest('li');
            const grip=document.createElement('span');
            grip.className='tc-grip';
            grip.textContent='⠿';
            grip.title='Drag to reorder';
            grip.setAttribute('aria-hidden','true');
            grip.draggable=true;
            grip.addEventListener('dragstart',event=>{
                source=row;
                event.dataTransfer.setData('text/plain',row.querySelector('a').innerText);
                event.dataTransfer.effectAllowed='move';
                row.classList.add('tc-dragging');
            });
            grip.addEventListener('dragend',clear);
            row.addEventListener('dragover',event=>{
                if (!source) return;
                event.preventDefault();
                event.dataTransfer.dropEffect='move';
                mark(row===source ? null : row);
            });
            row.addEventListener('drop',event=>{
                if (!source) return;
                event.preventDefault();
                if (row!==source) {
                    const action=source.querySelector('.tc-position');
                    action.elements.namedItem('target').value=row.dataset.owned;
                    const move=document.createElement('input');
                    move.type='hidden';
                    move.name='action';
                    move.value='move';
                    action.append(move);
                    action.requestSubmit();
                    move.remove();
                }
                clear();
            });
            form.prepend(grip);
        }
    }
}
