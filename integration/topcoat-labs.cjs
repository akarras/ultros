'use strict';
const assert = require('node:assert/strict');
const {join} = require('node:path');

// Start in classic with no TOPCOAT cookie. Native forms must also work when
// the regular client never finishes loading, the locale changes, or a user
// leaves from an old tab after switching in a different one.
module.exports = async function labs(browser, base, artifacts) {
    const context = await browser.createBrowserContext();
    const setting = '[data-testid="market-beta-setting"]';
    const toggle = setting + ' [role=switch]';
    const leave = '[data-testid="leave-market-beta"] button';
    const preferences = {
        HOME_WORLD:'Gilgamesh', theme_mode:'dark', theme_palette:'ishgard',
        HIDE_ADS:'true', LABS_DALAMUD:'true', unrelated:'untouched'
    };
    try {
        const tab = await context.newPage();
        const errors = [];
        tab.on('pageerror', e => errors.push(e.message));
        await tab.setJavaScriptEnabled(false);
        await tab.setViewport({width:320, height:740, isMobile:true, hasTouch:true});
        await tab.setCookie(...Object.entries(preferences).map(([name,value]) => ({url:base.href,name,value})));
        const go = async path => {
            const res = await tab.goto(new URL(path,base).href,{waitUntil:'load', timeout:90000});
            assert.equal(res.status(),200,path);
        };
        const inspect = async (selected, server, gaps=true) => {
            assert.equal(!!await tab.$('#tc-page'),server,tab.url());
            assert.equal(!!await tab.$('link#leptos[rel=stylesheet]'),!server,'Classic keeps its application stylesheet');
            assert.equal(!!await tab.$('link[href*="workspace-foundation.css"]'),server,'Only server pages use the small shell');
            assert.equal(!!await tab.$(leave),server,'Only Topcoat should have the exit shortcut');
            assert.equal((await tab.$$(toggle)).length,1,tab.url());
            assert.equal(await tab.$eval(toggle, el=>el.getAttribute('aria-checked')),String(selected));
            assert.ok(await tab.$eval(toggle, el => el.offsetHeight >= 44 && el.offsetWidth >= 44));
            if (gaps) {
                const text = await tab.$$eval(setting+' .market-beta-gaps li', els => els.map(el=>el.innerText));
                assert.equal(text.length,2);
                assert.match(text.join(' '),/analyzer.*offline/);
            }
            assert.ok(await tab.$eval(setting, el => el.scrollWidth <= el.clientWidth + 1
                && el.getBoundingClientRect().left >= 0
                && el.getBoundingClientRect().right <= document.documentElement.clientWidth+1),
                'Labs must fit a narrow screen');
        };
        const submit = async (selector, selected, keyboard=false) => {
            // The form returns to the language the address asked for.
            const lang = new URL(tab.url()).searchParams.get('lang');
            if (keyboard) await tab.focus(selector);
            const [res] = await Promise.all([
                tab.waitForNavigation({waitUntil:'load',timeout:90000}),
                keyboard ? tab.keyboard.press('Space') : tab.click(selector)
            ]);
            assert.equal(res.status(),200);
            const url = new URL(tab.url());
            url.searchParams.delete('lang','en');
            assert.equal(url.pathname+url.search+url.hash,
                '/settings' + (lang && lang !== 'en' ? '?lang=' + lang : '') + '#labs');
            const cookies = Object.fromEntries((await tab.cookies()).map(c=>[c.name,c.value]));
            assert.equal(cookies.TOPCOAT,selected?'1':'0');
            for (const [key,value] of Object.entries(preferences)) assert.equal(cookies[key],value,key);
        };

        await go('/settings#labs');
        await inspect(false,false);
        await tab.screenshot({path:join(artifacts,'labs-classic-phone.png')});
        await submit(toggle,true,true);
        await inspect(true,true);
        await tab.screenshot({path:join(artifacts,'labs-topcoat-phone.png')});
        await go('/item/Gilgamesh/5057');
        await tab.click('.tc-menu-jump');
        await submit(leave,false);
        await inspect(false,false);

        // Joining via a legacy full-page link must clear the page-only override.
        await tab.setViewport({width:1360,height:920});
        preferences.theme_mode = 'light';
        await tab.setCookie({url:base.href,name:'theme_mode',value:'light'});
        await go('/settings?full=1#labs');
        await submit(toggle,true);
        await inspect(true,true);
        await tab.screenshot({path:join(artifacts,'labs-topcoat-desktop.png')});
        await go('/settings?full=1#labs');
        await inspect(true,false);
        await submit(toggle,false);
        await inspect(false,false);
        await tab.screenshot({path:join(artifacts,'labs-classic-desktop.png')});

        await submit(toggle,true);
        await go('/settings?lang=ja#labs');
        await inspect(true,true,false);
        assert.match(await tab.$eval(toggle,el=>el.innerText),/戻る/);
        await submit(toggle,false);
        await go('/settings?lang=en#labs');
        await inspect(false,false);
        await submit(toggle,true);
        // A second tab has already left. This exit still leads to classic.
        await tab.setCookie({url:base.href,name:'TOPCOAT',value:'0'});
        await submit(leave,false,true);
        await inspect(false,false);

        // With scripting enabled the same sidebar moves into a modal drawer.
        await tab.setJavaScriptEnabled(true);
        await tab.evaluateOnNewDocument(()=>{
            addEventListener('ultros:hydrated',()=>{window.__labsHydrated=true;},{once:true});
        });
        const hydrated = () => tab.waitForFunction(()=>window.__labsHydrated,{timeout:90000});
        await tab.setViewport({width:390,height:844,isMobile:true,hasTouch:true});
        await tab.setCookie({url:base.href,name:'TOPCOAT',value:'1'});
        await go('/item/Gilgamesh/5057');
        await tab.waitForSelector('.mobile-bar [aria-controls=tc-mobile-nav]',{visible:true});
        await tab.click('.mobile-bar [aria-controls=tc-mobile-nav]');
        await tab.waitForSelector('#tc-mobile-nav[open] '+leave,{visible:true});
        await tab.screenshot({path:join(artifacts,'labs-leave-drawer.png')});
        await submit(leave,false);
        // Classic starts its WASM download asynchronously. Check the final
        // controls and avoid aborting compilation when exercising history.
        await hydrated();
        await inspect(false,false);
        if (process.env.TEST_EDITORS === '1') {
            // A cached document or history entry must not put this browser
            // back into the beta after an explicit exit.
            await tab.goBack({waitUntil:'domcontentloaded',timeout:90000});
            assert.equal(new URL(tab.url()).pathname,'/item/Gilgamesh/5057');
            assert.equal(await tab.$('#tc-page'),null);
            await hydrated();
            await tab.goForward({waitUntil:'load',timeout:90000});
            await hydrated();
            await inspect(false,false);
            assert.equal((await tab.cookies()).find(c=>c.name==='TOPCOAT')?.value,'0');
        }
        assert.deepEqual(errors,[]);
    } finally {
        await context.close();
    }
};
