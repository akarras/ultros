const assert=require('node:assert/strict');

// Keep the Lodestone and account deletion out of local smoke tests. No
// properly confirmed delete or "link" action is ever submitted here.
module.exports=async function checkProfile(tab,visit){
    await visit('/profile','profile');
    const facts=await tab.evaluate(async()=>{
        const viewer=document.querySelector('.tc-tools').dataset.viewer;
        const page=document.querySelector('#tc-profile');
        const request=async(path)=>fetch(path,{cache:'no-store'}).then(r=>r.json());
        const characters=await request('/api/v1/characters');
        const gil=await request('/api/v1/user/gil/overview');
        const post=async params=>fetch('/market-beta/profile',{
            method:'POST',body:new URLSearchParams(params)
        });
        const malformed=await post({viewer,action:'delete',confirm:'incorrect'});
        const stale=await post({viewer:'0',character:'0',action:'unlink'});
        return {
            viewer,ids:characters.map(c=>String(c.id)).sort(),
            displayed:[...page.querySelectorAll('#tc-linked input[name=character]')].map(n=>n.value).sort(),
            consistent:[...page.querySelectorAll('input[name=viewer]')].every(n=>n.value===viewer),
            summary:!!page.querySelector('[data-testid=profile-gil-summary]'),
            balance:gil.has_data,
            malformed:malformed.status,status:new URL(stale.url).searchParams.get('status'),
            search:page.querySelector('#tc-character-find').method
        };
    });
    assert.ok(facts.viewer && facts.consistent);
    assert.deepEqual(facts.displayed,facts.ids);
    assert.equal(facts.summary,facts.balance);
    assert.equal(facts.search,'get');
    assert.equal(facts.malformed,400);
    assert.equal(facts.status,'changed');
    await tab.setJavaScriptEnabled(false);
    try {
        await visit('/profile?find=x');
        assert.ok(await tab.$('#tc-linked [role=alert]'));
        await tab.click('#tc-account-delete summary');
        const confirm='#tc-account-delete input[name=confirm]';
        await tab.type(confirm,'incorrect');
        assert.equal(await tab.$eval(confirm,n=>n.checkValidity()),false);
        if(facts.ids.length){
            await tab.click('.tc-char-list summary');
            assert.ok(await tab.$('.tc-char-list details[open] button[value=unlink]'));
        }
    } finally {
        await tab.setJavaScriptEnabled(true);
    }
};
