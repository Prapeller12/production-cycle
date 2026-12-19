'use strict';
// Both packaged Windows binaries, two independent stores, three real browser engines/brands.
const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const {spawn,execFileSync}=require('node:child_process');
const {setTimeout:delay}=require('node:timers/promises');
const [web,test,fixtures]=process.argv.slice(2);
const machines=[{root:web,bin:'production-cycle-server.exe',port:8080,data:'server-data'},
  {root:test,bin:'ProductionCycle-Test.exe',port:18080,data:'test-data',personal:true}];
const pin='837492',browsers=[],errors=[];
const call=(page,name,args={})=>page.evaluate((n,a)=>window.ProductionServer.invoke(n,a),name,args);
const click=async(p,s)=>{await p.waitForSelector(s,{visible:true});await p.$eval(s,e=>e.click())};
async function start(m,manual=false){
  m.exe=path.join(m.root,m.bin);m.url='http://127.0.0.1:'+m.port;
  m.server=spawn(m.exe,manual?[]:['--serve'],{stdio:'ignore',cwd:m.root});
  for(let n=0;n<120;n++){
    if(m.server.exitCode!==null)throw Error(m.bin+' exited '+m.server.exitCode);
    try{if((await fetch(m.url+'/health')).ok){
      execFileSync(m.exe,['--check'],{timeout:15000});
      return;
    }}catch{}
    await delay(200);
  }
  throw Error(m.bin+' is not ready');
}
async function stop(m){
  if(!m.server||m.server.exitCode!==null)return;
  if(m.personal)execFileSync(process.env.ComSpec,['/d','/c','Stop-Test.cmd'],{cwd:m.root,timeout:15000});
  else execFileSync(m.exe,['--stop'],{timeout:15000});
  for(let n=0;n<100&&m.server.exitCode===null;n++)await delay(100);
  assert.equal(m.server.exitCode,0,m.bin+' clean stop');
}
async function assets(m){
  for(const file of ['browser.html','browser-app.js']){
    const res=await fetch(m.url+'/'+file);
    assert.equal(res.status,200);
    const actual=await res.text(),expected=fs.readFileSync(path.join(web,'frontend',file),'utf8');
    const prefix=file.endsWith('.js')?'window.__PRODUCTION_SERVER__={enabled:true,offline:false,testEdition:'+!!m.personal+'};\n':'';
    assert.ok(actual===prefix+expected,'Resource mismatch: '+file);
  }
  assert(!fs.existsSync(path.join(test,'frontend')));
  assert(!fs.existsSync(path.join(test,'server-data')));
  assert(!fs.existsSync(path.join(web,'test-data')));
}
async function page(browser,m){
  const p=await browser.newPage();
  p.on('pageerror',e=>errors.push(String(e.message||e)));
  await p.goto(m.url,{waitUntil:'domcontentloaded'});
  await p.waitForFunction(()=>!!window.ProductionServer);
  assert.equal(await p.$eval('#testEditionNotice',e=>!e.hidden),!!m.personal);
  return p;
}
async function login(p,id){
  await p.waitForSelector('#networkLoginModal.open');
  await p.evaluate((id,pin)=>{
    const el=document.querySelector('#networkLoginUser');
    el.value=String(id); el.dispatchEvent(new Event('change',{bubbles:true}));
    document.querySelector('#networkLoginPin').value=pin;
    document.querySelector('#networkLoginBtn').click();
  },id,pin);
  await p.waitForSelector('#personalPinBtn',{visible:true});
  assert.equal((await call(p,'network_status')).userId,id);
}
async function exercise(m){
  console.log(m.bin,'empty setup and bootstrap');
  const lead=await page(browsers[0],m);
  await lead.waitForSelector('#xdbFirstImport',{visible:true});
  assert.equal((await call(lead,'audit_list_users')).length,0);
  const payload={passphrase:'',data:fs.readFileSync(path.join(fixtures,'desktop.db')).toString('base64')};
  const plan=await call(lead,'exchange_bootstrap_preview',payload);
  await call(lead,'exchange_bootstrap_commit',{...payload,adminId:plan.admins[0].id,trust:true,token:plan.token,pin});
  await call(lead,'network_logout');
  await lead.reload({waitUntil:'domcontentloaded'});
  await lead.waitForSelector('#networkLoginModal.open');
  const profiles=await call(lead,'audit_list_users');
  const admin=profiles.find(x=>x.role==='admin'),reviewer=profiles.find(x=>x.role==='reviewer');
  const editor=await page(browsers[1],m),observer=await page(browsers[2],m);
  await Promise.all([login(lead,admin.id),login(editor,reviewer.id),login(observer,reviewer.id)]);
  const again=await page(browsers[0],m);
  await again.waitForSelector('#personalPinBtn',{visible:true});
  const status=await call(again,'network_status');
  assert.equal(status.occupied,3);assert.equal(status.maximum,15);assert.equal(status.userId,admin.id);
  assert.deepEqual(status.onlineUserIds.sort(),[admin.id,reviewer.id].sort());
  await assert.rejects(call(editor,'audit_admin_directory'),/администратор/);
  const projects=await call(lead,'production_list_projects');
  assert.deepEqual(projects.map(x=>x.stageCount).sort((a,b)=>a-b),[15,34,51]);
  const projectId=projects[0].projectId;
  const load=p=>call(p,'production_load_snapshot_by_id',{projectId});
  const initial=await load(lead);
  assert.ok(initial.baseRevision);
  console.log(m.bin,'3 sessions, 2 online profiles, fourth tab free. Opening saved project');
  await lead.bringToFront();
  await delay(650);
  await lead.evaluate(()=>document.querySelector('#onboardingModal.open [data-close="onboardingModal"]')?.click());
  await click(lead,'#loadJsonBtn');
  await click(lead,'[data-open-project-id="'+projectId+'"]');
  await lead.waitForFunction(name=>document.querySelector('#projectName').value===name,{},initial.project.name);
  const draft=(p,name)=>p.evaluate(async(snapshot,owner,name)=>{
    const b=window.Production.backend,state=b.fromSnapshot(snapshot);
    state.project.name=name;
    await b.networkSaveDraft(state,owner);
  },initial,admin.id,name);
  await Promise.all([draft(lead,'Первый'),draft(again,'Второй')]);
  const dir=path.join(m.root,m.data,'drafts',String(admin.id));
  const names=fs.readdirSync(dir,{recursive:true}).map(x=>path.basename(x)).filter(x=>x.startsWith(projectId+'-')&&x.endsWith('.json'));
  assert.equal(new Set(names).size,2);
  await lead.$eval('#projectName',e=>{e.value='Черновик администратора';for(const t of ['input','change'])e.dispatchEvent(new Event(t,{bubbles:true}))});
  const watch=()=>call(lead,'network_status',{watchProjectId:projectId});
  assert.equal((await watch()).currentRevision,initial.baseRevision);
  const updated=await load(editor);
  updated.stages[0].comment=m.personal?'TEST only':'SERVER only';
  const save=(p,snapshot,userId)=>call(p,'audit_save_snapshot',{snapshot,userId,pin,comment:'Проверка совместной работы',evidence:null});
  await save(editor,updated,reviewer.id);
  assert.notEqual((await watch()).currentRevision,initial.baseRevision);
  const stale=structuredClone(initial);stale.stages[1].comment='Устаревшее изменение';
  await assert.rejects(save(lead,stale,admin.id),/Проект изменён/);
  assert.equal((await load(observer)).stages[0].comment,updated.stages[0].comment);
  console.log(m.bin,'old revision rejected, checking UI protection');
  await lead.waitForSelector('#projectVersionNotice',{visible:true});
  assert.match(await lead.$eval('#projectVersionText',el=>el.textContent),/Ваши правки/);
  lead.once('dialog',d=>d.dismiss());
  await click(lead,'#refreshProjectVersion');
  assert.equal(await lead.$eval('#projectName',e=>e.value),'Черновик администратора');
  lead.once('dialog',d=>d.accept());
  await click(lead,'#refreshProjectVersion');
  await lead.waitForSelector('#projectVersionNotice',{hidden:true});
  assert.equal(await lead.$eval('#projectName',e=>e.value),initial.project.name);
  await call(editor,'network_logout');
  assert.ok((await watch()).onlineUserIds.includes(reviewer.id));
  await call(observer,'network_logout');
  assert.equal((await watch()).occupied,1);
  assert.deepEqual((await watch()).onlineUserIds,[admin.id]);
  assert.equal((await call(lead,'audit_verify_log',{projectId:null,adminUserId:admin.id,adminPin:pin})).invalidEvents,0);
  for(const p of [editor,observer,again])await p.close();
  m.lead=lead;m.projectId=projectId;m.userId=admin.id;
  m.saved=await load(lead);
  assert.equal(m.saved.stages[0].comment,updated.stages[0].comment);
  console.log(m.bin,'PASS: drafts, conflict, discard confirmation, presence and audit');
}
async function verifySaved(m){
  const loaded=await call(m.lead,'production_load_snapshot_by_id',{projectId:m.projectId});
  assert.deepEqual(loaded,m.saved);
}
async function run(){
  const puppeteer=await import('puppeteer-core');
  assert(!fs.existsSync(path.join(test,'test-data')));
  for(const m of machines){await start(m);await assets(m)}
  assert.throws(()=>execFileSync(machines[1].exe,['--root',web,'--check'],{timeout:10000}));
  for(const name of ['edge','chrome','firefox']){
    const browser=await puppeteer.launch({browser:name==='firefox'?'firefox':'chrome',executablePath:process.env['PC_'+name.toUpperCase()],headless:true,timeout:65000,args:name==='firefox'?[]:['--no-first-run','--no-default-browser-check','--disable-background-networking','--disable-sync']});
    browsers.push(browser);console.log(name,await browser.version());
  }
  for(const m of machines)await exercise(m);
  for(const m of machines)await verifySaved(m);
  for(const m of machines){
    await call(m.lead,'network_logout');await m.lead.close();await stop(m);
    await start(m,!!m.personal);
    m.lead=await page(browsers[0],m);
    await login(m.lead,m.userId);await verifySaved(m);
    await call(m.lead,'network_logout');await m.lead.close();
    console.log(m.bin,'PASS: stopped, restarted, signed changes retained');
  }
  assert.deepEqual(errors,[]);
  console.log('MULTI PASS: both packaged programs, identical resources, independent data, three simultaneous browsers');
}
run().catch(e=>{console.error(e);process.exitCode=1}).finally(async()=>{
  for(const b of browsers)await b.close().catch(()=>{});
  for(const m of machines)await stop(m);
});
