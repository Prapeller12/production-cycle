'use strict';
const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');
module.exports=async function personalWindow(page,root,work,pin){
  assert.ok(await page.evaluate(()=>window.ProductionPersonal && window.ProductionDesktop && !window.ProductionShared && !window.ProductionServer));
  const call=(command,args={})=>page.evaluate(([cmd,input])=>window.__TAURI__.core.invoke(cmd,input),[command,args]);
  const admin=(await call('audit_list_users')).find(u=>u.role==='admin');
  assert.deepEqual((await call('local_status')).onlineUserIds,[admin.id]);
  const schedule=await call('local_backup_schedule_status');
  assert.equal(schedule.intervalSeconds,600);
  const signed=await call('audit_list_events',{projectId:null});
  assert.ok(signed.some(e=>e.evidenceReference==='Акт №707'));
  const makeState=u=>({displayName:u.displayName,role:u.role,active:u.active,deleted:u.deleted,keyFingerprint:u.keyFingerprint});
  await call('audit_admin_update_user',{input:{targetUserId:admin.id,expected:makeState(admin),displayName:admin.displayName,role:admin.role,active:true,enterprise:'Личная площадка',expectedEnterprise:'',adminUserId:admin.id,adminPin:pin,comment:'Проверка предприятия'}});
  const old=await call('audit_create_user',{input:{role:'project_manager',displayName:'Архивный сотрудник',pin:'682493',adminUserId:admin.id,adminPin:pin}});
  await call('audit_admin_delete_user',{input:{targetUserId:old.id,expected:makeState(old),adminUserId:admin.id,adminPin:pin,comment:'Тест архива'}});
  await page.locator('#profilesBtn').click();
  await page.locator('[data-presence-id="'+admin.id+'"].audit-user-online [data-online-badge]').waitFor({state:'visible'});
  await page.waitForFunction(()=>document.querySelector('#sessionEnterprise').textContent.includes('Личная площадка'));
  const archived=page.locator('[data-profile-id="'+old.id+'"]');
  assert.equal(await archived.count(),0);
  await page.locator('#toggleDeletedUsers').click();
  await archived.getByText('Статистика').waitFor({state:'visible'});
  await page.locator('#toggleDeletedUsers').click();
  assert.equal(await archived.count(),0);
  await page.locator('#statisticsTab').click();
  for(const id of ['projectReadiness','overdueAge','enterpriseMix']){
    await page.locator('#statisticsMount section[data-widget="'+id+'"]').waitFor({state:'visible'});
  }
  await page.screenshot({path:path.join(work,'personal-statistics.png')});
  await page.locator('#registryTab').click();
  for(const f of ['production-cycle.db','users.db']){
    const file=fs.readFileSync(path.join(root,'data',f));
    assert.ok(file.length>=512);
    assert.notEqual(file.subarray(0,15).toString(),'SQLite format 3');
  }
  fs.writeFileSync(path.join(work,'personal-checks.json'),JSON.stringify({nativeWindow:true,splitEncryptedStores:true,adminPresence:true,enterprise:true,deletedFilter:true,threeCharts:true,backupInterval:schedule.intervalSeconds}));
};
