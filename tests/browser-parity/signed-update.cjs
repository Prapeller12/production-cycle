'use strict';
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const {DatabaseSync} = require('node:sqlite');

function legacyFixture(file, project) {
  const sqlite = new DatabaseSync(file);
  try {
    sqlite.exec(fs.readFileSync(path.resolve('src-tauri/migrations/001_production_cycle.sql'),'utf8'));
    const add = sqlite.prepare('INSERT INTO production_cycle(order_no,root_reg_number,name,initiator,executor,enterprise,start_date,deadline,created_at,updated_at) VALUES (?,?,?,\'Цех\',\'ОТК\',\'Завод\',\'2026-12-01\',\'2026-12-31\',\'2026-11-29\',\'2026-11-29\')');
    add.run('LEG-42','LEG-42','Из прежней базы');
    add.run(project.orderNo,project.orderNo,project.name);
  } finally { sqlite.close(); }
}

async function legacyUpdate({page,temp,name,admin,adminPin,call,click,fill,openExchange,proof}) {
  const file = path.join(temp,'previous-'+name+'.db');
  const projects = () => call(page,'production_list_projects');
  const before = await projects();
  legacyFixture(file,before[0]);
  await page.evaluate(()=>document.querySelector('#projectsModal.open [data-close]')?.click());
  async function preview() {
    await openExchange(page); await click(page,'#xdbImportTab');
    await (await page.$('#xdbFile')).uploadFile(file); await click(page,'#xdbInspect');
    await page.waitForSelector('#xdbPlan',{visible:true});
    const selects='#xdbMapping select[data-guid]';
    const values=await page.$$eval(selects,all=>all.map(select=>select.value));
    assert.deepEqual(values,['0','']);
    await click(page,'#xdbPlan');await page.waitForFunction(()=>document.querySelector('#xdbStatus').textContent.includes('Выберите назначение'));
    await fill(page,selects+'[data-guid="legacy-2"]','-1');
    await click(page,'#xdbMapping [data-trust]');await click(page,'#xdbPlan');
    await page.waitForFunction(()=>document.querySelector('#xdbStatus').textContent.includes('Предпросмотр готов'));
    assert.ok(await page.$eval('#xdbGo',e=>e.disabled));assert.deepEqual(await projects(),before);
  }
  await preview();await click(page,'#xdbClose');assert.deepEqual(await projects(),before);
  await preview();await fill(page,'#xdbComment','Перенос проекта из прежней базы');await fill(page,'#xdbPin','000000');
  await click(page,'#xdbGo');await page.waitForFunction(()=>document.querySelector('#xdbStatus').textContent.includes('Неверный PIN'));
  assert.deepEqual(await projects(),before);
  await fill(page,'#xdbPin',adminPin);await page.screenshot({path:path.join(proof,name+'-signed-update.png')});
  await click(page,'#xdbGo');await page.waitForFunction(()=>document.querySelector('#xdbStatus').textContent.includes('Приём записан'));
  const after=await projects();assert.equal(after.length,before.length+1);
  const imported=after.find(p=>p.orderNo==='LEG-42');assert.ok(imported);
  const audit=await call(page,'audit_list_events',{projectId:imported.projectId});
  assert.ok(audit.some(e=>e.actorName===admin.displayName && e.comment.includes('Перенос проекта')));
  await click(page,'#xdbClose');
  console.log('SIGNED UPDATE PASS '+name+': preview, cancel and wrong PIN left the database untouched; signed update created one audited project.');
  return true;
}
module.exports={legacyUpdate};
