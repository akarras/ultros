// Real authenticated writes to the local test-auth server. All group/list
// fixtures are disposable, including when an assertion fails partway through.
const assert=require('node:assert/strict');
const reveal = require('./topcoat-reveal.cjs');
const {join}=require('node:path');

module.exports=async function testAccess(browser,base,artifacts){
    const origins=require('./topcoat-test-origins.cjs')(base);
    const seed=Date.now();
    const groupName='Aether <Craft> '+seed;
    const roleName='Workshop & supplies';
    const memberName='Member'+seed;
    const groupIds=new Set(), contexts=[],errors=[];
    let owner,member,visitor,listId;
    const navigate=async(tab,path)=>{
        const r=await tab.goto(origins.url(tab,path),{waitUntil:'domcontentloaded',timeout:60000});
        assert.equal(r.status(),200,path);
        assert.equal(r.headers()['x-ultros-renderer'],'server',path);
        assert.match(r.headers()['cache-control'],/no-store/);
        assert.ok(await tab.$('#tc-page'),path);
        assert.ok(await tab.evaluate(()=>document.documentElement.scrollWidth<=document.documentElement.clientWidth+1),path+' overflow');
        return r;
    };
    const actor=async(id,name,width)=>{
        const context=await browser.createBrowserContext();
        contexts.push(context);
        const url=origins.register(context,id===seed);
        const tab=await context.newPage();
        tab.setDefaultTimeout(15000);
        tab.on('pageerror',e=>errors.push(e.message));
        await tab.setViewport({width,height:900});
        await tab.setCookie(...Object.entries({TOPCOAT:'1',HIDE_ADS:'true',theme_mode:'dark',theme_palette:'ishgard'})
            .map(([name,value])=>({name,value,url})));
        const params=new URLSearchParams({user_id:String(id),username:name,redirect:'/groups'});
        await navigate(tab,'/test/login?'+params);
        assert.equal(await tab.$eval('.tc-tools',el=>el.dataset.viewer),String(id));
        return tab;
    };
    const api=async(tab,path,method='GET',body)=>{
        const data=await tab.evaluate(async(path,method,body)=>{
            const r=await fetch(path,{method,headers:body?{'Content-Type':'application/json'}:{},body:JSON.stringify(body)});
            return {status:r.status,text:await r.text()};
        },path,method,body);
        assert.equal(data.status,200,method+' '+path);
        return data.text?JSON.parse(data.text):null;
    };
    const submit=async(tab,action,parent='')=>{
        const selector=parent+' button[name=action][value="'+action+'"]';
        await tab.waitForSelector(selector);
        await reveal(tab,selector);
        await tab.waitForSelector(selector,{visible:true});
        await require('./topcoat-follow.cjs').landed(tab,()=>tab.click(selector),action);
        const params=new URL(tab.url()).searchParams;
        assert.ok(!['changed','failed','invalid'].includes(params.get('status')),action+' '+params.get('status'));
    };
    const shot=async(tab,name)=>{
        if(artifacts)await tab.screenshot({path:join(artifacts,'access-'+name+'.png')});
        assert.ok(await tab.evaluate(()=>document.documentElement.scrollWidth<=document.documentElement.clientWidth+1),name+' overflow');
    };
    const fixture=async spec=>{
        const {group_id}=await api(owner,'/test/group/fixture','POST',spec);
        groupIds.add(group_id);
        return '/groups/'+group_id;
    };
    const actionTab=tab=>tab.url().split('?')[0].split('/').pop();
    try{
        owner=await actor(seed,'Owner'+seed,1440);
        member=await actor(seed+1,memberName,390);
        visitor=await actor(seed+2,'Visitor'+seed,320);
        // Start without client enhancements.
        await owner.setJavaScriptEnabled(false);
        await owner.type('#tc-new-group [name=name]',groupName);
        await submit(owner,'create');
        const id=Number(actionTab(owner));
        assert.ok(id>0);
        groupIds.add(id);
        const group='/groups/'+id;
        assert.equal(await owner.$eval('#tc-group h1',el=>el.textContent),groupName);
        assert.equal(await owner.$('#tc-group h1 craft'),null);
        await navigate(owner,group+'?tab=roles');
        await owner.type('#tc-roles [name=name]',roleName);
        await submit(owner,'create-role');
        assert.match(await owner.$eval('#tc-roles',el=>el.textContent),/Workshop & supplies/);
        const role=await owner.$eval('#tc-roles input[name=role]',n=>n.value);
        await owner.setJavaScriptEnabled(true);
        await navigate(owner,group+'?tab=invites');
        await owner.type('#tc-invitations [name=limit]','1');
        await submit(owner,'invite-group');
        const link=await owner.$eval('.tc-invite-link',n=>n.pathname);
        await shot(owner,'invite');
        await navigate(member,link);
        assert.equal((await api(owner,'/api/v1/group/'+id+'/invites'))[0].uses,0,'GET never consumes an invite');
        await submit(member,'accept-group');
        assert.equal(actionTab(member),String(id));
        assert.equal(await member.$('.tc-danger-zone, #tc-add-member, [value=sync], a[href="?tab=invites"]'),null);
        await shot(member,'member');
        await navigate(visitor,group+'?tab=invites');
        assert.equal(await visitor.$('#tc-group, .tc-invite-link'),null);
        await navigate(visitor,link);
        await Promise.all([visitor.waitForNavigation(),visitor.click('[value=accept-group]')]);
        assert.match(await visitor.$eval('#tc-page [role=status]',n=>n.textContent),/limit/);
        await submit(owner,'revoke-group');
        assert.equal(await owner.$('.tc-invite-link'),null);
        await navigate(owner,group+'?role='+role+'&find='+memberName);
        await submit(owner,'add','#tc-add-member');
        assert.ok(await owner.$('li[data-person="'+(seed+1)+'"]'));
        await shot(owner,'roster');
        await navigate(owner,group+'?tab=roles');
        await shot(owner,'roles');
        await navigate(owner,'/groups');
        await shot(owner,'directory');

        // Check stale pages and a different signed-in viewer before exercising
        // the real HTML forms. Both attempts must leave the role untouched.
        await visitor.evaluate(async id=>{
            const params=new URLSearchParams({id,viewer:document.querySelector('.tc-tools').dataset.viewer,
                action:'create-role',name:'Not allowed'});
            await fetch('/market-beta/access',{method:'POST',body:params});
        },String(id));
        const changed=await owner.evaluate(async id=>{
            const params=new URLSearchParams({id,viewer:'7',action:'create-role',name:'Wrong account'});
            return (await fetch('/market-beta/access',{method:'POST',body:params})).url;
        },String(id));
        assert.match(changed,/status=changed/);
        assert.equal((await api(owner,'/api/v1/group/'+id)).roles.length,1);
        const name='Shopping '+seed;
        const worlds=await api(owner,'/api/v1/world_data');
        await api(owner,'/api/v1/list/create','POST',{name,wdr_filter:{World:worlds.regions[0].datacenters[0].worlds[0].id}});
        listId=(await api(owner,'/api/v1/list')).find(row=>row.list.name===name).list.id;
        const list='/list/'+listId,share=list+'?share=1';
        const getShares=()=>api(owner,'/api/v1'+list+'/shares');
        await navigate(owner,list);
        assert.ok(await owner.$('a[href="'+share+'"]'));
        const otherGroup=(await fixture({name:'Other team '+seed})).split('/').pop();
        const picker='#tc-team select[name=group]';
        await owner.setJavaScriptEnabled(false);
        await navigate(owner,share+'&group='+id);
        assert.ok(await owner.$eval(picker,field=>field.form.hidden));
        await Promise.all([owner.waitForNavigation({waitUntil:'domcontentloaded'}),owner.click('#tc-change-group')]);
        assert.equal(await owner.$('#tc-team form[method=post]'),null,'Changing groups without JS removes the previous grants');
        await owner.select(picker,otherGroup);
        await Promise.all([owner.waitForNavigation({waitUntil:'domcontentloaded'}),owner.click('#tc-team form[method=get] button')]);
        assert.equal(await owner.$eval('#tc-team input[name=group]',field=>field.value),otherGroup);

        await owner.setJavaScriptEnabled(true);
        await navigate(owner,share+'&group='+id);
        await owner.waitForSelector(picker,{visible:true});
        await owner.select('#tc-team select[name=role]',role);
        await owner.select(picker,otherGroup);
        const grantsDisabled=()=>owner.$$eval('#tc-team form[method=post] button',buttons=>buttons.map(button=>button.disabled));
        assert.deepEqual(await grantsDisabled(),[true,true]);
        assert.equal(await owner.$eval('#tc-team select[name=role]',field=>field.value),'');
        await owner.select(picker,String(id));
        assert.deepEqual(await grantsDisabled(),[false,false]);
        await owner.select('#tc-team select[name=role]',role);
        const roleForm='#tc-team form:has([value=share-role])';
        await owner.select(roleForm+' [name=permission]','write');
        await submit(owner,'share-role');
        assert.equal((await getShares())[2][0].permission,'Write');
        await navigate(member,list);
        assert.ok(await member.$('#tc-shopping'));
        assert.equal(await member.$('a[href="'+share+'"]'),null);
        await member.bringToFront();
        const online=()=>member.waitForSelector('.tc-list-live .tc-online');
        const entitlement=edit=>member.waitForFunction(edit=>
            document.querySelector('#tc-list-watch')?.dataset.editable===String(edit),{},edit);
        const revoked=()=>member.waitForFunction(()=>document.querySelector('#tc-list-room')?.childElementCount===0);
        const roleMember='/api/v1/group/'+id+'/roles/'+role+'/members/'+(seed+1);
        const groupMember='/api/v1/group/'+id+'/member/';
        // Changes to group membership do not edit a list. Both the loss
        // and restoration of the stronger grant must reach this open page.
        await online();
        await entitlement(true);
        await api(owner,'/api/v1'+list+'/share/group','POST',{group_id:id,permission:'Read'});
        await api(owner,roleMember,'DELETE');
        await entitlement(false);
        await online();
        await api(owner,roleMember,'POST');
        await entitlement(true);
        await online();
        await api(owner,groupMember+'remove/'+(seed+1),'DELETE');
        await revoked();
        assert.equal(await member.$('#tc-shopping'),null);
        await api(owner,roleMember,'POST');
        await api(owner,'/api/v1'+list+'/share/group/'+id,'DELETE');
        await navigate(member,list);
        await online();
        await entitlement(true);
        await api(owner,roleMember,'DELETE');
        await revoked();
        await api(owner,roleMember,'POST');
        // Role-only access cannot be left as a direct share. Removing a
        // concurrent direct share must leave the inherited permission intact.
        const listed='li[data-account-list="'+listId+'"]';
        await navigate(member,'/list?manage='+listId+'&find=');
        assert.ok(await member.$(listed));
        assert.equal(await member.$(listed+' .tc-review-link,#tc-manage-list'),null);
        await api(owner,'/api/v1'+list+'/share/user','POST',{user_id:seed+1,permission:'Read'});
        await navigate(member,'/list?manage='+listId+'#tc-list-review');
        assert.equal(await member.$eval('#tc-manage-list [name=action]',n=>n.value),'leave');
        assert.equal(await member.$$(listed).then(items=>items.length),1);
        await Promise.all([member.waitForNavigation({waitUntil:'domcontentloaded'}),member.click('#tc-manage-list button')]);
        assert.equal(new URL(member.url()).searchParams.get('status'),'left');
        assert.match(await member.$eval(listed,n=>n.textContent),/Editor.*Group access/s);
        assert.equal(await member.$(listed+' .tc-review-link'),null);
        assert.equal((await getShares())[0].length,0);
        await navigate(member,share);
        assert.equal(await member.$('#tc-team, #tc-invitations, #tc-grants'),null);
        await owner.setViewport({width:320,height:860});
        await navigate(owner,share+'&group='+id);
        await shot(owner,'sharing-mobile');
        await owner.select('#tc-grants [name=permission]','read');
        await submit(owner,'share-role','#tc-grants');
        assert.equal((await getShares())[2][0].permission,'Read');
        await submit(owner,'unshare-role');
        assert.equal((await getShares())[2].length,0);
        await owner.setViewport({width:1440,height:900});
        await navigate(owner,share+'&group='+id);
        await submit(owner,'share-group');
        assert.equal((await getShares())[1][0].group_id,id);
        await submit(owner,'unshare-group');
        await navigate(owner,share+'&lang=fr');
        await submit(owner,'invite-list');
        assert.equal(await owner.$eval('#tc-sharing .tc-notice',n=>n.textContent),
            require('../ultros-frontend/ultros-i18n/locales/fr.json').groups_invite_ready);
        assert.equal(await owner.$eval('#tc-invitations .tc-copy-status',n=>n.textContent),'');
        const listLink=await owner.$eval('.tc-invite-link',a=>a.pathname);
        await navigate(visitor,listLink);
        await submit(visitor,'accept-list');
        assert.equal(actionTab(visitor),String(listId));
        assert.equal((await getShares())[0][0].permission,'Read');
        await navigate(owner,share);
        await shot(owner,'sharing');
        await submit(owner,'revoke-list');
        await submit(owner,'unshare-user');
        assert.deepEqual(await getShares(),[[],[],[]]);
        // Surrounding whitespace must not block or truncate a pasted Discord ID.
        const person='input[name=person]:not([type=hidden])', pasted='    '+(seed+1)+'    ';
        await owner.type(person,pasted);
        assert.equal(await owner.$eval(person,n=>n.value),pasted);
        await submit(owner,'share-user');
        assert.equal((await getShares())[0][0].user_id,seed+1);
        await submit(owner,'unshare-user');

        for(const frozen of [false,true]){
            const fixturePath=await fixture({
                name:frozen?'Archived server':'Synced team',guild_id:seed+(frozen?101:100),
                discord_roles:[
                    {discord_role_id:seed+(frozen?201:200),name:'Raid leaders',members:[{user_id:seed+1,display_name:memberName}]},
                    {discord_role_id:seed+(frozen?301:300),name:'Old role',orphaned:true}
                ],
                ...(frozen?{frozen_reason:'bot_removed'}:{})
            });
            await navigate(owner,fixturePath+'?tab=roles');
            assert.equal(!!(await owner.$('[value=sync]')),!frozen);
            assert.equal(await owner.$$eval('#tc-roles [value=rename-role]',buttons=>buttons.length),2,
                'Owners can rename live, orphaned and frozen roles');
            assert.match(await owner.$eval('#tc-group',el=>el.textContent),frozen?/No longer synced/:/Orphaned/);
            await shot(owner,frozen?'frozen':'mirrored');
            if(!frozen){
                const rename='#tc-roles form:has(input[name=name][value="Raid leaders"])';
                const imported=await owner.$eval(rename+' [name=role]',input=>input.value);
                const orphaned=await owner.$eval('#tc-roles form:has(input[value="Old role"]) [name=role]',input=>input.value);
                await owner.$eval(rename+' input[name=name]',input=>{input.value='Raid callers';});
                await submit(owner,'rename-role',rename);
                const details=await api(owner,'/api/v1/group/'+actionTab(owner));
                const renamed=details.roles.find(row=>String(row.id)===imported);
                assert.equal(renamed.name,'Raid callers');
                assert.equal(renamed.source,'DiscordRole');
                assert.equal(renamed.member_count,1);
                await navigate(owner,fixturePath+'?role='+imported);
                assert.equal(await owner.$('#tc-add-member,[value=detach]'),null);
                await navigate(owner,fixturePath+'?tab=roles&status=import.'+imported);
                assert.ok(await owner.$('#tc-sync[data-done="true"]'),'An already reconciled import finishes immediately');
                await navigate(owner,fixturePath+'?tab=roles&status=sync.0');
                assert.ok(await owner.$('#tc-sync[data-done="true"]'),'A fast manual sync finishes immediately');
                await navigate(owner,fixturePath+'?tab=roles&status=sync');
                await owner.bringToFront();
                const poll=await owner.waitForResponse(r=>new URL(r.url()).pathname==='/market-beta/group-synced');
                assert.equal(poll.request().method(),'POST');
                assert.equal(poll.status(),200);
                assert.match(poll.headers()['cache-control'],/no-store/);
                assert.equal(await poll.json(),false,'The fixture has no newer role timestamp');
                const checkSync=(tab,args)=>tab.evaluate(async args=>{
                    const response=await fetch('/market-beta/group-synced',{
                        method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(args),
                    });
                    return response.json();
                },args);
                const args=JSON.parse(poll.request().postData());
                args[2]='import.'+imported;
                assert.equal(await checkSync(owner,args),true);
                args[2]='import.'+orphaned;
                assert.equal(await checkSync(owner,args),false,'An orphaned role cannot complete an import');
                args[2]='0';
                assert.equal(await checkSync(owner,args),true,'The fixture has synced since the epoch');
                assert.equal(await checkSync(visitor,args),false,'The session must match the original viewer');
                args[0]=String(seed+2);
                assert.equal(await checkSync(visitor,args),false,'Only a group member may read sync progress');
                assert.ok(!new URL(owner.url()).searchParams.has('status'));
                await owner.$eval('#tc-sync',node=>node.dispatchEvent(new Event('expire')));
                await owner.waitForFunction(()=>document.querySelector('#tc-sync')?.innerText.includes('Refresh this page later'));
            }
            await navigate(member,fixturePath+'?tab=roles');
            assert.equal(await member.$('[value=rename-role],[value=delete-role],[value=sync]'),null);
            assert.equal(!!(await member.$('[value=leave]')),frozen,'Only manual members can leave from Roles');
            await navigate(member,fixturePath);
            assert.equal(await member.$('[value=sync]'),null);
            assert.equal(!!(await member.$('[value=leave]')),frozen);
            if(!frozen){
                await navigate(owner,fixturePath+'?tab=roles');
                await submit(owner,'delete-role','#tc-roles li:has(input[name=name][value="Raid callers"])');
                await navigate(member,fixturePath+'?tab=roles');
                assert.ok(await member.$('[value=leave]'),'Deleting the only role held leaves a manual member');
            }
        }
        await navigate(owner,group+'?role='+role);
        await submit(owner,'detach');
        assert.equal((await api(owner,'/api/v1/group/'+id)).roles[0].member_count,0);
        await navigate(owner,group+'?tab=roles');
        await submit(owner,'delete-role','#tc-roles');
        await navigate(owner,group+'?role='+role+'&find='+memberName);
        assert.match(await owner.$eval('#tc-page h1',el=>el.textContent),/Role unavailable/);
        assert.equal(await owner.$('#tc-add-member,[value=remove],[value=detach]'),null,
            'A deleted role must never widen an edit to the entire group');
        await navigate(member,group+'?tab=roles');
        await submit(member,'leave');
        await navigate(owner,group);
        assert.equal((await api(owner,'/api/v1/group/'+id)).member_count,1);
        await owner.click('.tc-danger-zone summary');
        await owner.type('.tc-danger-zone [name=confirm]','DELETE');
        await submit(owner,'delete');
        groupIds.delete(id);
        assert.deepEqual(errors,[]);
        console.log('Topcoat groups, role membership, sharing and invitations passed');
    }catch(error){
        if(owner)console.error('Access step',new URL(owner.url()).search,await owner.$eval('#tc-page',n=>n.innerText.slice(0,320)).catch(()=>''),errors);
        throw error;
    }finally{
        if(owner){
            await owner.setJavaScriptEnabled(true);
            if(listId)await api(owner,'/api/v1/list/'+listId+'/delete','DELETE').catch(()=>{});
            for(const id of groupIds)await api(owner,'/api/v1/group/'+id,'DELETE').catch(()=>{});
        }
        await Promise.all(contexts.map(context=>context.close()));
    }
};
