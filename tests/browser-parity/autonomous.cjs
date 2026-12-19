'use strict';
// Only an empty, disposable Windows profile is allowed for this test.
const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict'),net=require('node:net');
const {spawn,execFileSync}=require('node:child_process');
const {setTimeout:sleep}=require('node:timers/promises');
const [kit,name,proof]=process.argv.slice(2);
const data=path.join(process.env.USERPROFILE,'AppData','Local','ProductionCycle','Autonomous','data');
const runtime=path.join(data,'running.json');
const exe=path.join(kit,'ProductionCycle.exe');
const other=path.join(path.dirname(kit),'Путь с пробелом ПК','Копия программы.exe');
const pin='372895',errors=[],outside=[];
let child,browser,p,origin;
const blocker=net.createServer(socket=>socket.destroy());
async function start(file,args){
  child=spawn(file,args,{cwd:path.dirname(file),stdio:'ignore'});
  for(let n=0;n<160;n++){
    if(child.exitCode!==null)throw Error('EXE exited with code '+child.exitCode);
    if(fs.existsSync(runtime)){
      const meta=JSON.parse(fs.readFileSync(runtime,'utf8'));
      if(meta.pid===child.pid){
        origin='http://127.0.0.1:'+meta.port;
        if((await fetch(origin+'/health')).ok){execFileSync(exe,['--check'],{timeout:15000}); return meta.port}
      }
    }
    await sleep(150);
  }
  throw Error('No running instance in the user profile');
}
async function stop(viaCmd=false){
  if(!child||child.exitCode!==null)return;
  if(viaCmd)execFileSync(process.env.ComSpec,['/d','/c','Stop.cmd'],{cwd:kit,timeout:32000});
  else execFileSync(exe,['--stop'],{timeout:32000});
  for(let i=0;i<75&&child.exitCode===null;i++)await sleep(150);
  assert.equal(child.exitCode,0);
  assert(!fs.existsSync(runtime));
}
async function view(){
  const current=await browser.newPage();
  current.on('pageerror',e=>errors.push(e.message));
  await current.setViewport({width:1366,height:880});
  await current.setRequestInterception(true);
  current.on('request',r=>{
    const url=new URL(r.url());
    if(!['blob:','data:','about:'].includes(url.protocol)&&url.origin!==origin){
      outside.push(url.origin);void r.abort().catch(()=>{});return;
    }
    void r.continue().catch(()=>{});
  });
  await current.goto(origin,{waitUntil:'domcontentloaded'});
  await current.waitForSelector('#autonomousNotice',{visible:true});
  assert.equal(await current.$eval('#testEditionNotice',e=>e.hidden),true);
  return current;
}
const invoke=(command,args={})=>p.evaluate((c,a)=>window.ProductionServer.invoke(c,a),command,args);
const click=async selector=>{await p.waitForSelector(selector,{visible:true});await p.$eval(selector,e=>e.click())};
const input=async(selector,value)=>{await p.$eval(selector,(e,v)=>{e.value=v;for(const t of ['input','change'])e.dispatchEvent(new Event(t,{bubbles:true}))},value)};
async function dismiss(){await sleep(500);await p.evaluate(()=>document.querySelector('#onboardingModal.open [data-close="onboardingModal"]')?.click())}
const snapshotFiles=()=>fs.readdirSync(kit,{recursive:true}).sort();
async function run(){
  assert(process.env.GITHUB_ACTIONS==='true'&&!fs.existsSync(data));
  const original=snapshotFiles();
  assert.deepEqual(original,['BUILD.txt','ProductionCycle.exe','Stop.cmd','КАК ЗАПУСТИТЬ.txt'].sort());
  const puppeteer=await import('puppeteer-core');
  const binary=process.env['PC_'+name.toUpperCase()];
  assert.ok(binary&&fs.existsSync(binary),'Missing requested Windows browser '+name);
  if(name==='yandex'){
    const temp=process.env.RUNNER_TEMP,downloads=path.join(temp,'standalone-downloads');
    fs.mkdirSync(downloads,{recursive:true});
    try{browser=await require('./yandex.cjs').launchYandexWindow(puppeteer,binary,temp,downloads,'about:blank')}
    catch(e){console.log('Yandex first window unavailable',e.message)}
    if(!browser)try{browser=await puppeteer.launch({browser:'chrome',executablePath:binary,headless:true,pipe:true,ignoreDefaultArgs:['--hide-scrollbars'],waitForInitialPage:false,timeout:25000,protocolTimeout:25000,args:['--no-first-run','--disable-background-networking','--disable-sync']})}catch(e){console.log('Yandex startup retry',e.message)}
  }
  if(!browser)browser=await puppeteer.launch({executablePath:binary,browser:name==='firefox'?'firefox':'chrome',headless:true,waitForInitialPage:false,timeout:60000,args:name==='firefox'?[]:['--no-first-run','--disable-background-networking','--disable-sync','--no-default-browser-check']});
  console.log('Browser',await browser.version());
  await new Promise((resolve,reject)=>{blocker.once('error',reject);blocker.listen(18081,'127.0.0.1',resolve)});
  const first=await start(exe,['--serve']);
  assert.notEqual(first,18081);
  assert.throws(()=>execFileSync(exe,['--root',kit,'--check'],{timeout:8000}));
  p=await view();
  await p.waitForSelector('#createAuditUserBtn',{visible:true});
  assert.deepEqual(await invoke('audit_list_users'),[]);
  assert.match(await p.$eval('#adminSetupIntro',x=>x.textContent),/пустая база/);
  await p.screenshot({path:path.join(proof,'first.png'),fullPage:true});
  await input('#newAuditUserName','Администратор проверки');await input('#newAuditUserPin',pin);await input('#newAuditUserPinConfirm',pin);
  await click('#createAuditUserBtn');
  await p.waitForSelector('#auditUserError .ok');
  const [admin]=await invoke('audit_list_users');assert.equal(admin.role,'admin');
  assert.deepEqual(await invoke('production_list_projects'),[]);
  console.log('PASS clean desktop profile, admin via UI, busy port fallback',first);
  const template=await invoke('production_excel_template');
  const {snapshot}=await invoke('production_import_excel',{fileName:'Образец.xlsx',base64:template.base64});
  assert.equal(snapshot.stages.length,5);
  const save=await invoke('audit_save_snapshot',{snapshot,userId:admin.id,pin,comment:'Первое сохранение на ПК',evidence:null});
  const projectId=save.projectId;
  const load=()=>invoke('production_load_snapshot_by_id',{projectId});
  const saved=await load();
  assert.equal(saved.stages.length,5);
  assert.equal((await invoke('production_get_management_report',{snapshot:saved})).counts.total,5);
  const backup=await invoke('backup_create',{adminUserId:admin.id,adminPin:pin});
  assert(backup.valid);
  await invoke('network_logout');await p.close();p=null;
  await stop(true);
  blocker.close();
  assert.deepEqual(snapshotFiles(),original);
  for(const file of ['production-cycle.db','users.db','vault-key.dpapi'])assert(fs.statSync(path.join(data,file)).size>30);
  fs.mkdirSync(path.dirname(other));fs.copyFileSync(exe,other);
  const second=await start(other,[]);
  assert.equal(second,18081);
  execFileSync(exe,[],{cwd:kit,timeout:20000});
  assert.equal(JSON.parse(fs.readFileSync(runtime)).pid,child.pid);
  p=await view();await p.waitForSelector('#networkLoginModal.open');
  await input('#networkLoginUser',String(admin.id));await input('#networkLoginPin',pin);await click('#networkLoginBtn');
  await p.waitForSelector('#personalPinBtn',{visible:true});await dismiss();
  assert.deepEqual(await load(),saved);
  assert.equal((await invoke('audit_verify_log',{projectId:null,adminUserId:admin.id,adminPin:pin})).invalidEvents,0);
  console.log('PASS standalone copy, no switches, repeated launch, retained XLSX and signed project');
  await click('#localHelpOpen');await p.waitForSelector('#localHelp[open]');
  await click('#localHelp form button');await p.waitForSelector('#localHelp',{hidden:true});
  await click('#loadJsonBtn');await click('[data-open-project-id="'+projectId+'"]');
  await p.waitForFunction(n=>document.querySelector('#projectName').value===n,{},saved.project.name);
  await p.screenshot({path:path.join(proof,'project.png')});
  await click('#ganttTab');await p.waitForSelector('#ganttChart .gantt-bar');
  await click('#statisticsTab');await p.waitForSelector('#statisticsMount [data-action="settings"]:not([disabled])');
  await p.screenshot({path:path.join(proof,'statistics.png')});
  assert.deepEqual(outside,[]);assert.deepEqual(errors,[]);
  await invoke('network_logout');await p.close();p=null;await stop();
  assert.deepEqual(fs.readdirSync(path.dirname(other)),[path.basename(other)]);
  assert.deepEqual(snapshotFiles(),original);
  console.log('OFFLINE PASS profiles, Excel, backup, stats, Gantt, local-only requests, no files next to EXE');
  fs.writeFileSync(path.join(proof,'checks.json'),JSON.stringify({browser:await browser.version(),outside,errors,standalone:true,initialProfiles:0,initialProjects:0,savedStageCount:5,restartRetained:true,ports:[first,second]}));
}
run().catch(async err=>{
  console.error(err);
  if(p&&!p.isClosed())await p.screenshot({path:path.join(proof,'failure.png')}).catch(()=>{});
  process.exitCode=1;
}).finally(async()=>{
  if(blocker.listening)blocker.close();
  if(browser)await browser.close().catch(()=>{});
  await stop();
});
