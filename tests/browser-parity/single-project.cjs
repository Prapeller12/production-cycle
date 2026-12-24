'use strict';
// Run only on disposable Windows runners using QA-only data.
const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const {spawn,execFileSync}=require('node:child_process');
const {setTimeout:sleep}=require('node:timers/promises');
const [top,engine,fixtures,proof]=process.argv.slice(2);
const errors=[],hosts=[],download=path.join(top,'downloads'),pin='574281',passphrase='QA-Project-Transfer-024';
let page,browser,step='startup';
async function until(fn,what){for(let i=0;i<230;i++){if(await fn())return;await sleep(150)}throw Error(what)}
const invoke=(name,args={})=>page.evaluate((n,a)=>window.ProductionServer.invoke(n,a),name,args);
const wait=s=>page.waitForSelector(s,{visible:true});
const click=async s=>{await wait(s);await page.$eval(s,n=>{if(n.disabled)throw Error('Disabled '+n.id);n.click()})};
const fill=async(s,x)=>{await wait(s);await page.$eval(s,(n,v)=>{n.value=v;for(const t of ['input','change'])n.dispatchEvent(new Event(t,{bubbles:true}))},x)};
const snap=file=>page.screenshot({path:path.join(proof,file+'.png')});
async function host(isPC){
  const root=path.join(top,isPC?'pc':'web');
  const exe=path.join(root,isPC?'ProductionCycle.exe':'production-cycle-server.exe');
  const args=isPC?[]:['--root',root];
  const child=spawn(exe,[...args,'--serve'],{cwd:root,stdio:['ignore','inherit','inherit']});
  hosts.push({args,child,exe});
  const url='http://127.0.0.1:'+(isPC?18081:8080);
  await until(async()=>{if(child.exitCode!=null)throw Error('Process stopped '+child.exitCode);try{return (await fetch(url+'/health')).ok}catch{return false}},'Server not available');
  page=await browser.newPage();page.on('pageerror',e=>errors.push(e.message));
  page.setDefaultTimeout(22000);await page.setViewport({width:1366,height:860});
  await page.goto(url,{waitUntil:'domcontentloaded'});
  await fill('#newAuditUserName',isPC?'Тест автономной базы':'Тест сервера');
  await fill('#newAuditUserPin',pin);await fill('#newAuditUserPinConfirm',pin);await click('#createAuditUserBtn');
  await wait('#auditUserError .ok');await sleep(450);
  await page.evaluate(()=>document.querySelector('#onboardingModal.open [data-close="onboardingModal"]')?.click());
  await click('#registryTab');
  assert.equal((await invoke('production_list_projects')).length,0);
  return (await invoke('audit_list_users'))[0];
}
async function open(){
  await page.evaluate(()=>{document.querySelector('#onboardingModal.open [data-close="onboardingModal"]')?.click();document.querySelector('details.more-actions').open=true;document.querySelector('#importBtn').click()});
  await wait('#exchangeDbModal.open');
}
async function exported(ext){
  await fill('#xdbPass',passphrase);await fill('#xdbPin',pin);await click('#xdbGo');
  await until(()=>fs.readdirSync(download).some(n=>n.endsWith(ext))&&!fs.readdirSync(download).some(n=>/\.part$|\.crdownload$/.test(n)),'No download '+ext);
  const file=path.join(download,fs.readdirSync(download).find(n=>n.endsWith(ext)));
  assert(fs.statSync(file).size>500);
  await page.waitForFunction(()=>document.querySelector('#xdbPass').value==='');
  return file;
}
async function receive(file,one=true,secret=passphrase){
  await click(one?'#xdbSingleImport':'#xdbImportTab');
  await (await page.$('#xdbFile')).uploadFile(file);
  if(secret)await fill('#xdbPass',secret);
  await click('#xdbInspect');
}
async function approve(){
  await click('#xdbMapping [data-trust]');await fill('#xdbComment','Подтверждение выбранных данных');await fill('#xdbPin',pin);
  await click('#xdbGo');await wait('#xdbProjectReceipt');
}
const load=projectId=>invoke('production_load_snapshot_by_id',{projectId});
async function run(){
  assert(process.env.GITHUB_ACTIONS==='true');
  fs.mkdirSync(download);
  const puppeteer=await import('puppeteer-core'),binary=process.env['PC_'+engine.toUpperCase()];
  assert(binary&&fs.existsSync(binary));
  if(engine==='yandex'){
    try{browser=await require('./yandex.cjs').launchYandexWindow(puppeteer,binary,top,download,'about:blank')}catch(e){console.log(e.message)}
  }
  if(!browser)browser=await puppeteer.launch({executablePath:binary,browser:engine==='firefox'?'firefox':'chrome',headless:true,waitForInitialPage:false,timeout:60000,...(engine==='firefox'?{extraPrefsFirefox:{'browser.download.folderList':2,'browser.download.dir':download,'browser.download.useDownloadDir':true,'browser.helperApps.neverAsk.saveToDisk':'application/octet-stream'}}:{downloadBehavior:{policy:'allow',downloadPath:download}})});
  console.log('Browser',await browser.version());
  const admin=await host(false);
  const template=await invoke('production_excel_template');
  const {snapshot}=await invoke('production_import_excel',{fileName:'Образец.xlsx',base64:template.base64});
  snapshot.project.orderNo='924';snapshot.project.name='Основной заказ';
  snapshot.stages[0].status='done';snapshot.stages[1].status='work';
  const save=(snapshot,evidence=null)=>invoke('audit_save_snapshot',{userId:admin.id,pin,snapshot,evidence,comment:'Проверка выделенного проекта'});
  const signed=await save(snapshot,{documentType:'Акт приёмки',documentReference:'№ 01 от 10.12.2026',comment:'Принято по акту',stageUids:[snapshot.stages[0].uid]});
  snapshot.stages[0].status='new';snapshot.project.name='Второй проект';const other=await save(snapshot);
  const before=await load(signed.projectId),keep=await load(other.projectId);
  step='Export selected project and full database';await open();await click('#xdbSingleExport');
  await fill('#xdbSearch','924');assert.equal(await page.$$eval('#xdbChoice option',a=>a.length),3);
  await fill('#xdbChoice',String(signed.projectId));
  await snap('export');const small=await exported('.pcproj');
  await click('#xdbExportTab');const full=await exported('.pcdb');
  await click('#xdbClose');
  console.log('PASS two projects with same order, .pcproj and .pcdb downloaded');
  const modified=structuredClone(before);modified.stages[0].status='work';modified.stages[1].deadline='2027-03-30';modified.stages[1].comment='Сохранить на сервере';
  await save(modified);
  step='Full database blocked, switch to manual review';
  await open();await receive(full,false);
  await wait('#xdbChooseFromOld');assert(await page.$eval('#xdbGo',v=>v.disabled));
  await click('#xdbChooseFromOld');await fill('#xdbChoice',String(signed.projectId));await click('#xdbCompare');
  await wait('[data-field-id="1:status"]');
  assert.equal(await page.$$eval('[data-field-id]:checked',all=>all.length),0);
  await click('[data-field-id="1:status"]');
  await click('[data-trust]');await click('[data-field-id="2:deadline"]');assert(!await page.$eval('[data-trust]',e=>e.checked));
  await click('[data-field-id="2:deadline"]');
  await page.$eval('#xdbFieldList',e=>e.scrollIntoView({block:'center'}));await snap('review');
  await page.setViewport({width:390,height:844});await sleep(300);
  await page.$eval('#xdbFieldList',e=>e.scrollIntoView({block:'center'}));await snap('narrow');
  assert(await page.$eval('#exchangeDbModal .modal-body',e=>e.scrollWidth<=e.clientWidth+3));
  await page.setViewport({width:1366,height:860});
  await approve();
  let current=await load(signed.projectId);
  assert.equal(current.stages[0].status,'done');assert.equal(current.stages[1].deadline,modified.stages[1].deadline);
  assert.equal(current.stages[1].comment,modified.stages[1].comment);
  assert.deepEqual(await load(other.projectId),keep);
  step='Update only deadline from encrypted single file';
  await receive(small);await click('[data-field-id="2:deadline"]');await approve();
  current=await load(signed.projectId);assert.equal(current.stages[1].deadline,before.stages[1].deadline);
  assert.equal(current.stages[1].comment,modified.stages[1].comment);assert.equal((await invoke('production_list_projects')).length,2);
  assert.equal((await invoke('audit_verify_log',{projectId:null,adminUserId:admin.id,adminPin:pin})).invalidEvents,0);
  console.log('PASS old full database blocked, only the selected status then deadline changed, audit verified');
  step='Select between identical destinations and verify all 21 accepted completions';
  const demo=(site,count)=>({
    project:{name:'Учебный проект',orderNo:'501',initiator:'Отдел',executor:'Группа',enterprise:site,start:'2026-01-01',deadline:'2026-12-31'},
    stages:Array.from({length:count},(_,i)=>({uid:'test-'+(i+1),seq:i+1,sort:i+1,parentUid:null,title:'Проверка '+(i+1),
      executor:'Группа',addressees:'Служба',start:'2026-01-01',deadline:i===0?'2027-01-08':'2026-12-14',status:'work',comment:'Локальная запись'})),nextSeq:count+1});
  const peer=(await save(demo('Площадка А',8))).projectId;
  const actual=(await save(demo('Площадка Б',24))).projectId;
  const peerOriginal=await load(peer),actualOriginal=await load(actual);
  const duplicate=path.join(fixtures,'same-name.db');
  await receive(duplicate,false,'');await wait('[data-resolve-project="1"]');
  assert(await page.$eval('#xdbGo',n=>n.disabled));
  await click('[data-resolve-project="1"]');await wait('#xdbTargets');
  assert.equal(await page.$$eval('[data-target-id]',rows=>rows.length),2);
  assert(await page.$eval('#xdbGo',n=>n.disabled && n.hidden));
  assert(await page.$eval('#xdbTargets',n=>n.textContent.includes('21 из 24')));
  await page.$eval('#xdbTargets',n=>n.scrollIntoView({block:'center'}));await snap('destinations');
  await page.setViewport({width:390,height:844});await sleep(250);
  await page.$eval('#xdbTargets',n=>n.scrollIntoView({block:'center'}));await snap('narrow-targets');
  assert(await page.$eval('#exchangeDbModal .modal-body',n=>n.scrollWidth<=n.clientWidth+2));
  await page.setViewport({width:1366,height:860});
  const choose=id=>click('[data-target-id="'+id+'"]');
  await choose(peer);await click('[data-field-id="1:status"]');await click('[data-trust]');await fill('#xdbPin',pin);await fill('#xdbComment','Проверка смены карточки');
  await click('#xdbChangeTarget');await choose(actual);
  await wait('[data-field-id="21:status"]');
  assert(await page.evaluate(()=>!document.querySelector('[data-field-id]:checked')&&!document.querySelector('[data-trust]').checked&&!document.querySelector('#xdbPin').value&&!document.querySelector('#xdbComment').value));
  assert.deepEqual(await load(peer),peerOriginal);assert.deepEqual(await load(actual),actualOriginal);
  await fill('#xdbFieldFilter','status');
  for(let i=1;i<=21;i++)await click('[data-field-id="'+i+':status"]');
  assert(await page.$eval('#xdbFieldCount',n=>n.textContent.includes('Будет выполнено 21')));
  await page.$eval('.project-compare-head',n=>n.scrollIntoView({block:'start'}));await snap('selected');
  await approve();assert(await page.$eval('#xdbProjectReceipt',n=>n.textContent.includes('21 из 24')));
  await snap('receipt');
  assert.deepEqual(await load(peer),peerOriginal);assert.deepEqual(await load(other.projectId),keep);
  const final=await load(actual);
  const expected=actualOriginal.stages.map((r,i)=>({...r,status:i<21?'done':r.status}));
  assert.deepEqual(final.stages,expected);
  assert.equal((await invoke('production_list_projects')).length,4);
  assert.equal((await invoke('audit_verify_log',{projectId:null,adminUserId:admin.id,adminPin:pin})).invalidEvents,0);
  await click('#xdbOpenSaved');
  await page.waitForFunction(()=>document.querySelector('#sumDone').textContent.trim()==='21' && document.querySelector('#completionFilter').value==='all');
  assert.equal(await page.$eval('#projectAddressees',n=>n.value),'Площадка Б');
  console.log('PASS same name and order, target switch cleared approval, 21 saved, only selected statuses and correct register');
  step='An encrypted 76-stage project finds only archived rows';
  const sourceFile=path.join(fixtures,'archived.pcproj');
  const testSecret='qa-temporary-test-file';
  const deletable=demo('Учебная площадка',2);
  deletable.project.name='Учебное изделие';deletable.project.orderNo='924';
  const drop=async projectId=>{
    const data=await load(projectId);
    await invoke('audit_delete_project',{projectId,revision:data.baseRevision,pin});
  };
  for(let i=0;i<2;i++)await drop((await save(deletable)).projectId);
  const preIds=(await invoke('production_list_projects')).map(x=>x.projectId);
  await open();await receive(sourceFile,true,testSecret);
  await wait('#xdbCreateAfterDeletion');
  assert(await page.$eval('#xdbRecovery',n=>n.textContent.includes('21 из 76') && n.textContent.includes('удалённых — 2')));
  assert(await page.$eval('#xdbCreateAfterDeletion',n=>!n.checked));
  assert(await page.$eval('#xdbGo',n=>n.disabled));
  await page.$eval('#xdbRecovery',n=>n.scrollIntoView({block:'start'}));await snap('recovery');
  await page.setViewport({width:390,height:844});await sleep(200);
  await page.$eval('#xdbRecovery',n=>n.scrollIntoView({block:'start'}));await snap('recovery-phone');
  assert(await page.$eval('#exchangeDbModal .modal-body',e=>e.scrollWidth<=e.clientWidth+3));
  await page.setViewport({width:1366,height:860});
  await fill('#xdbPin',pin);await fill('#xdbComment','Новая карточка вместо удалённых');
  assert(await page.$eval('#xdbGo',n=>n.disabled));
  await click('#xdbCreateAfterDeletion');await click('#xdbGo');await wait('#xdbProjectReceipt');
  assert(await page.$eval('#xdbProjectReceipt',n=>n.textContent.includes('21 из 76')));
  const recovered=(await invoke('production_list_projects')).filter(p=>!preIds.includes(p.projectId));
  assert.equal(recovered.length,1);
  const restoredId=recovered[0].projectId,restored=await load(restoredId);
  assert.equal(restored.stages.length,76);
  assert.equal(restored.stages.filter(r=>r.status==='done').length,21);
  assert.equal(restored.stages[1].parentUid,restored.stages[0].uid);
  assert.equal(restored.stages[1].comment,'Комментарий 2');
  await snap('created');
  await receive(sourceFile,true,testSecret);await wait('#xdbTargets');
  assert.equal(await page.$$eval('[data-target-id]',r=>r.length),1);
  await choose(restoredId);await wait('.project-compare-head');
  assert.equal(await page.$('#xdbCreateAfterDeletion'),null);
  assert(await page.$eval('#xdbGo',n=>n.disabled));
  assert.deepEqual(await load(other.projectId),keep);
  assert.equal((await invoke('audit_verify_log',{projectId:null,adminUserId:admin.id,adminPin:pin})).invalidEvents,0);
  await click('#xdbClose');
  console.log('PASS .pcproj, two archived matches, 76 stages, 21 done, replay offered only one active destination');
  step='New independent PC, then legacy database';
  const a=await host(true);await open();await receive(small);await wait('[data-trust]');await approve();
  const list=await invoke('production_list_projects');assert.equal(list.length,1);
  assert.deepEqual((await load(list[0].projectId)).stages,before.stages);
  assert.equal((await invoke('audit_list_users')).length,1);
  await receive(path.join(fixtures,'newer.db'),true,'');await fill('#xdbChoice','1');await click('#xdbCompare');await wait('[data-trust]');await approve();
  const saved=await invoke('production_list_projects');assert.equal(saved.length,2);
  const incoming=await load(saved.find(v=>v.orderNo==='167').projectId);
  assert.equal(incoming.stages.filter(x=>x.status==='done').length,3);
  assert.equal((await invoke('audit_verify_log',{projectId:null,adminUserId:a.id,adminPin:pin})).invalidEvents,0);
  assert.equal((await invoke('audit_list_users')).length,1);
  step='Encrypted full source file, one project review on autonomous PC';
  const createTwin=async site=>{
    const card=structuredClone(keep);card.databaseId=null;card.baseRevision=null;card.project.enterprise=site;card.stages[0].status='work';
    return (await invoke('audit_save_snapshot',{snapshot:card,userId:a.id,pin,comment:'Контрольная запись',evidence:null})).projectId;
  };
  const twin1=await createTwin('Участок А'),twin2=await createTwin('Участок Б'),protectedTwin=await load(twin1);
  await receive(full);await fill('#xdbChoice',String(other.projectId));await click('#xdbCompare');await wait('#xdbTargets');
  await choose(twin2);await click('[data-field-id="1:status"]');await approve();
  assert.deepEqual(await load(twin1),protectedTwin);
  assert.equal((await load(twin2)).stages[0].status,keep.stages[0].status);
  assert.equal((await invoke('audit_verify_log',{projectId:null,adminUserId:a.id,adminPin:pin})).invalidEvents,0);
  step='Autonomous PC, re-import a .pcproj with the original signatures already archived';
  await drop(list[0].projectId);
  await receive(small);await wait('#xdbCreateAfterDeletion');
  assert(await page.$eval('#xdbRecovery',n=>n.textContent.includes('Подписи')));
  await approve();
  const recreated=(await invoke('production_list_projects')).filter(x=>x.name===before.project.name);
  assert.equal(recreated.length,1);assert.notEqual(recreated[0].projectId,list[0].projectId);
  assert.deepEqual((await load(recreated[0].projectId)).stages,before.stages);
  step='Older .pcproj adds explicitly selected missing stages to a live record';
  const partial=structuredClone(restored);
  partial.databaseId=null;partial.baseRevision=null;partial.stages=partial.stages.slice(0,2);
  for(const stage of partial.stages)stage.status='work';
  partial.stages[0].deadline='2029-05-19';
  const part=(await invoke('audit_save_snapshot',{snapshot:partial,userId:a.id,pin,comment:'Проверка старого файла',evidence:null})).projectId;
  await receive(sourceFile,true,testSecret);await wait('[data-field-id="4:add"]');
  await fill('#xdbFieldFilter','completed');
  assert.equal(await page.$$eval('#xdbFieldList label:not([hidden])',l=>l.length),21);
  await click('[data-field-id="1:status"]');await click('[data-field-id="3:add"]');await click('[data-field-id="4:add"]');
  assert(await page.$eval('#xdbFieldCount',n=>n.textContent.includes('Будет выполнено 3 из 4')));
  await page.$eval('#xdbFieldList',e=>e.scrollIntoView({block:'center'}));await snap('older-additions');
  await approve();
  const after=await load(part);
  assert.equal(after.stages.length,4);assert.equal(after.stages.filter(v=>v.status==='done').length,3);
  assert.equal(after.stages[0].deadline,'2029-05-19');
  assert.deepEqual(after.stages.slice(2),restored.stages.slice(2,4));
  assert.equal((await invoke('audit_verify_log',{projectId:null,adminUserId:a.id,adminPin:pin})).invalidEvents,0);
  console.log('PASS previously signed deletion, manual addition from older file, hierarchy and local deadline preserved');
  assert.deepEqual(errors,[]);
  console.log('PASS standalone PC, single and old .db import, completed stages and profiles verified');
  fs.writeFileSync(path.join(proof,'checks.json'),JSON.stringify({engine,version:await browser.version(),oldFullBlocked:true,separateFields:true,otherProjectUnchanged:true,serverToStandalone:true,legacyCompleted:3,duplicateCompleted:21,selectedCardOpened:true,switchClearsApproval:true,encryptedDuplicate:true,recoveredStages:76,recoveredDone:21,retryCreatesNoDuplicate:true,archivedSignatures:true,olderAdditions:2,errors}));
}
run().catch(async e=>{
  console.error(step,e,errors);
  if(page&&!page.isClosed()){
    console.log(await page.evaluate(()=>document.querySelector('#xdbStatus')?.textContent?.slice(0,420)));
    await snap('failure').catch(()=>{});
  }
  process.exitCode=1;
}).finally(async()=>{
  if(browser)await browser.close().catch(()=>{});
  for(const {args,child,exe} of hosts){
    if(child.exitCode===null)try{execFileSync(exe,[...args,'--stop'],{timeout:22000})}catch{child.kill()}
  }
});
