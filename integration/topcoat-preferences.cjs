const assert = require('node:assert/strict');

// A new profile exercises first run without touching saved presets or a
// test-auth session held by the other checks.
module.exports = async function preferences(browser,base,world) {
    const context=await browser.createBrowserContext();
    try {
        const tab=await context.newPage();
        const requests=[];
        const errors=[];
        tab.on('pageerror',e=>errors.push(e.message));
        await tab.setRequestInterception(true);
        tab.on('request',r=>{
            const url=new URL(r.url());
            if (['data:','blob:'].includes(url.protocol)) return r.continue();
            if (url.origin!==base.origin) return r.respond({status:200,contentType:'application/javascript',body:''});
            requests.push(url.pathname);
            return r.continue();
        });
        const visit=async p=>{
            const res=await tab.goto(new URL(p,base).href,{waitUntil:'domcontentloaded'});
            assert.equal(res.status(),200);
        };
        const click=async s=>{
            const [res]=await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click(s)]);
            assert.equal(res.status(),200);
        };
        const cookies=async()=>Object.fromEntries((await tab.cookies()).map(c=>[c.name,decodeURIComponent(c.value)]));
        const jar=Object.entries({
            TOPCOAT:'1',theme_mode:'dark',theme_palette:'sky',HIDE_ADS:'true',
            CRAFT_OPTIONS:encodeURIComponent(JSON.stringify({require_hq:true,include_subcrafts:true,exclude_shards:false})),
            unrelated:'saved',
        }).map(([name,value])=>({name,value,url:base.href}));
        await tab.setCookie(...jar);
        await tab.setJavaScriptEnabled(false);
        await visit('/welcome');
        assert.ok(await tab.$('#worlds [name=home][required]'));
        assert.equal(await tab.$$eval('#worlds [name=language] option',options=>options.length),7);
        await tab.select('#worlds [name=home]',world);
        await tab.select('#worlds [name=zone]','Aether');
        await click('#worlds button');
        assert.equal(new URL(tab.url()).pathname,'/');
        const initial=await cookies();
        assert.equal(initial.HOME_WORLD,world);
        assert.equal(initial.PRICE_ZONE,'Aether');
        assert.equal(initial.i18n_pref_locale,'en');
        await visit('/settings');
        assert.equal(await tab.$eval('#worlds [name=home]',e=>e.value),world);
        assert.equal(await tab.$eval('#worlds [name=zone]',e=>e.value),'Aether');
        assert.equal(await tab.$eval('#appearance [name=palette]:checked',e=>e.value),'ishgard');
        assert.equal(await tab.$$eval('#levels [type=number]',es=>es.length),8);
        const level='#levels input[name=blacksmith]';
        await tab.focus(level);
        await tab.keyboard.press('End');
        for(let i=0;i<3;i++) await tab.keyboard.press('Backspace');
        await tab.keyboard.type('57');
        await click('#levels button');
        const current=await cookies();
        const levels=JSON.parse(current.CRAFTER_LEVELS);
        assert.equal(levels.blacksmith,57);
        assert.equal(levels.carpenter,100);
        assert.equal(Object.keys(levels).length,8);
        for(const name of ['unrelated','HOME_WORLD','PRICE_ZONE','CRAFT_OPTIONS','theme_palette','HIDE_ADS'])
            assert.equal(current[name],initial[name],name);
        assert.equal(await tab.$eval(level,e=>e.value),'57');
        await tab.click('label:has([name=palette][value=crystarium])');
        await tab.click('label:has([name=mode][value=light])');
        await click('#appearance button');
        assert.equal(await tab.$eval('html',e=>e.dataset.theme),'light');
        assert.equal(await tab.$eval('html',e=>e.dataset.palette),'crystarium');
        await tab.select('#ads select','false');
        await click('#ads button');
        assert.equal((await cookies()).HIDE_ADS,undefined);
        await tab.select('#ads select','true');
        await click('#ads button');
        assert.equal((await cookies()).HIDE_ADS,'true');
        await tab.select('#labs [name=enabled]','true');
        await click('#labs [data-testid=dalamud-labs-setting] button');
        assert.equal((await cookies()).LABS_DALAMUD,'true');
        await tab.setJavaScriptEnabled(true);
        await visit('/settings');
        await tab.waitForSelector('#tc-appearance:not([hidden])');
        await tab.click('label:has([name=palette][value=limsa])');
        await tab.click('label:has([name=mode][value=dark])');
        const read=()=>tab.evaluate(()=>['mode','palette'].map(k=>[
            document.querySelector('#tc-theme-'+k).value,
            document.querySelector('#appearance [name='+k+']:checked').value,
            localStorage.getItem('theme.'+k)
        ]));
        assert.deepEqual(await read(),[Array(3).fill('dark'),Array(3).fill('limsa')]);
        await tab.select('#tc-theme-palette','ishgard');
        assert.deepEqual(await read(),[Array(3).fill('dark'),Array(3).fill('ishgard')]);
        await visit('/settings');
        assert.equal((await cookies()).theme_palette,'ishgard');
        assert.equal((await cookies()).unrelated,'saved');
        assert.ok(!requests.some(p=>/\.wasm$|\.rkyv$/.test(p)));
        assert.deepEqual(errors,[]);

        const url=new URL('/market-beta/preferences',base);
        const submit=(body,source='same-origin',optIn=true)=>fetch(url,{method:'POST',body:new URLSearchParams(body),
            headers:{cookie:optIn?'TOPCOAT=1':'',origin:base.origin,'sec-fetch-site':source},redirect:'manual'});
        for (const [body,status,source,opt] of [
            [{section:'welcome',language:'en',home:'Aether',zone:'Aether'},400],
            [{section:'worlds',language:'en',home:world,zone:'Missing'},400],
            [{section:'worlds',language:'??',home:world,zone:''},400],
            [{section:'levels',...levels,carpenter:101},400],
            [{section:'levels',...levels,blacksmith:-1},400],
            [{section:'appearance',mode:'system',palette:'unknown'},400],
            [{section:'ads',hidden:'yes'},400],
            [{section:'classic'},403,'cross-site'],
            [{section:'topcoat'},403,'cross-site',false],
            [{section:'topcoat'},403,'same-site',false],
            [{section:'plugin',enabled:'true'},404,'same-origin',false],
        ]) {
            const res=await submit(body,source,opt);
            assert.equal(res.status,status,body.section);
            assert.equal(res.headers.has('set-cookie'),false);
        }
        for (const [section,value] of [['topcoat','1'],['classic','0']]) {
            const res=await submit({section,redirect:'https://example.invalid/',hidden:'true'},'same-origin',false);
            assert.equal(res.status,303);
            assert.equal(res.headers.get('location'),'/settings#labs');
            const cookies=res.headers.getSetCookie();
            assert.equal(cookies.length,1);
            assert.ok(cookies[0].startsWith('TOPCOAT='+value+';'));
            assert.match(cookies[0],/Max-Age=31536000/);
            assert.match(cookies[0],/SameSite=Lax/);
            assert.equal(/; Secure/i.test(cookies[0]),base.protocol==='https:');
        }
        const localized=await submit({section:'worlds',home:world,zone:'',language:'ja'});
        assert.equal(localized.status,303);
        assert.match(localized.headers.get('cache-control'),/no-store/);
        assert.match(localized.headers.get('set-cookie'),/i18n_pref_locale=ja/);
    } finally {
        await context.close();
    }
};
