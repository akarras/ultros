#!/usr/bin/env node
/** Exercise an opt-in local Topcoat build. No external scripts or ad requests.
 * TEST_AUTH=1 creates a disposable shopping list on the local test account. */
const assert = require('node:assert/strict');
const {mkdirSync} = require('node:fs');
const {join} = require('node:path');
const puppeteer = require('puppeteer');
const hasClassicStartup = require('./topcoat-startup.cjs');
const followPage = require('./topcoat-follow.cjs');
const {openPanel, apply:applyPanel} = require('./topcoat-phone-controls.cjs');
const compareHistory = require('./topcoat-history.cjs');
const exercisePicker = require('./topcoat-picker.cjs');
const exerciseListEdit = require('./topcoat-list-edit.cjs');
const {verifyFlip,filterBasket} = require('./topcoat-markets.cjs');
const {checkRetainers} = require('./topcoat-retainers.cjs');
const {exerciseLayout, noScriptLayout, compareRecipePrices} = require('./topcoat-analyzers.cjs');

const base = new URL(process.env.BASE_URL || 'http://127.0.0.1:8080');
const artifacts = join(__dirname,'artifacts','topcoat');
const world = process.env.WORLD || 'Gilgamesh';
const nativePaths = [
    '/', '/settings', '/welcome', '/items', '/items?search=Iron+Ingot', '/items/category/10', '/items/category/1',
    '/items?world='+world+'&min-ilvl=3&max-ilvl=30&vendor-only=true&sort=grid:vendor&dir=desc',
    '/items/jobset/SAM?world='+world, '/history', '/item/'+world+'/5057?view=basket&need=12',
    '/item/5057', '/item/' + world + '/5057', '/list', '/help', '/help/flip-finder',
    '/flip-finder', '/vendor-resale','/recipe-analyzer','/venture-analyzer',
    '/scrip-sources','/leve-analyzer','/trends', '/privacy', '/cookie-policy', '/about', '/bot'
];
nativePaths.push('/recipe/43','/npc/1000001','/changelog','/items/jobset/SAM','/currency-exchange');
for (const tool of ['flip-finder','vendor-resale','recipe-analyzer','leve-analyzer',
    'scrip-sources','venture-analyzer','trends','vendor-sell','fc-crafting-analyzer']) {
    nativePaths.push('/' + tool + '/' + world);
}
nativePaths.push('/vendor-sell','/fc-crafting-analyzer','/retainers','/retainers/listings','/retainers/undercuts');
nativePaths.push('/groups', '/groups/987654321', '/group/invite/example','/list/invite/example');
nativePaths.push('/api-docs','/api-docs?op=postSparklines','/api-docs?model=ActiveListing');
nativePaths.push('/alerts','/alerts?tab=inbox','/alerts?tab=new&item=5057&market='+world);
nativePaths.push('/profile','/profile/gil','/retainers/edit');
nativePaths.push('/item/'+world+'/5057?view=verdicts&quality=nq',
    '/scrip-sources/'+world+'?prices=listings&crystals=1&rank=cost',
    '/scrip-sources/'+world+'?scrip=PurpleGatherers&rank=amount',
    '/scrip-sources/'+world+'?scrip=PurpleCrafters&job=BSM');

async function test() {
    assert.ok(['127.0.0.1','localhost','[::1]'].includes(base.hostname), 'use a local test server');
    mkdirSync(artifacts,{recursive:true});
    const server = async (path,headers = {},beta = 1) => {
        const cookie = [headers.cookie,'TOPCOAT='+beta].filter(Boolean).join('; ');
        const response = await fetch(new URL(path,base),{headers:{'Accept-Language':'en-US',...headers,cookie}});
        assert.equal(response.status,200,path);
        assert.match(response.headers.get('cache-control') || '',/private.*no-store/,path);
        return response.text();
    };
    const classicCookies = ['TOPCOAT=0', 'TOPCOAT=1; TOPCOAT=0'];
    if (process.env.TEST_COOKIE === '1') classicCookies.push('', 'OTHER_TOPCOAT=1', 'TOPCOAT=10');
    for (const cookie of classicCookies) {
        const response=await fetch(new URL('/items',base),{headers:{'Accept-Language':'en-US',cookie}});
        assert.equal(response.headers.get('x-ultros-renderer'),'leptos',cookie);
        const html = await response.text();
        assert.doesNotMatch(html,/id="ultros-workspace"/,cookie);
        assert.match(html,/__ULTROS_BOOTSTRAP__/,cookie);
    }
    await require('./topcoat-plugin.cjs').documents(base);
    // Invalid device IDs and legacy redirects still use the classic router.
    const classicPaths = [
        '/list/device/beta-test',
    ];
    for (const path of classicPaths) {
        const html = await server(path);
        assert.match(html,/__ULTROS_BOOTSTRAP__/,path);
        assert.doesNotMatch(html,/id="tc-page"/,path);
    }
    console.log('Verified',classicPaths.length,'classic fallback paths');
    for (const [path,to] of [['/analyzer?lang=ja','/flip-finder?lang=ja'],['/analyzer/' + world,'/flip-finder/' + world]]) {
        const res = await fetch(new URL(path,base),{redirect:'manual',headers:{cookie:'TOPCOAT=1'}});
        assert.equal(res.status,308,path);
        assert.equal(res.headers.get('location'),to);
    }
    for (const path of nativePaths) {
        const html = await server(path);
        assert.match(html,/id="tc-page"/,path);
        assert.match(html,/id="ultros-workspace"/,path);
        assert.ok(!hasClassicStartup(html), path + ' unexpected classic startup');
        assert.match(html,/side-nav-sections/,path);
        assert.match(html,/data-testid="leave-market-beta"/,path + ' needs a way back to classic');
        assert.equal((html.match(/<footer\b[^>]*\bsite-footer\b/g) || []).length,1,path + ' should have one site footer');
        if (path === '/items?search=Iron+Ingot') assert.match(html,/Iron Ingot<\/span>/);
        if (path === '/items/jobset/SAM' || path === '/currency-exchange') {
            const href = html.match(path === '/items/jobset/SAM'
                ? /href="(\/items\/jobset\/SAM\/set\/\d+[^"]*)"/
                : /href="(\/currency-exchange\/\d+)"/);
            assert.ok(href, 'No details for ' + path);
            const detail = href[1].replaceAll('&amp;', '&') + (path==='/currency-exchange' ? '?world='+world : '');
            nativePaths.push(detail);
        }
        console.log('Topcoat',path,Buffer.byteLength(html),'HTML bytes');
    }
    const text = '"><strong>query text</strong>';
    const encoded = '/items?search=' + encodeURIComponent(text);
    const escaped = await server(encoded);
    assert.match(escaped,/&lt;strong&gt;query text&lt;\/strong&gt;/);
    const classic = await server('/item/5057?full=1');
    assert.match(classic,/__ULTROS_BOOTSTRAP__/);
    assert.doesNotMatch(classic,/id="tc-page"/);
    assert.match(await server('/items/category/10?sort=grid:custom_metric'),/__ULTROS_BOOTSTRAP__/);
    assert.match(await server('/items?cols=custom'),/__ULTROS_BOOTSTRAP__/);
    assert.match(await server('/recipe-analyzer/'+world+'?cols=profit,level'),/__ULTROS_BOOTSTRAP__/);
    assert.match(await server('/recipe-analyzer/'+world+'?metrics=profit,profit'),/__ULTROS_BOOTSTRAP__/);
    const levels = {carpenter:0, blacksmith:0, armorer:0, goldsmith:0, leatherworker:0, weaver:0, alchemist:0, culinarian:0};
    const settings = 'CRAFTER_LEVELS='+encodeURIComponent(JSON.stringify(levels))+'; CRAFT_OPTIONS='+
        encodeURIComponent(JSON.stringify({include_subcrafts:true, exclude_shards:false}));
    for (const beta of [0,1]) {
        const themed = await server('/privacy',{cookie:'theme_mode=light; theme_palette=sky'},beta);
        assert.match(themed,/<html [^>]*data-theme="light"[^>]*data-palette="ishgard"/);
        const fallback = await server('/privacy',{cookie:'theme_mode=invalid; theme_palette=invalid'},beta);
        assert.match(fallback,/<html [^>]*data-theme="dark"[^>]*data-palette="ultros"/);
    }
    const zero=await server('/recipe-analyzer/'+world,{cookie:settings});
    assert.match(zero,/<h2>0 matches<\/h2>|couldn’t calculate/);
    assert.match(zero,/Using your saved crafter levels/);
    assert.match(zero,/name="crystals"[^>]*><option value="0">Exclude<\/option><option value="1" selected/);
    const csv=await fetch(new URL('/market-beta/recipe-analyzer/export.csv?world='+world+'&metrics=profit,roi',base),
        {headers:{cookie:'TOPCOAT=1; '+settings}});
    if (csv.status===200) assert.equal((await csv.text()).trim(),'Item,Context,Profit,Return,Details,Market URL');
    else assert.equal(csv.status,503);
    assert.match(await server('/vendor-resale/'+world+'?job=BSM'),/__ULTROS_BOOTSTRAP__/);
    assert.match(await server('/scrip-sources/'+world+'?scrip=Unknown'),/__ULTROS_BOOTSTRAP__/);
    assert.match(await server('/flip-finder/'+world+'?max-roi=NaN'),/__ULTROS_BOOTSTRAP__/);
    const exportPath = '/market-beta/scrip-sources/export.csv?world='+encodeURIComponent(world);
    for (const [path,cookie,status] of [
        [exportPath,'TOPCOAT=0',404], [exportPath+'&gf=unsupported','TOPCOAT=1',400],
        [exportPath+'&job=Unknown','TOPCOAT=1',400], [exportPath+'&full=1','TOPCOAT=1',400],
        [exportPath+'&metrics=cost,cost','TOPCOAT=1',400], [exportPath+'&metrics=profit','TOPCOAT=1',400],
        ['/market-beta/not-a-tool/export.csv?world='+world,'TOPCOAT=1',400],
        ['/market-beta/scrip-sources/export.csv?world=North-America','TOPCOAT=1',400],
        ['/market-beta/scrip-sources/export.csv?world='+encodeURIComponent('红玉海')+'&buy=connected','TOPCOAT=1',400],
    ]) {
        const response=await fetch(new URL(path,base),{headers:{cookie}});
        assert.equal(response.status,status,path);
        assert.match(response.headers.get('cache-control') || '',/private.*no-store/);
        assert.equal(response.headers.get('content-disposition'),null);
        await response.body?.cancel();
    }
    assert.match(await server('/?lang=fr'),/<html lang="fr"[^>]*>[^]*id="ultros-workspace"/);
    // Use the same item and preference through each locale-selection path.
    // Titles catch a translated shell accidentally paired with English records.
    const itemNames = {en:'Iron Ingot',cn:'黑铁锭',de:'Eisenbarren',fr:'Lingot de fer',ja:'アイアンインゴット',ko:'철 주괴',tc:'黑鐵錠'};
    for (const [locale, name] of Object.entries(itemNames)) {
        const other = locale==='en' ? 'ja' : 'en';
        for (const [lang, preference, browserLanguage] of [
            [locale, other, other], ['', locale, other], ['', '', locale]
        ]) {
            const url = new URL('/item/'+world+'/5057',base);
            if (lang) url.searchParams.set('lang',lang);
            const choice = preference ? '; i18n_pref_locale='+preference : '';
            const res = await fetch(url,{headers:{'Accept-Language':{cn:'zh-CN',tc:'zh-TW'}[browserLanguage]||browserLanguage,
                cookie:'TOPCOAT=1; HIDE_ADS=true'+choice}});
            const step = JSON.stringify({locale,lang,preference,browserLanguage});
            assert.equal(res.status,200,step);
            assert.equal(res.headers.get('x-ultros-renderer'),'server',step);
            const html = await res.text();
            assert.equal(html.match(/<html\b[^>]*?\blang="([^"]+)"/)?.[1],{cn:'zh-Hans',tc:'zh-Hant'}[locale]||locale,step);
            assert.ok(html.match(/<title>([^<]+)/)?.[1].includes(name),step+' market item');
            assert.ok(!html.includes('__ULTROS_BOOTSTRAP__'),step+' hydration');
        }
    }
    console.log('Locale link, saved cookie and browser language precedence passed in all seven locales');
    const adPage = await server('/item/5057');
    assert.match(adPage,/adsbygoogle\.js/);
    for (const placement of ['item_mid','item_bottom','desktop_rail','laptop_anchor']) {
        assert.ok(adPage.includes('data-placement="' + placement + '"'),placement);
    }
    const hidden = await server('/item/5057',{cookie:'HIDE_ADS=true'});
    assert.doesNotMatch(hidden,/adsbygoogle\.js|<ins [^>]*adsbygoogle/);
    const browser = await puppeteer.launch({
        timeout:90000,
        headless:true, executablePath:process.env.PUPPETEER_EXECUTABLE_PATH || undefined,
        args:['--disable-background-networking','--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost, EXCLUDE 127.0.0.1']
    });
    try {
        const tab = await browser.newPage();
        const errors = [], resources = [];
        await tab.evaluateOnNewDocument(() => {
            // Read the server's own pages, links and pager here, as Data Saver
            // and no-script visitors do. topcoat-board.cjs covers the live table.
            Object.defineProperty(navigator, 'connection', {value:{saveData:true}, configurable:true});
            window.addEventListener('ultros:hydrated', () => { window.finishedHydration = true; });
        });
        tab.on('pageerror', e=>errors.push(e.message));
        await tab.setRequestInterception(true);
        tab.on('request',request=>{
            const url = new URL(request.url());
            if (['data:','blob:'].includes(url.protocol)) return request.continue();
            if (url.origin !== base.origin) return request.respond({
                status:200, headers:{'access-control-allow-origin':'*'}, contentType:'application/javascript',body:''
            });
            resources.push(url.pathname);
            return request.continue();
        });
        await tab.setCookie(...[['TOPCOAT','1'],['theme_mode','dark'],['theme_palette','ishgard'],['HIDE_ADS','true']].map(([name,value])=>({url:base.href,name,value})));
        const visit = async (path,shot) => {
            const response = await tab.goto(new URL(path,base).href,{waitUntil:'domcontentloaded',timeout:60000});
            assert.equal(response.status(),200,path);
            await tab.waitForSelector('#tc-page',{timeout:5000});
            await tab.evaluate(()=>document.fonts.ready);
            const facts = await tab.evaluate(()=>({
                theme: document.documentElement.dataset.theme,
                palette: document.documentElement.dataset.palette,
                css: getComputedStyle(document.documentElement).getPropertyValue('--brand-ring').trim(),
                tools: getComputedStyle(document.querySelector('.tc-tools')).display,
                width: document.documentElement.scrollWidth,
                client: document.documentElement.clientWidth,
                buttons: document.querySelectorAll('.side-nav-sections a').length
            }));
            assert.equal(facts.theme,'dark');
            assert.equal(facts.palette,'ishgard');
            assert.ok(facts.css,'The theme tokens must load');
            assert.ok(await tab.$('link[rel=stylesheet][href*="/static/workspace-foundation.css"]'));
            assert.equal(await tab.$('link[href$="/ultros.css"]'),null,'Server pages use the smaller workspace shell');
            assert.equal(facts.tools,'flex','The beta stylesheet must load');
            assert.ok(facts.width <= facts.client + 1, path + ' ' + JSON.stringify(facts));
            assert.ok(facts.buttons >= 9,'Missing sidebar tools');
            for (const button of await tab.$$('#tc-page a.tc-button')) {
                const colors=await button.evaluate(node=>{
                    const style=getComputedStyle(node);
                    return [style.color,style.backgroundColor];
                });
                assert.notEqual(colors[0],colors[1]);
                assert.notEqual(colors[1],'rgba(0, 0, 0, 0)','Invisible primary action');
            }
            if (shot) await tab.screenshot({path:join(artifacts,shot+'.png')});
        };
        await require('./topcoat-preferences.cjs')(browser,base,world);
        if (process.env.TEST_COOKIE === '1') {
            await require('./topcoat-labs.cjs')(browser,base,artifacts);
        }
        await require('./topcoat-market-choice.cjs')(browser,base,world,artifacts);
        await require('./topcoat-gear.cjs')(browser,base,world,artifacts);
        await require('./topcoat-planner.cjs')(browser,base,world,artifacts);
        await require('./topcoat-reference.cjs')(browser,base,artifacts);
        if(process.env.TEST_PRICING==='1'){
            await require('./topcoat-inventory.cjs')(browser,base,world,artifacts);
            await require('./topcoat-basket-stock.cjs')(browser,base,world);
        }
        await require('./topcoat-alerts.cjs')(browser,base,world,artifacts);
        await visit(encoded);
        await require('./topcoat-site-icons.cjs')(tab);
        const editor=await tab.$eval('.tc-tools',el=>!!el.dataset.device);
        if(process.env.TEST_DEVICE==='1')assert.ok(editor,'Missing device-list assets');
        if(editor)await require('./topcoat-device.cjs')(browser,base,world,artifacts);
        assert.equal(await tab.$eval('#tc-find', input=>input.value),text);
        assert.equal(await tab.$eval('#tc-page h1', heading=>heading.textContent),text);
        assert.equal(await tab.$('#tc-page h1 strong'),null);
        await tab.setViewport({width:1440,height:950});
        // The page must remain useful before optional history finishes. Check
        // the stream order rather than relying on a particular network delay.
        const slowHistory = await server('/item/' + world + '/5057?period=7');
        const bookStart = slowHistory.indexOf('id="listings"');
        assert.ok(bookStart > slowHistory.indexOf('class="tc-stats"') && bookStart > 0);
        assert.ok(slowHistory.indexOf('id="market-history"') > bookStart);
        assert.match(slowHistory.slice(0,bookStart),/<script type="module" src="\/static\/workspace\.js/);
        assert.match(slowHistory.slice(0,bookStart),/tc-chart-loading/);
        const sprite = await fetch(new URL('/static/workspace-icons.svg',base));
        assert.ok(sprite.ok);
        assert.match(sprite.headers.get('cache-control'),/public/);
        assert.match(sprite.headers.get('content-type'),/image\/svg\+xml/);
        const symbols = await sprite.text();
        assert.ok(symbols.includes('<g id="'));
        assert.doesNotMatch(symbols, /<script|onload=/i);
        await visit('/items?q=Iron+Ingot&world='+world+'&sort=grid:price&dir=asc', 'filtered-items');
        await tab.waitForFunction(()=>document.querySelector('.side-nav svg use')?.getBBox().width > 0);
        assert.equal(await tab.$eval('#tc-filters input[name=q]',i=>i.value),'Iron Ingot');
        assert.equal(await tab.$eval('#tc-filters select[name=world]',i=>i.value),world);
        assert.ok(await tab.$('#tc-explorer a[href="/item/'+world+'/5057"]'));
        // Read existing advanced filters without ever rewriting their storage.
        const oldFilters = JSON.stringify([{name:'Old <view>',query:'?world=Faerie&lang=ja&cols=name%2Cnq&dir=desc'}]);
        await tab.evaluate(raw=>localStorage.setItem('ultros.grid.item-explorer-grid.views',raw),oldFilters);
        assert.ok(!resources.includes('/static/workspace-views.js'));
        await tab.waitForSelector('#tc-explorer .tc-view-button[aria-haspopup=dialog]',{visible:true});
        await tab.waitForSelector('#tc-explorer .tc-view-button[aria-haspopup=dialog]',{visible:true});
        await tab.click('#tc-explorer .tc-view-button[aria-haspopup=dialog]');
        await tab.waitForSelector('#tc-views[open]');
        assert.equal(await tab.$('#tc-views view'),null);
        const advanced = new URL(await tab.$eval('#tc-views a.tc-view-row',a=>a.href));
        assert.equal(advanced.searchParams.get('full'),'1');
        assert.equal(advanced.searchParams.get('world'),world);
        assert.equal(advanced.searchParams.get('cols'),'name,nq');
        assert.equal(advanced.searchParams.get('lang'),null);
        await tab.type('#tc-views input','My <items>');
        await tab.keyboard.press('Enter');
        const saved = '#tc-views .tc-view-row a';
        await tab.waitForSelector(saved);
        assert.equal(await tab.$eval(saved,a=>a.textContent),'My <items>');
        assert.equal(await tab.$('#tc-views items'),null);
        await tab.type('#tc-views input','My <items>');
        await tab.keyboard.press('Enter');
        assert.match(await tab.$eval('#tc-views [role=status]',n=>n.textContent),/already in use/);
        await followPage(tab,saved);
        assert.equal(new URL(tab.url()).searchParams.get('q'),'Iron Ingot');
        assert.equal(await tab.$eval('#tc-explorer select[name=world]',el=>el.value),world);
        await tab.waitForSelector('#tc-explorer .tc-view-button[aria-haspopup=dialog]',{visible:true});
        await tab.waitForSelector('#tc-explorer .tc-view-button[aria-haspopup=dialog]',{visible:true});
        await tab.click('#tc-explorer .tc-view-button[aria-haspopup=dialog]');
        await tab.waitForSelector(saved);
        await tab.click('#tc-views .tc-view-row button');
        assert.equal(await tab.$(saved),null);
        assert.equal(await tab.evaluate(()=>localStorage.getItem('ultros.grid.item-explorer-grid.views')),oldFilters);
        await tab.keyboard.press('Escape');
        await tab.waitForSelector('#tc-views',{hidden:true});
        assert.ok(!resources.includes('/static/workspace-analysis.js'));
        const reversed = await tab.$eval('#tc-explorer [aria-sort=ascending] a',a=>a.href);
        const params = new URL(reversed).searchParams;
        assert.equal(params.get('dir'),'desc');
        assert.equal(params.get('q'),'Iron Ingot');
        assert.equal(params.get('world'),world);
        await tab.focus('#tc-filters input[name=q]');
        // The world picker sits between the search box and the item type.
        await tab.keyboard.press('Tab');
        assert.ok(await tab.evaluate(()=>document.activeElement.matches('#tc-filters .tc-place')));
        await tab.keyboard.press('Tab');
        assert.equal(await tab.evaluate(()=>document.activeElement.name),'category');
        await openPanel(tab);
        await tab.click('#tc-filters input[name=listed]');
        await tab.type('#tc-filters input[name=max-price]', '1');
        await followPage(tab,applyPanel);
        assert.ok(await tab.$eval('#tc-filters input[name=listed]',node=>node.checked));
        assert.equal(await tab.$eval('#tc-filters input[name=max-price]',node=>node.value),'1');
        assert.ok(await tab.evaluate(()=>{
            const rows = [...document.querySelectorAll('#tc-explorer tbody tr')];
            if (!rows.length) return document.querySelector('#tc-explorer .tc-note')?.textContent.includes('No matching items');
            return rows.every(row=>[...row.querySelectorAll('[data-column=NQ],[data-column=HQ]')].some(cell=>cell.textContent==='1'));
        }));
        await require('./topcoat-explorer.cjs')(tab,visit,world);
        // Explorer opens the list picker on purpose. Later steps must not.
        for (let n; (n = resources.findIndex(p => p.endsWith('/workspace-picker.js'))) >= 0;) resources.splice(n, 1);
        await require('./topcoat-home.cjs')(tab,visit,world);
        await visit('/flip-finder/'+world+'?max-roi=725.5&vel=0.25&sold=Week&sales=2');
        assert.deepEqual(await tab.$eval('#tc-analysis form',form=>Object.fromEntries(new FormData(form))),{
            world,q:'',profit:'',sales:'2',vel:'0.25','max-roi':'725.5',sold:'Week',
            'max-cost':'',quality:'',rank:'profit',dir:'',
        });
        await visit('/recipe-analyzer/'+world+'?buy=region&job=BSM&rank=price&hq=1&subcrafts=1');
        assert.deepEqual(await tab.$$eval('#tc-filters select',selects=>selects.map(s=>[
            s.name,s.value,new Set([...s.options].map(o=>o.value)).size===s.options.length
        ])),[['world',world,true],['job','BSM',true],['buy','region',true],['rank','price',true],['dir','',true],
            ['cost-basis','listing-min',true],['revenue','listing-min',true],['sell-scope','world',true],['window','7',true],
            ['hq','1',true],['subcrafts','1',true],['crystals','0',true]]);
        const advancedRecipe = new URL(await tab.$eval('.tc-tools .tc-mode',a=>a.href));
        assert.equal(await tab.$eval('#tc-add-rule select[name=field]',n=>n.value),'item');
        assert.equal(await tab.$eval('#tc-add-rule select[name=op]',n=>n.value),'contains');
        assert.equal(advancedRecipe.searchParams.get('buy-scope'),'region');
        assert.equal(advancedRecipe.searchParams.get('require-hq'),'true');
        assert.equal(advancedRecipe.searchParams.get('subcrafts'),'true');
        for (const days of [7,30,90]) {
            await visit('/trends/'+world+'?window='+days);
            assert.equal(await tab.$eval('select[name=window]',s=>s.value),String(days));
            const facts = await tab.$eval('#tc-results',results=>({
                prices:[...results.querySelectorAll('td[data-column=VWAP]')].map(e=>Number(e.textContent.replaceAll(',',''))),
                message:results.querySelector('.tc-note')?.textContent,
                charts:[...results.querySelectorAll('svg.tc-trace')].map(el=>[
                    el.getAttribute('aria-label'),el.getAttribute('viewBox'),el.querySelector('path')?.getAttribute('d')
                ]),
            }));
            if (facts.prices.length) {
                assert.ok(facts.prices.every(n=>n>0),'Missing window prices appeared as zero');
            } else {
                assert.match(facts.message || '',/No priced sales|couldn’t calculate/);
            }
            for (const [label,box,path] of facts.charts) {
                assert.match(label,/Hourly VWAP.*of 24 hours/);
                assert.equal(box,'0 0 96 24');
                assert.match(path,/^M[0-9MLh ]+$/);
            }
        }
        await visit('/scrip-sources/'+world+'?scrip=PurpleCrafters&job=BSM');
        assert.equal(await tab.$eval('#tc-analysis select[name=scrip]',s=>s.value),'PurpleCrafters');
        assert.ok(!resources.includes('/static/workspace-board.js'), 'Data Saver should skip the full ranking module');
        assert.ok(!resources.includes('/market-beta/scrip-sources/board'), 'Data Saver should skip the full ranking');
        assert.equal(await tab.$('#tc-results[data-board]'),null);
        const detailed = new URL(await tab.$eval('.tc-tools .tc-mode',a=>a.href));
        assert.equal(detailed.searchParams.get('full'),'1');
        assert.equal(detailed.searchParams.get('job'),'Blacksmith');
        assert.equal(detailed.searchParams.get('scrip'),'PurpleCrafters');
        const selection = await tab.$('.tc-export-all');
        if (selection) {
            const url = new URL(await selection.evaluate(a=>a.href));
            assert.equal(url.pathname,'/market-beta/scrip-sources/export.csv');
            assert.deepEqual(Object.fromEntries(url.searchParams),{world,scrip:'PurpleCrafters',job:'BSM'});
        }
        assert.ok(await tab.$$eval('#tc-trades tbody tr',rows=>rows.every(row=>
            row.cells[1].textContent === 'BSM' && row.querySelector('small').textContent === 'Purple crafters')));
        await tab.select('#tc-analysis select[name=rank]','cost');
        await tab.select('#tc-analysis select[name=prices]','listings');
        await tab.select('#tc-analysis select[name=crystals]','1');
        await openPanel(tab);
        await followPage(tab,applyPanel);
        for (const [key,value] of Object.entries({rank:'cost',prices:'listings',crystals:'1',job:'BSM'})) {
            assert.equal(new URL(tab.url()).searchParams.get(key),value);
            assert.equal(await tab.$eval('#tc-analysis select[name='+key+']',s=>s.value),value);
        }
        assert.equal(new URL(await tab.$eval('.tc-tools .tc-mode',a=>a.href)).searchParams.get('sort'),'cost');
        const costs = await tab.$$eval('#tc-trades tbody tr',rows=>rows.map(row=>({
            note:row.dataset.note,cost:Number(row.cells[2].textContent.replaceAll(',',''))
        })));
        for (const [index,row] of costs.entries()) {
            assert.match(row.note,/Market only · includes crystals · excludes subcrafts/);
            assert.ok(row.cost > 0 && (!index || row.cost >= costs[index-1].cost));
        }
        // Gathered collectables use only the game pack. This works even
        // without any market data in the development database.
        await visit('/scrip-sources/'+world+'?scrip=PurpleGatherers&job=BSM&rank=amount');
        await Promise.all([
            tab.waitForNavigation({waitUntil:'domcontentloaded'}),
            tab.click('#tc-results .tc-note a'),
        ]);
        const payouts = await tab.$$eval('#tc-trades tbody tr',rows=>rows.map(row=>
            [...row.cells].slice(1,5).map(c=>c.textContent)));
        assert.ok(payouts.length>0);
        for (const [index,[source,cost,amount,rate]] of payouts.entries()) {
            assert.equal(source,'Gathered');
            assert.equal(cost,'—');
            assert.equal(rate,'—');
            assert.ok(Number(amount)>0 && (!index || Number(amount)<=Number(payouts[index-1][2])));
        }
        const payoutLink=new URL(await tab.$eval('.tc-export-all',a=>a.href));
        assert.deepEqual(Object.fromEntries(payoutLink.searchParams),{world,scrip:'PurpleGatherers',rank:'amount'});
        await exerciseLayout(tab,visit,world);
        await require('./topcoat-signals.cjs')(tab,visit,world);
        await require('./topcoat-search.cjs')(tab,visit,world);
        await require('./topcoat-grid.cjs')(tab,visit,world);
        if (process.env.TEST_PRICING==='1') await require('./topcoat-board.cjs')(browser,base,world,artifacts);
        await require('./topcoat-density.cjs').layouts(browser,base,world,artifacts);
        await require('./topcoat-market-columns.cjs')(tab,visit,world);
        await require('./topcoat-widths.cjs')(tab,visit,world);
        await require('./topcoat-saved-views.cjs')(tab,visit,world);
        await require('./topcoat-presets.cjs')(tab,visit,world,artifacts);
        await require('./topcoat-defaults.cjs')(browser,base,world,artifacts);
        await require('./topcoat-search-rank.cjs')(tab,visit,world);
        await require('./topcoat-price-signals.cjs')(tab,visit,world);
        await require('./topcoat-flips.cjs').exerciseStrategy(tab,visit,world);
        await require('./topcoat-map.cjs')(tab,visit,world);
        await require('./topcoat-sources.cjs')(tab,visit,world);
        await require('./topcoat-exchange.cjs')(tab,visit,world);
        await visit('/item/'+world+'/5057');
        assert.ok(!resources.some(p=>/workspace-(lists|picker)\.js$/.test(p)), 'Anonymous browsing should not load list editors');
        assert.ok(!resources.some(p=>p.endsWith('/workspace-history.js')), 'Local history should load on demand');
        const offer = await tab.$('#listings a[href^="/retainers/listings/"]');
        if (offer) {
            const [href,name]=await offer.evaluate(a=>[a.pathname,a.textContent]);
            await visit(href,'retainer');
            assert.equal(await tab.$eval('#tc-page h1',el=>el.textContent),name);
            assert.ok(await tab.$('meta[name="robots"][content="noindex"]'));
            assert.equal(await tab.$('[data-listing-source=in-game]'),null);
            assert.ok(await tab.$('[data-listing-source=universalis]'));
        }
        await tab.evaluate(()=>{
            localStorage.setItem('recently_viewed',JSON.stringify([5057,...Array.from({length:25},(_,i)=>i+1)]));
            localStorage.setItem('ultros.test.unrelated','keep');
        });
        await visit('/history');
        await tab.waitForFunction(()=>document.querySelector('#tc-history-items li a')?.textContent==='Iron Ingot');
        assert.equal((await tab.$$('#tc-history-items li')).length,24);
        assert.ok(await tab.$('meta[name="robots"][content="noindex"]'));
        await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click('#tc-history nav a')]);
        await tab.waitForSelector('#tc-history-items li');
        assert.equal((await tab.$$('#tc-history-items li')).length,2);
        await tab.click('#tc-history-clear');
        await tab.click('#tc-history-cancel');
        assert.equal(await tab.evaluate(()=>JSON.parse(localStorage.recently_viewed).length),26);
        const other = await browser.newPage();
        try {
            await other.goto(new URL('/static/workspace.css',base).href);
            await other.evaluate(()=>localStorage.setItem('recently_viewed','[5057]'));
            // A background tab may never run requestAnimationFrame. Observe
            // the storage-driven DOM change without waiting for a paint.
            await tab.waitForFunction(()=>document.querySelectorAll('#tc-history-items li').length===1,
                {polling:'mutation'});
        } finally { await other.close(); }
        await tab.bringToFront();
        await tab.click('#tc-history-clear');
        await tab.click('#tc-history-clear');
        assert.deepEqual(await tab.evaluate(()=>[localStorage.recently_viewed, localStorage.getItem('ultros.test.unrelated')]),['[]','keep']);
        assert.equal((await tab.$$('#tc-history-items li')).length,0);
        await visit('/item/North-America/5057?view=basket&quality=nq&need=35#bulk-basket','bulk-basket');
        if (await tab.$('.tc-basket-stacks')) {
            assert.ok(await tab.$$eval('.tc-basket-stacks [data-column=Quality]',cells=>cells.every(el=>el.textContent==='NQ')));
            assert.ok(await tab.$$eval('.tc-basket-stacks tbody tr',rows=>rows.every(row=>{
                const n=label=>Number(row.querySelector('[data-column="'+label+'"]').textContent.replaceAll(',',''));
                return n('Stack total')===n('Unit price')*n('Units');
            })));
            const otherWorld = '.tc-basket-plans a[aria-current=false]';
            if (await tab.$(otherWorld)) {
                await followPage(tab, otherWorld);
                assert.ok(new URL(tab.url()).searchParams.get('pick'));
                assert.equal(await tab.$eval('.tc-basket-form [name=need]',input=>input.value),'35');
            }
        }
        await tab.deleteCookie({url:base.href,name:'HIDE_ADS'});
        await require('./topcoat-ads.cjs')(tab,visit,world);
        await visit('/item/'+world+'/5057');
        await tab.waitForSelector('#ultros-adsbygoogle-loader');
        await tab.waitForFunction(()=>window.adsbygoogle?.length > 0);
        await tab.$eval('[data-placement=item_mid] ins',node=>{node.dataset.adStatus='unfilled';});
        await tab.waitForSelector('[data-placement=item_mid].hidden');
        await tab.waitForSelector('#tc-runtime');
        const slots = await tab.evaluateHandle(()=>[...document.querySelectorAll('[data-placement] ins')]);
        const [doc] = await Promise.all([
            tab.waitForNavigation({waitUntil:'domcontentloaded'}), tab.click('#history a[href*="view=sales"]')
        ]);
        assert.equal(doc,null);
        assert.ok(await slots.evaluate(nodes=>nodes.length>=2 && nodes.every(node=>node.isConnected)));
        assert.equal(await tab.evaluate(()=>performance.getEntriesByType('resource')
            .filter(r=>r.name.includes('adsbygoogle.js') && r.initiatorType==='script').length<=1),true);
        assert.ok(await tab.$('[data-placement=item_mid].hidden'),'An unfilled ad must stay dismissed');
        await slots.dispose();
        await tab.click('.app-bottom-anchor-dismiss');
        await tab.waitForSelector('.app-bottom-anchor-ad',{hidden:true});
        await tab.reload({waitUntil:'domcontentloaded'});
        await tab.waitForFunction(()=>!document.querySelector('.app-bottom-anchor-ad'));
        await tab.setCookie({url:base.href,name:'HIDE_ADS',value:'true'});
        await tab.setViewport({width:1440,height:900});
        await require('./topcoat-worlds.cjs')(tab,visit,world);
        await require('./topcoat-prefetch.cjs')(tab,visit,world);
        await require('./topcoat-navigation.cjs')(tab,visit,world);
        await require('./topcoat-live.cjs')(tab,visit,world);
        await require('./topcoat-item.cjs')(tab,visit,true);
        for (const width of [1440,320]) {
            await tab.setViewport({width,height:840,isMobile:width<600,hasTouch:width<600});
            await visit('/item/'+world+'/5057?quality=nq#market-history');
            await compareHistory(tab,world,true);
            await require('./topcoat-chart.cjs')(tab,visit,world,true);
            await require('./topcoat-comparison.cjs')(tab,visit,world,true);
        }
        for (const width of [1440,390,1920]) {
            await tab.setViewport({width,height:950});
            await visit('/', 'overview-'+width);
            await visit('/items?search=Iron+Ingot','search-'+width);
            await visit('/items','explorer-'+width);
            if (width < 600) {
                assert.ok(await tab.$eval('#tc-explorer tbody',el=>el.getBoundingClientRect().top < window.innerHeight * 0.55));
                assert.ok(await tab.$eval('#tc-explorer .tc-scroll',el=>el.scrollWidth<=el.clientWidth+1));
                assert.ok(await tab.$eval('#tc-filters input[name=q]',el=>el.getBoundingClientRect().width>0));
            }
            await visit('/item/' + world + '/5057','item-'+width);
            assert.equal(await tab.$('.tc-stats div:nth-last-child(2) .tc-gil'),null,'Stock is not money');
            if (await tab.$('#listings td.tc-price')) {
                assert.ok(await tab.$eval('#listings td.tc-price', el=>getComputedStyle(el,'::after').backgroundImage.includes('gil.webp')));
                // Phones fold the chart, so an offer comes first. On a desktop the
                // plot has today's listings, and has to fit with the price summary.
                if (width < 600) assert.ok(await tab.$eval('#listings tbody tr',row=>row.getBoundingClientRect().bottom<=innerHeight-60),
                    'At least the first complete offer fits above the bottom navigation');
                else assert.ok(await tab.$eval('.tc-plot',plot=>plot.getBoundingClientRect().bottom<=innerHeight),
                    'The whole plot should fit the first screen at '+width+'px');
            }
            assert.equal(await tab.$$eval('[data-item-section-nav]',nodes=>nodes.length),1);
            await tab.evaluate(()=>{
                Object.defineProperty(navigator,'clipboard',{value:{writeText:text=>{window.copiedItem=text;}}});
            });
            await tab.click('.tc-item-heading .tc-copy');
            assert.equal(await tab.evaluate(()=>window.copiedItem),await tab.$eval('#overview h1',n=>n.textContent));
            const fold='#tc-chart-fold';
            const chartToggle=fold+' > summary';
            if (await tab.$eval(chartToggle,el=>el.getClientRects().length>0)) {
                assert.equal(await tab.$eval(fold,n=>n.open),false);
                assert.ok(await tab.$eval(fold,n=>n.getBoundingClientRect().height<100));
                await tab.focus(chartToggle);
                await tab.keyboard.press('Enter');
                assert.ok(await tab.$eval(fold,n=>n.open));
            }
            assert.ok(await tab.$eval(fold,n=>n.getBoundingClientRect().height>100));
            if (await tab.$('.tc-plot')) {
                await tab.waitForSelector('.tc-plot[role=slider]');
                await tab.$eval('.tc-plot', svg=>svg.focus());
                await tab.keyboard.press('Home');
                assert.equal(await tab.$eval('.tc-plot',n=>n.getAttribute('aria-valuenow')), '1');
                await tab.keyboard.press('ArrowRight');
                assert.equal(await tab.$eval('.tc-plot',n=>n.getAttribute('aria-valuenow')), '2');
                assert.equal(await tab.$eval('#tc-point',n=>n.textContent),
                    await tab.$eval('.tc-chart-table li:nth-child(2)',n=>n.textContent));
                assert.ok(await tab.$eval('.tc-plot',plot=>{
                    const frame=plot.viewBox.baseVal;
                    // A price beyond the scale has no dot, never one outside the drawing.
                    return [...plot.querySelectorAll('circle.tc-focus[visibility=visible]')].every(dot=>{
                        const [x,y]=['cx','cy'].map(key=>dot[key].baseVal.value);
                        return x>0 && x<frame.width && y>0 && y<frame.height;
                    });
                }));
            }
            if (width < 600) {
                for (const view of ['listings','sales','depth']) {
                    if (view !== 'listings') await visit('/item/'+world+'/5057?view='+view+'#listings');
                    if (!await tab.$('#listings table')) continue;
                    assert.ok(await tab.$eval('#listings .tc-scroll',e=>e.scrollWidth <= e.clientWidth + 1),
                        view+' must fit the phone viewport');
                    if (view === 'listings') {
                        const sort = '#listings th a[href*="order=total"]';
                        await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click(sort)]);
                        assert.equal(await tab.$eval(sort,a=>a.getAttribute('aria-current')),'true');
                    }
                }
            }
            const verdictPath = '/item/'+world+'/5057?view=verdicts&quality=hq#item-verdicts';
            await visit(verdictPath,'verdicts-'+width);
            assert.match(await tab.$eval('#tc-verdict-heading',el=>el.textContent),/HQ/);
            assert.match(await tab.$eval('#tc-sell h3',el=>el.textContent),new RegExp(world));
            assert.ok(await tab.$('#tc-craft'));
            const floor = await tab.$eval('.tc-stats div:nth-child(2) dd',el=>el.textContent);
            if (floor !== '—') {
                assert.equal(await tab.$eval('#tc-sell dd',el=>el.textContent),floor);
                const quick = await tab.$eval('#tc-sell dd.tc-price',el=>Number(el.textContent.replaceAll(',','')));
                assert.equal(quick,Math.max(1,Number(floor.replaceAll(',',''))-1));
            }
            assert.ok(await tab.$('#item-verdicts a[href*="full=1"]'));
            await visit('/item/' + world + '/5057?view=sources#sources','sources-'+width);
            assert.ok(await tab.$('#tc-vendors a[href^="/npc/"]'));
            assert.ok(await tab.$('#tc-uses .tc-source-grid a[href*="?market='+world+'"]'));
            assert.ok(await tab.$('#related .tc-source-grid a[href^="/item/'+world+'/"]'));
            if (width === 1440) {
                const uses = '#tc-uses .tc-source-grid a';
                const first = await tab.$eval(uses,el=>el.href);
                await followPage(tab,'#tc-uses .tc-pager a');
                assert.equal(new URL(tab.url()).searchParams.get('uses-page'),'2');
                assert.notEqual(await tab.$eval(uses,el=>el.href),first);
            }
            const comparison = await tab.$eval('#listings a[href*="view=worlds"]',a=>a.href);
            await visit(comparison,'worlds-'+width);
            assert.equal(await tab.$eval('#listings [aria-current=true]',a=>a.textContent),'Compare worlds');
            if (await tab.$('.tc-stock')) {
                assert.ok(await tab.$$eval('.tc-stock',bars=>bars.every(b=>b.value > 0 && b.value <= b.max)));
            }
            if (width < 600 && await tab.$('#listings table')) {
                assert.ok(await tab.$eval('#listings .tc-scroll',el=>el.scrollWidth <= el.clientWidth+1));
            }
            await tab.type('.tc-stack-search input[name=need]', '10');
            await followPage(tab,'.tc-stack-search button');
            assert.equal(await tab.$eval('.tc-stack-search input[name=need]',el=>el.value),'10');
            assert.ok(await tab.$$eval('#listings td .tc-price',nodes=>{
                const costs=nodes.map(el=>Number(el.textContent.replaceAll(',','')));
                return nodes.every((el,i)=>Number(el.nextSibling.textContent.match(/\d+/)?.[0])>=10 && (!i || costs[i]>=costs[i-1]));
            }));
            await visit('/recipe-analyzer','analysis-'+width);
            // A bare address would bring back the columns of an earlier step.
            await visit('/scrip-sources/' + world + '?page=1','scrips-'+width);
            const rank = '#tc-analysis select[name=rank]';
            const visible = el=>el.checkVisibility();
            await tab.waitForSelector('#tc-filters[data-live]');
            assert.equal(await tab.$eval(rank,visible),false);
            await tab.focus('#tc-limits > summary');
            await tab.keyboard.press('Enter');
            assert.ok(await tab.$eval(rank,visible));
            assert.ok(await tab.$eval('#tc-limits .tc-panel-body',body=>{
                const {left,right}=body.getBoundingClientRect();
                return left>=0 && right<=innerWidth+1;
            }),'The Filters panel should fit at '+width+'px');
            await tab.keyboard.press('Escape');
            assert.equal(await tab.$eval(rank,visible),false);
            assert.ok(await tab.$eval('#tc-limits > summary',n=>n===document.activeElement));
            if (await tab.$('#tc-trades')) {
                assert.ok(await tab.$eval('#tc-trades tbody',body=>body.getBoundingClientRect().top<window.innerHeight*.6));
            }
            if (await tab.$('#tc-trades tbody tr')) {
                const download = await tab.$eval('.tc-export-all',a=>a.href);
                assert.equal(new URL(download).searchParams.has('page'),false);
                const response = await fetch(download,{headers:{cookie:'TOPCOAT=1'}});
                assert.equal(response.status,200);
                assert.match(response.headers.get('cache-control') || '',/private.*no-store/);
                assert.match(response.headers.get('content-type') || '',/^text\/csv/);
                assert.match(response.headers.get('content-disposition') || '',/attachment.*ultros-scrip-sources\.csv/);
                const lines=(await response.text()).trimEnd().split('\r\n');
                assert.match(lines.shift(),/^Item,Context,.*Gil\/scrip,Details,Market URL$/);
                assert.equal(lines.length,await tab.$eval('#tc-results h2',h=>parseInt(h.textContent.replaceAll(',',''))));
                assert.ok(lines[0].endsWith(await tab.$eval('#tc-trades tbody a',a=>a.pathname)));
                if (width < 600) {
                    assert.ok(await tab.$eval('#tc-trades',el=>el.closest('.tc-scroll').scrollWidth<=el.closest('.tc-scroll').clientWidth+1));
                    assert.ok(await tab.$eval('#tc-analysis a[aria-current=true]',node=>{
                        const box=node.getBoundingClientRect();
                        const strip=node.parentElement.getBoundingClientRect();
                        return box.left>=strip.left-1 && box.right<=strip.right+1;
                    }),'Selected analyzer should be visible');
                }
                await tab.waitForSelector('#tc-trades tbody tr[tabindex]');
                // Intercept only the download click, then read the actual Blob.
                const csv = await tab.evaluate(async()=>{
                    let file;
                    const onClick = function(){
                        file = {name:this.download,url:this.href};
                    };
                    const click = HTMLAnchorElement.prototype.click;
                    HTMLAnchorElement.prototype.click = onClick;
                    try { document.querySelector('.tc-export').click(); }
                    finally { HTMLAnchorElement.prototype.click = click; }
                    const text = await (await fetch(file.url)).text();
                    return {
                        name:file.name,header:text.split('\r\n')[0],
                        lines:text.trimEnd().split('\r\n').length,rows:document.querySelectorAll('#tc-trades tbody tr').length,
                        description:text.includes(document.querySelector('#tc-trades tbody tr').dataset.note.replaceAll('"','""'))
                    };
                });
                assert.equal(csv.name,'scrip-sources-page-1.csv');
                assert.match(csv.header,/^"Item","Context".*"Gil\/scrip","Details","Market URL"$/);
                assert.equal(csv.lines,csv.rows+1);
                assert.ok(csv.description);
                await tab.focus('#tc-trades tbody tr');
                await tab.keyboard.press('Enter');
                await tab.waitForSelector('#tc-inspect:not([hidden])');
                await tab.keyboard.press('ArrowDown');
                await tab.keyboard.press('Escape');
                await tab.waitForSelector('#tc-inspect[hidden]');
            }
            await visit('/npc/1000216');
            const map = '#tc-locations .tc-map';
            assert.match(await tab.$eval(map+' summary',node=>node.textContent),/Old Gridania/);
            await tab.click(map+' summary');
            await tab.waitForFunction(selector=>document.querySelector(selector)?.naturalWidth > 0,
                {timeout:5000},map+' img');
            assert.ok(await tab.$eval(map+' .tc-pin',pin=>{
                const box=pin.parentElement.getBoundingClientRect();
                const marker=pin.getBoundingClientRect();
                return box.width > 0 && box.right <= window.innerWidth + 1 &&
                    marker.left >= box.left && marker.right <= box.right &&
                    marker.top >= box.top && marker.bottom <= box.bottom;
            }));
            await visit('/list','lists-'+width);
            if (width < 600) {
                await tab.click('.mobile-bar button');
                await tab.waitForSelector('.tc-nav-dialog[open]');
                assert.equal(await tab.$eval('.mobile-bar button',el=>el.getAttribute('aria-expanded')),'true');
                await tab.keyboard.press('Escape');
                await tab.waitForSelector('.mobile-bar button[aria-expanded=false]');
                assert.ok(await tab.$('.tc-nav-dialog:not([open])'));
            }
        }
        await tab.click('.tc-dock summary');
        await tab.waitForSelector('#tc-lists > *');
        await tab.keyboard.press('Escape');
        await tab.click('.tc-world');
        await tab.waitForSelector('#tc-world-form:not([hidden])');
        await tab.select('#tc-world-form select[name=home]',world);
        await tab.select('#tc-world-form select[name=zone]',world);
        await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click('#tc-world-form button')]);
        assert.equal(await tab.$eval('.tc-world',node=>node.textContent),world);
        await visit('/item/5057');
        assert.equal(await tab.$eval('#overview',node=>node.dataset.scope),world);
        await visit('/recipe-analyzer');
        assert.equal(await tab.$eval('#tc-analysis select[name=world]',node=>node.value),world);
        await tab.click('#tc-appearance summary');
        await tab.select('#tc-theme-mode','light');
        await tab.select('#tc-theme-palette','limsa');
        await tab.reload({waitUntil:'domcontentloaded'});
        assert.equal(await tab.$eval('html',node=>node.dataset.theme),'light');
        assert.equal(await tab.$eval('html',node=>node.dataset.palette),'limsa');
        await tab.click('#tc-appearance summary');
        await tab.select('#tc-theme-mode','dark');
        await tab.select('#tc-theme-palette','ishgard');
        await tab.keyboard.press('Escape');
        await tab.keyboard.press('/');
        await tab.type('#tc-find','Iron Ingot');
        await tab.waitForSelector('#tc-suggestions a[data-topcoat-link=intent]',{visible:true});
        await tab.keyboard.press('ArrowDown');
        await tab.keyboard.press('Enter');
        await tab.waitForFunction(()=>location.pathname.startsWith('/item/') && !!document.querySelector('#overview'));
        assert.match(tab.url(),/\/item\//);
        assert.ok(!resources.some(path=>/\.wasm$|\.rkyv$/.test(path)), 'Unexpected client load');
        const viewport = tab.viewport();
        await tab.setViewport({width:320,height:770});
        const applyVisible = () => {
            const button = document.querySelector('#tc-limits[open] .tc-panel-actions button');
            const rect = button.getBoundingClientRect();
            return button.contains(document.elementFromPoint(rect.x+rect.width/2,rect.y+rect.height/2));
        };
        await visit('/scrip-sources/'+world);
        await openPanel(tab);
        await tab.waitForFunction(applyVisible);
        await tab.setJavaScriptEnabled(false);
        await tab.goto(new URL('/scrip-sources/'+world,base).href);
        assert.ok(await tab.$eval('.mobile-bar',el=>!el.checkVisibility()));
        await tab.click('.tc-menu-jump');
        assert.ok(await tab.$eval('#tc-site-nav a[href^="/items"]',el=>el.checkVisibility()));
        await tab.click('.tc-menu-return');
        assert.ok(await tab.$eval('#tc-site-nav',el=>!el.checkVisibility()));
        await openPanel(tab);
        await tab.select('#tc-filters [name=scrip]','PurpleGatherers');
        await tab.select('#tc-filters [name=rank]','amount');
        assert.ok(await tab.evaluate(applyVisible),'Apply must not be under the phone navigation');
        await Promise.all([
            tab.waitForNavigation({waitUntil:'load'}),
            tab.click(applyPanel),
        ]);
        assert.equal(new URL(tab.url()).searchParams.get('scrip'),'PurpleGatherers');
        assert.equal(await tab.$eval('#tc-trades tbody td',cell=>cell.textContent),'Gathered');
        await noScriptLayout(tab);
        await require('./topcoat-search-rank.cjs')(tab,path=>tab.goto(new URL(path,base).href),world,true);
        await tab.setViewport({width:390,height:844,isMobile:true,hasTouch:true});
        await tab.goto(new URL('/item/'+world+'/5057',base).href);
        assert.equal(await tab.$eval('#tc-chart-fold',n=>n.open),false);
        await tab.click('#tc-chart-fold > summary');
        assert.ok(await tab.$eval('#market-history',n=>n.getBoundingClientRect().height>0));
        await tab.goto(new URL('/item/'+world+'/5057?quality=nq#market-history',base).href);
        assert.ok(await tab.$eval('#market-history',n=>n.getBoundingClientRect().height>0));
        await tab.setViewport(viewport);
        await tab.goto(new URL('/item/' + world + '/5057?view=depth',base).href);
        assert.ok(await tab.$('#overview'));
        assert.ok(await tab.$('#listings'));
        await tab.goto(new URL('/item/' + world + '/5057?period=7',base).href);
        assert.ok(await tab.evaluate(()=>document.querySelector('#market-history').getBoundingClientRect().top
            < document.querySelector('#listings').getBoundingClientRect().top),'Deferred chart must appear above the book without JS');
        await compareHistory(tab,world,false);
        await require('./topcoat-chart.cjs')(tab,visit,world,false);
        await require('./topcoat-comparison.cjs')(tab,visit,world,false);
        await verifyFlip(tab,visit,world);
        await filterBasket(tab,visit);
        await require('./topcoat-item.cjs')(tab,visit,false);
        await tab.setJavaScriptEnabled(true);
        if (process.env.TEST_AUTH === '1') {
            if (process.env.TEST_PLUGIN === '1') await require('./topcoat-plugin.cjs').connect(browser, base);
            await require('./topcoat-project.cjs')(browser,base,world,artifacts);
            await require('./topcoat-collaboration.cjs')(browser,base,world);
            await require('./topcoat-batch.cjs')(browser,base,world,artifacts);
            await require('./topcoat-import.cjs')(browser,base,world,artifacts);
            await require('./topcoat-directory.cjs')(browser,base,world,artifacts);
            if (editor) await require('./topcoat-copies.cjs')(browser,base,world);
            await require('./topcoat-access.cjs')(browser,base,artifacts);
            await tab.goto(new URL('/test/login?user_id=812741005137620000&username=TopcoatSmoke&redirect=/list',base).href);
            await tab.waitForSelector('#tc-page');
            assert.equal(await tab.$eval('.tc-tools',node=>node.dataset.viewer),'812741005137620000');
            await checkRetainers(tab,visit,base);
            await visit('/list');
            const status = await tab.evaluate(async()=> (await fetch('/api/v1/list?viewer=12345')).status);
            assert.equal(status,400);
            const listName='Topcoat smoke '+Date.now();
            await tab.waitForSelector('#tc-create-list input',{visible:true});
            await tab.type('#tc-create-list input',listName);
            await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click('#tc-create-list button')]);
            const id=await tab.evaluate(async name=>{
                const post=async (path,data)=>{
                    const response=await fetch('/api/v1/list/'+path,{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(data)});
                    if(!response.ok) throw new Error('Fixture failed at ' + path + ' (' + response.status + ')');
                };
                const {list}= (await (await fetch('/api/v1/list')).json()).find(row=>row.list.name===name);
                await post(list.id+'/add/item',{id:0,list_id:list.id,item_id:5057,hq:null,quantity:10,acquired:3,target_price:null});
                return list.id;
            },listName);
            assert.ok(Number.isInteger(id) && id>0);
            try {
                await visit('/list/'+id,'account-list');
                assert.equal(await tab.$eval('#tc-shopping .tc-cart-done',node=>node.textContent),'3 of 10');
                const stackLink = await tab.$eval('#tc-shopping .tc-plan',el=>el.href);
                const target = new URL(stackLink);
                assert.equal(target.searchParams.get('view'),'basket');
                assert.equal(target.searchParams.get('need'),'7');
                const [drawer] = await Promise.all([
                    tab.waitForResponse(r=>new URL(r.url()).pathname==='/market-beta/account-lists'),
                    tab.click('.tc-dock summary'),
                ]);
                assert.match(drawer.headers()['cache-control'],/no-store/);
                assert.equal(JSON.parse(drawer.request().postData()).args[1],String(id));
                await tab.waitForFunction(()=>document.querySelector('#tc-lists')?.textContent.includes('3 / 10'));
                const stale = await tab.evaluate(async (identity,body)=>{
                    body.args[0]='12345';
                    const r=await fetch('/market-beta/account-lists',{method:'POST',
                        headers:{'Content-Type':'application/json','X-Topcoat-Identity':identity},
                        body:JSON.stringify(body)});
                    return r.text();
                },drawer.request().headers()['x-topcoat-identity'],JSON.parse(drawer.request().postData()));
                assert.match(stale,/Account lists unavailable/);
                assert.ok(!stale.includes('href='));
                await tab.keyboard.press('Escape');
                await visit('/item/' + world + '/5057');
                const rejected = await tab.evaluate(async id=>(await fetch('/api/v1/list/'+id+'/add/item?viewer=12345',{
                    method:'POST',headers:{'Content-Type':'application/json'},
                    body:JSON.stringify({id:0,list_id:id,item_id:5057,hq:null,quantity:1,acquired:0})
                })).status,id);
                assert.equal(rejected,400);
                await tab.waitForSelector('.tc-actions .tc-button[aria-haspopup=dialog]');
                await tab.click('.tc-actions .tc-button');
                await tab.waitForSelector('#tc-add-form button:enabled',{visible:true});
                assert.equal(await tab.$eval('#tc-add-form select',n=>n.value),String(id));
                await tab.screenshot({path:join(artifacts,'add-item.png')});
                await tab.click('#tc-add-form button');
                await tab.waitForSelector('#tc-add-status a');
                assert.match(await tab.$eval('#tc-add-status',n=>n.textContent),/Added 1/);
                await visit('/list/'+id);
                assert.equal(await tab.$eval('#tc-shopping .tc-cart-done',node=>node.textContent),'3 of 11');
                await tab.waitForSelector('.tc-progress input',{visible:true});
                await tab.focus('.tc-progress input');
                await tab.keyboard.down('Control');
                await tab.keyboard.press('a');
                await tab.keyboard.up('Control');
                await tab.keyboard.type('8');
                assert.equal(await tab.$eval('.tc-progress input',n=>n.value),'8');
                const beforeSave=await tab.evaluate(()=>performance.timeOrigin);
                await tab.click('.tc-progress button');
                await tab.waitForFunction(()=>document.querySelector('#tc-shopping .tc-cart-done')?.textContent==='8 of 11');
                assert.equal(await tab.evaluate(()=>performance.timeOrigin),beforeSave,'Quick saves update in place');
                assert.equal(await tab.$eval('#tc-shopping .tc-cart-done',node=>node.textContent),'8 of 11');
                const conflict=await tab.evaluate(async id=>{
                    const row = (await (await fetch('/api/v1/list/'+id)).json())[1][0];
                    row.acquired = 0;
                    return (await fetch('/api/v1/list/item/edit?expected_acquired=3',{
                        method:'POST', headers:{'Content-Type':'application/json'},body:JSON.stringify(row)
                    })).status;
                },id);
                assert.equal(conflict,400);
                await exercisePicker(tab,visit,world,id);
                await exerciseListEdit(tab,visit,id);
                assert.ok(!resources.some(path=>/\.wasm$|\.rkyv$/.test(path)), 'Unexpected client load during list edits');
            } finally {
                const deleted=await tab.evaluate(async id=>(await fetch('/api/v1/list/'+id+'/delete',{method:'DELETE'})).ok,id);
                assert.ok(deleted,'Fixture cleanup failed');
            }
        }
        if (process.env.TEST_EDITORS === '1') {
            await visit('/settings');
            const toggle='[data-testid=market-beta-setting] button';
            const before = new Map((await tab.cookies()).map(c=>[c.name,c.value]));
            if (process.env.TEST_AUTH === '1') assert.ok(before.has('discord_auth'),'Expected a signed-in browser');
            for (const value of ['0','1']) {
                await tab.waitForSelector(toggle);
                assert.equal(await tab.$eval(toggle, el=>el.getAttribute('aria-checked')),String(value==='0'));
                await tab.addScriptTag({path:require.resolve('axe-core/axe.min.js')});
                const issues=await tab.$eval('[data-testid=market-beta-setting]', async panel=>{
                    const {violations}=await window.axe.run(panel,{runOnly:{
                        type:'tag',values:['wcag2a','wcag2aa','wcag21a','wcag21aa','wcag22aa']
                    }});
                    return violations.map(v=>[v.id,v.nodes.map(n=>n.failureSummary)]);
                });
                assert.deepEqual(issues,[],'Labs accessibility');
                await tab.focus(toggle);
                await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded',timeout:120000}),tab.keyboard.press('Space')]);
                if (value==='0') await tab.waitForFunction(()=>window.finishedHydration,{timeout:180000});
                else await tab.waitForSelector('#tc-preferences');
                // The classic locale router can add ?lang=en after hydration.
                // No one-visit renderer override can survive the form POST.
                const destination=new URL(tab.url());
                destination.searchParams.delete('lang','en');
                assert.equal(destination.href,new URL('/settings#labs',base).href);
                const after=new Map((await tab.cookies()).map(c=>[c.name,c]));
                const cookie=after.get('TOPCOAT');
                assert.equal(cookie?.value,value);
                assert.equal(cookie?.path,'/');
                for (const name of ['theme_palette','theme_mode','HOME_WORLD','HIDE_ADS','discord_auth','discord_auth_iat','LABS_DALAMUD']) {
                    if (before.has(name)) assert.ok(after.get(name)?.value===before.get(name),'Labs changed '+name);
                }
                assert.equal(cookie?.sameSite,'Lax');
                assert.equal(!!await tab.$('#ultros-workspace'),value==='1');
            }
            await tab.waitForSelector('#tc-find');
            await Promise.all([tab.waitForNavigation({waitUntil:'domcontentloaded'}),tab.click('.side-nav :is(a[href="/items"],a[href="/items?lang=en"])')]);
            await tab.waitForSelector('#tc-page');
            await visit('/item/' + world + '/5057');
            const fullEditor = await tab.$eval('.tc-actions .tc-button',a=>a.href);
            await tab.goto(fullEditor,{waitUntil:'domcontentloaded'});
            await tab.waitForFunction(()=>window.finishedHydration,{timeout:180000});
            await tab.waitForSelector('[data-dialog-title]',{visible:true,timeout:20000});
        }
        if (process.env.TEST_PRICING === '1' || process.env.TEST_RANKINGS === '1') {
            await compareRecipePrices(tab,base,world);
            if (process.env.TEST_RANKINGS==='1') await require('./topcoat-rankings.cjs').compareTools(tab,base,world);
            await require('./topcoat-flips.cjs').compareTrades(tab,base,world);
        }
        assert.deepEqual(errors,[]);
        console.log('Topcoat UI passed');
    } finally { await browser.close(); }
}
test().catch(error=>{
    console.error(error.message.slice(0,600));
    console.error(error.stack?.split('\n').filter(l=>/topcoat[\w-]*\.cjs/.test(l)).join('\n'));
    process.exitCode=1;
});
