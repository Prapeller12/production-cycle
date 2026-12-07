'use strict';
const assert=require('node:assert/strict');

async function verifyAdminDirectory({page,name,url,admin,reviewer,call,click,proof}) {
  const visibleRow=id=>'#auditUsers [data-profile-id="'+id+'"]';
  const onlineRow=id=>visibleRow(id)+'.audit-user-online [data-online-badge]:not([hidden])';
  await page.waitForSelector(onlineRow(admin.id),{visible:true});
  assert.equal(await page.$(onlineRow(reviewer.id)),null);

  {
    const second=await page.browser().createBrowserContext();
    try {
      const colleague=await second.newPage();
      await colleague.goto(url,{waitUntil:'domcontentloaded'});
      await colleague.waitForFunction(()=>window.ProductionServer);
      assert.equal((await call(colleague,'network_status')).onlineUserIds,undefined);
      await call(colleague,'network_login',{userId:reviewer.id,pin:'837492'});
      assert.equal((await call(colleague,'network_status')).onlineUserIds,undefined);
      // The employee signed in in a separate context. Resume the administrator's
      // directory as it would be visible on a second workstation.
      await page.bringToFront();
      await page.waitForFunction(()=>document.visibilityState==='visible');
      const status=await call(page,'network_status');
      assert.ok(status.onlineUserIds.includes(reviewer.id),'The server omitted the active employee');
      await page.waitForSelector(onlineRow(reviewer.id),{visible:true});
      const color=await page.$eval(visibleRow(reviewer.id),r=>getComputedStyle(r).backgroundColor);
      assert.equal(color,'rgb(224, 243, 231)');
      await page.bringToFront();
      await page.click('#refreshAuditDirectory');
      await page.waitForSelector(onlineRow(reviewer.id),{visible:true});
      for(const command of ['exchange_sync_preview','exchange_sync_commit']){
        await assert.rejects(call(colleague,command,{data:'AA==',passphrase:'',token:'test',pin:'837492',comment:'Проверка роли',trust:true}),/администратор/);
      }
      await call(colleague,'network_logout');
      await page.waitForSelector(onlineRow(reviewer.id),{hidden:true});
    } finally { await second.close(); }
  }

  const archived=await call(page,'audit_create_user',{input:{displayName:'Архивный профиль для проверки',role:'reviewer',pin:'682493',adminUserId:admin.id,adminPin:'837492'}});
  const {displayName,role,active,deleted,keyFingerprint}=archived;
  await call(page,'audit_admin_delete_user',{input:{targetUserId:archived.id,expected:{displayName,role,active,deleted,keyFingerprint},adminUserId:admin.id,adminPin:'837492',comment:'Проверка списка удалённых'}});
  await click(page,'#refreshAuditDirectory');
  await page.waitForSelector('#toggleDeletedUsers:not([hidden])');
  assert.equal(await page.$(visibleRow(archived.id)),null);
  await click(page,'#toggleDeletedUsers');
  await page.waitForSelector(visibleRow(archived.id),{visible:true});
  assert.equal(await page.$eval('#toggleDeletedUsers',button=>button.getAttribute('aria-expanded')),'true');
  assert.equal(await page.$(visibleRow(archived.id)+' [data-admin-user-edit]'),null);
  assert.ok(await page.$(visibleRow(archived.id)+' [data-admin-user-statistics]'));
  assert.equal(await page.$(onlineRow(archived.id)),null);
  for(const width of [390,1366]){
    await page.setViewport({width,height:850,deviceScaleFactor:1});
    const fits=await page.$$eval('#toggleDeletedUsers,.audit-user-online [data-online-badge]',elements=>elements.every(e=>{const r=e.getBoundingClientRect();return r.width>0 && r.left>=-1 && r.right<=innerWidth+1;}));
    assert.ok(fits,'Profile controls overflow at '+width);
    if(name==='chrome')await page.screenshot({path:require('node:path').join(proof,'admin-directory-'+width+'.png')});
  }
  await click(page,'#toggleDeletedUsers');
  assert.equal(await page.$(visibleRow(archived.id)),null);
  await click(page,'#toggleDeletedUsers');
  await click(page,'#registryTab');
  await click(page,'#profilesBtn');
  await page.waitForFunction(()=>document.querySelector('#adminView').classList.contains('active'));
  assert.equal(await page.$eval('#toggleDeletedUsers',b=>b.getAttribute('aria-expanded')),'false');
  assert.equal(await page.$(visibleRow(archived.id)),null);
}
module.exports={verifyAdminDirectory};
