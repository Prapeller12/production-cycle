'use strict';
const assert=require('node:assert/strict');
const fs=require('node:fs');
const path=require('node:path');
const os=require('node:os');
const net=require('node:net');
const {spawn,spawnSync}=require('node:child_process');
const {chromium}=require('playwright');
const pause=ms=>new Promise(resolve=>setTimeout(resolve,ms));
const [root,fixtures,proof]=process.argv.slice(2);
const data=path.join(root,'data');
const backup=path.join(data,'backups','production-cycle_auto-save_latest.db');

async function until(fn,description,timeout=45000){
  const end=Date.now()+timeout;
  while(Date.now()<end){
    const result=await fn();
    if(result)return result;
    await pause(150);
  }
  throw Error('Timed out waiting for '+description);
}
async function open(){
  const socket=net.createServer();
  await new Promise(r=>socket.listen(0,'127.0.0.1',r));
  const port=socket.address().port;
  await new Promise(r=>socket.close(r));
  const status=path.resolve(proof,'offline-startup.json');
  const child=spawn(path.join(root,'production-cycle.exe'),['--smoke-test','--external-ui-test'],
    {cwd:os.tmpdir(),env:{...process.env,PRODUCTION_CYCLE_LAUNCH_STATUS:status,PRODUCTION_CYCLE_SMOKE_BROWSER_ARGS:'--remote-debugging-port='+port}});
  const start=Date.now();
  let browser;
  const stop=async()=>{
    if(browser)await browser.close().catch(()=>{});
    if(child.exitCode===null)spawnSync('taskkill',['/PID',String(child.pid),'/T','/F'],{timeout:15000,stdio:'ignore'});
    await until(()=>child.exitCode!==null||child.signalCode!==null,'native process exit');
  };
  try{
    const url='http://127.0.0.1:'+port;
    await until(async()=>{
      if(child.exitCode!==null)throw Error('Native startup: '+(fs.existsSync(status)?fs.readFileSync(status,'utf8'):child.exitCode));
      try{return (await fetch(url+'/json/version',{signal:AbortSignal.timeout(1000)})).ok;}catch{return false;}
    },'native WebView2 without a phrase');
    browser=await chromium.connectOverCDP(url);
    const page=await until(()=>browser.contexts()[0]?.pages().find(p=>p.url().includes('production.localhost')),'native page');
    await page.waitForFunction(()=>window.ProductionDesktop&&!window.ProductionShared&&!window.ProductionServer);
    const invoke=(n,a={})=>page.evaluate(([name,args])=>window.__TAURI__.core.invoke(name,args),[n,a]);
    return {page,invoke,stop,start};
  }catch(error){await stop();throw error;}
}
async function login(run,id,pin){
  const {page}=run;
  await page.locator('#networkLoginUser').selectOption(String(id));
  await page.locator('#networkLoginPin').fill(pin);
  await page.locator('#networkLoginBtn').click();
  await page.locator('#personalPinBtn').waitFor();
  await page.evaluate(()=>document.querySelector('#onboardingModal.open [data-close="onboardingModal"]')?.click());
}
(async()=>{
  let run=await open();
  let counts,observed;
  const pin='837492';
  try{
    const {page,invoke,start}=run;
    await page.locator('#xdbFirstImport').click();
    await page.locator('#xdbFile').setInputFiles(path.join(fixtures,'desktop.db'));
    await page.locator('#xdbInspect').click();
    await page.locator('[data-admin]').waitFor();
    assert.match(await page.locator('#xdbMapping').innerText(),/Профилей: 2 · Проектов: 3 · Этапов: 100/);
    assert.equal(await page.locator('#xdbPassLabel').isVisible(),false);
    await page.locator('[data-trust]').check();
    await page.locator('#xdbPin').fill(pin);
    await page.locator('#xdbGo').click();
    await page.locator('#networkLoginUser').waitFor();
    const users=await invoke('audit_list_users');
    const admin=users.find(u=>u.role==='admin'), reviewer=users.find(u=>u.role==='reviewer');
    assert.equal(reviewer.keyFingerprint,fs.readFileSync(path.join(fixtures,'fingerprint.txt'),'utf8'));
    await login(run,admin.id,pin);
    const projects=await invoke('production_list_projects');
    counts=projects.map(p=>p.stageCount).sort((a,b)=>a-b);
    assert.deepEqual(counts,[15,34,51]);
    const projectId=projects[0].projectId;
    const save=async text=>{
      const snapshot=await invoke('production_load_snapshot_by_id',{projectId});
      assert.equal(snapshot.stages.filter(s=>s.parentUid==='S1').length,snapshot.stages.length-1);
      snapshot.stages[0].comment=text;
      await invoke('audit_save_snapshot',{snapshot,userId:admin.id,pin,comment:text,evidence:null});
    };
    await save('До автоматического копирования');
    const before=fs.statSync(backup).mtimeMs;
    const policy=await invoke('backup_schedule_status');
    assert.equal(policy.intervalSeconds,600);
    await save('Состояние для автоматической копии');
    assert.equal(fs.statSync(backup).mtimeMs,before,'Signed edit must not write a second automatic copy');
    const download=await until(async()=>{
      if(fs.statSync(backup).mtimeMs<=before)return null;
      return (await invoke('backup_list')).find(b=>b.fileName===path.basename(backup)&&b.valid);
    },'replacement of the real ten-minute backup',630000);
    observed=Math.round((Date.now()-start)/1000);
    assert.ok(observed>=597&&observed<=640, String(observed));
    assert.equal(fs.readdirSync(path.dirname(backup)).filter(n=>n.includes('auto-save')).length,1);
    await save('Позднее изменение после копии');
    const restored=await invoke('backup_restore',{fileName:download.fileName,adminUserId:admin.id,adminPin:pin,expectedCreatedAt:download.createdAt});
    assert.equal(restored.integrityCheck,'ok');
    assert.equal((await invoke('production_load_snapshot_by_id',{projectId})).stages[0].comment,'Состояние для автоматической копии');
    assert.notEqual(fs.readFileSync(path.join(data,'production-cycle.db')).subarray(0,15).toString(),'SQLite format 3');
    assert.ok(fs.statSync(path.join(data,'vault-key.dpapi')).size>32);
    await run.stop();
    run=await open();
    await login(run,reviewer.id,pin);
    await assert.rejects(run.invoke('backup_list'));
    const snapshot=await run.invoke('production_load_snapshot_by_id',{projectId});
    const marker='Подписано прежним ключом после перезапуска';
    snapshot.stages[0].comment=marker;
    const signed=await run.invoke('audit_save_snapshot',{snapshot,userId:reviewer.id,pin,comment:marker,evidence:null});
    const events=await run.invoke('audit_list_events',{projectId});
    assert.equal(events.find(e=>e.eventId===signed.changeEventId).keyFingerprint,reviewer.keyFingerprint);
  }finally{await run.stop();}
  fs.writeFileSync(path.join(proof,'offline-transfer-and-timer.json'),JSON.stringify({stageCounts:counts,profileCount:2,observedSeconds:observed,backupRestored:true,automaticRestart:true,signedAfterRestart:true},null,2));
  console.log('Native SQLite transfer, PIN after restart, and verified periodic backup passed.');
})().catch(e=>{console.error(e);process.exitCode=1;});
