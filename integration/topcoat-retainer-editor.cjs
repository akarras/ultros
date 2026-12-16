const assert=require('node:assert/strict');

// Exercise the existing roster without changing registrations or assignments.
module.exports=async function checkEditor(tab,visit) {
    await visit('/retainers/edit','manage-retainers');
    const facts=await tab.evaluate(async()=>{
        const read=async()=> (await (await fetch('/api/v2/user/retainer')).json()).retainers
            .map(([,rows])=>rows.map(([owned])=>String(owned.id)));
        const before=await read();
        const rows=[...document.querySelectorAll('.tc-roster')].map(g=>[...g.children].map(n=>n.dataset.owned));
        const viewer=document.querySelector('.tc-tools').dataset.viewer;
        const post=async fields=>new URL((await fetch('/market-beta/retainers',{
            method:'POST',body:new URLSearchParams(fields)
        })).url).searchParams.get('status');
        const changed=await post({viewer:'0',action:'assign',id:'0',character:'0'});
        const stale=rows.length && await post({viewer,action:'up',id:rows[0][0],order:'stale'});
        return {rows,before,after:await read(),changed,stale};
    });
    assert.deepEqual(facts.rows,facts.before);
    assert.deepEqual(facts.after,facts.before);
    assert.equal(facts.changed,'changed');
    if(facts.rows.length) assert.equal(facts.stale,'stale');
    await visit('/retainers/edit?q=%25%5F&world=Gilgamesh');
    assert.equal(await tab.$eval('#tc-track input[name=q]',n=>n.value),'%_');
    assert.equal(await tab.$eval('#tc-track select',n=>n.value),'Gilgamesh');
    assert.equal(await tab.$('#tc-track .tc-char-list li'),null);
}
