'use strict';
const assert=require('node:assert/strict');
const fs=require('node:fs');
const path=require('node:path');
const {execFileSync}=require('node:child_process');

async function verifySync({page:original,root,temp,name,fixtures,call,fill,click,admin,url}) {
  const context=await original.browser().createBrowserContext();
  try{
  const page=await context.newPage();await page.goto(url,{waitUntil:'domcontentloaded'});
  await page.waitForSelector('#networkLoginModal.open');
  await fill(page,'#networkLoginUser',String(admin.id));await fill(page,'#networkLoginPin','837492');
  await click(page,'#networkLoginBtn');await page.waitForSelector('#personalPinBtn',{visible:true});
  await page.evaluate(()=>document.querySelector('#onboardingModal.open [data-close="onboardingModal"]')?.click());
  const first=path.join(fixtures,'desktop.db');
  const full=path.join(temp,'increment-'+name+'.db');
  fs.copyFileSync(path.join(fixtures,'newer.db'),full);
  // Business fields and signatures come from the Rust fixture. Advance only the
  // physical save times after this browser's other tests have written local data.
  const script="import sqlite3,sys,datetime; c=sqlite3.connect(sys.argv[1]); t=datetime.datetime.now(datetime.timezone.utc).isoformat(); c.execute('update production_cycle set updated_at=? where id=1',(t,)); c.execute('update production_stage set updated_at=? where cycle_id=1',(t,)); c.commit(); c.close()";
  execFileSync('python',['-c',script,full]);
  const payload=file=>({data:fs.readFileSync(file).toString('base64'),passphrase:''});
  await assert.rejects(call(page,'exchange_sync_preview',payload(first)),/строго более новую/);
  await click(page,'#registryTab');
  await page.evaluate(()=>document.querySelector('details.more-actions').open=true);await click(page,'#importBtn');
  await click(page,'#xdbImportTab');
  await (await page.$('#xdbFile')).uploadFile(full);
  await click(page,'#xdbInspect');
  await page.waitForSelector('[data-trust]');
  assert.equal(await page.$$eval('#xdbMapping select',nodes=>nodes.length),0);
  await click(page,'[data-trust]');
  await fill(page,'#xdbPin','000000');
  await fill(page,'#xdbComment','Проверка обновления');
  await click(page,'#xdbGo');
  await page.waitForFunction(()=>/ПИН|PIN/.test(document.querySelector('#xdbStatus').textContent) && /еверн/.test(document.querySelector('#xdbStatus').textContent));
  await fill(page,'#xdbPin','837492');await click(page,'#xdbGo');
  await page.waitForFunction(()=>document.querySelector('#xdbStatus').textContent.includes('Обновление сохранено'));
  await click(page,'#xdbClose');
  const catalog=await call(page,'production_list_projects');
  const project=catalog.find(p=>p.name==='Стенд 1');
  const saved=await call(page,'production_load_snapshot_by_id',{projectId:project.projectId});
  assert.equal(saved.stages.filter(s=>s.uid==='QA-SYNC-CHILD').length,1);
  assert.equal(saved.stages.find(s=>s.uid==='QA-SYNC-CHILD').parentUid,'S1');
  const main=saved.stages.find(s=>s.uid==='S1');assert.equal(main.status,'work');assert.equal(main.deadline,'2026-12-24');
  await assert.rejects(call(page,'exchange_sync_preview',payload(full)),/строго более новую/);
  assert.ok(fs.existsSync(path.join(root,'server-data','backups','production-cycle_before-project-sync_latest.db')));
  await call(page,'network_logout');
  }finally{await context.close();await original.bringToFront();}
}
module.exports={verifySync};
