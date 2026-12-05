// Exercise the shipped EXE and its real unlock dialog using disposable projects and keys.
const {chromium}=require('playwright'), fs=require('node:fs'), path=require('node:path'), os=require('node:os');
const {spawn,execFileSync}=require('node:child_process'), net=require('node:net'), assert=require('node:assert/strict');
const pause=n=>new Promise(r=>setTimeout(r,n));
async function until(f,title,ms=150000){const end=Date.now()+ms;while(Date.now()<end){const x=await f();if(x)return x;await pause(200)}throw Error('Timeout: '+title)}
async function port(){const server=net.createServer();await new Promise(r=>server.listen(0,'127.0.0.1',r));const p=server.address().port;await new Promise(r=>server.close(r));return p}
const [root,mode,work]=process.argv.slice(2),isShared=mode==='shared',pin='729418',pass='QAFileTransfer729418';
const run=async()=>{
 const p=await port();const secret=process.env.PC_TEST_WINDOW_PHRASE || 'AQPrivateStore'+Math.random().toString(36).slice(2);
 const report=path.join(work,mode+'-startup.json');
 const child=spawn(path.join(root,'production-cycle.exe'),['--smoke-test','--external-ui-test',...(isShared||mode==='personal'?[]:['--offline-workstation'])],{cwd:os.tmpdir(),env:{...process.env,PRODUCTION_CYCLE_LAUNCH_STATUS:report,PRODUCTION_CYCLE_STARTUP_REPORT:report,PRODUCTION_CYCLE_SMOKE_BROWSER_ARGS:'--remote-debugging-port='+p+' --disable-backgrounding-occluded-windows --disable-renderer-backgrounding --disable-background-timer-throttling'}});
 const unlock=spawn('powershell.exe',['-NoProfile','-STA','-ExecutionPolicy','Bypass','-File',path.join(__dirname,'unlock-test-window.ps1')],{env:{...process.env,PC_TEST_WINDOW_PHRASE:secret},stdio:'inherit'});
 const unlockExit=new Promise(r=>unlock.on('exit',r));
 let browser,page;
 try{
  assert.equal(await unlockExit,0,'unlock dialog');console.log('Native unlock submitted: '+mode);
  await until(async()=>{try{return (await fetch('http://127.0.0.1:'+p+'/json/version',{signal:AbortSignal.timeout(1000)})).ok}catch{return false}},'WebView2 port');console.log('Packaged WebView connected: '+mode);
  browser=await chromium.connectOverCDP('http://127.0.0.1:'+p);
  page=await until(()=>browser.contexts()[0]?.pages().find(x=>x.url().includes('production.localhost')||x.url().includes('production://localhost')),'native page');
  page.setDefaultTimeout(35000);page.setDefaultNavigationTimeout(35000);
  const realViewport=await page.evaluate(()=>({width:innerWidth,height:innerHeight}));
  // First login opens an asynchronous onboarding modal for each new profile.
  await page.addLocatorHandler(page.locator('#onboardingModal.open'), async modal=>{
    await modal.locator('[data-close="onboardingModal"]').first().click({force:true});
  });
  await page.waitForFunction(()=>window.ProductionDbExchange && window.__TAURI__?.core?.invoke);
  assert.equal(await page.evaluate(()=>Boolean(window.ProductionShared)),isShared);
  if(mode==='seed'){
    await page.locator('#xdbFirstImport').click();
    await page.locator('#xdbFile').setInputFiles(path.join(work,'roundtrip.pcdb'));
    await page.locator('#xdbPass').fill(pass);await page.locator('#xdbInspect').click();
    await page.locator('[data-admin]').waitFor();await page.locator('[data-trust]').check();
    await page.locator('#xdbPin').fill('000000');await page.locator('#xdbGo').click();
    await page.waitForFunction(()=>document.querySelector('#xdbStatus').textContent.includes('Неверный PIN'));
    assert.equal(await page.evaluate(async()=>(await window.__TAURI__.core.invoke('audit_list_users')).length),0);
    await page.locator('#xdbPin').fill(pin);await page.locator('#xdbGo').click();
    await page.locator('#networkLoginModal.open').waitFor();
    const people=await page.evaluate(()=>window.__TAURI__.core.invoke('audit_list_users'));
    const reviewer=people.find(u=>u.displayName==='Контролёр актов');
    assert.equal(reviewer.keyFingerprint,fs.readFileSync(path.join(work,'reviewer-fingerprint.txt'),'utf8'));
    await page.locator('#networkLoginUser').selectOption(String(reviewer.id));
    await page.locator('#networkLoginPin').fill('682073');await page.locator('#networkLoginBtn').click();
    await page.locator('#personalPinBtn').waitFor({state:'visible'});
    const proof=await page.evaluate(async id=>{
      const call=(n,a)=>window.__TAURI__.core.invoke(n,a),rows=await call('production_list_projects');
      const projectId=rows[0].projectId,snapshot=await call('production_load_snapshot_by_id',{projectId});
      snapshot.stages.find(s=>s.uid==='ui-stage').comment='Изменено на новом компьютере';
      const saved=await call('audit_save_snapshot',{snapshot,userId:id,pin:'682073',comment:'Подпись после переноса',evidence:null});
      const events=await call('audit_list_events',{projectId});
      return {signed:events.find(e=>e.eventId===saved.changeEventId),act:events.find(e=>e.evidenceReference==='Акт №707')};
    },reviewer.id);
    assert.equal(proof.signed?.keyFingerprint,reviewer.keyFingerprint);
    assert.equal(proof.signed?.actorName,'Контролёр актов');
    assert.equal(proof.act?.comment,'Подписанные реквизиты');
    console.log('Empty workstation restored: wrong administrator PIN rolled back. Original reviewer logged in and signed with the original key; signed act retained.');
    return;
  }
  await page.locator('#newAuditUserName').waitFor({state:'visible'});
  await page.locator('#newAuditUserName').fill('Испытатель');
  await page.locator('#newAuditUserPin').fill(pin);
  await page.locator('#newAuditUserPinConfirm').fill(pin);
  await page.locator('#createAuditUserBtn').click();
  await page.locator('#personalPinBtn').waitFor({state:'visible'});
  await page.waitForFunction(()=>document.querySelector('#auditUserError .ok')?.textContent.includes('Испытатель'));
  if(!isShared){
    const originalFingerprint=await page.evaluate(async pin=>{
      const call=(n,a)=>window.__TAURI__.core.invoke(n,a);
      const user=(await call('audit_list_users'))[0];
      const reviewer=await call('audit_create_user',{input:{displayName:'Контролёр актов',pin:'682073',role:'reviewer',adminUserId:user.id,adminPin:pin}});
      const first={uid:'ui-stage',seq:1,sort:1,parentUid:null,title:'Контроль',executor:'Сборка',addressees:'ОТК',start:'2026-12-01',deadline:'2026-12-15',status:'new',comment:''};
      const second={...first,uid:'ui-done',seq:2,sort:2,title:'Приёмка',status:'done'};
      await call('audit_save_snapshot',{snapshot:{project:{name:'Проверка обмена',orderNo:'005',initiator:'Цех',executor:'ОТК',enterprise:'Завод',start:'2026-12-01',deadline:'2026-12-31'},stages:[first,second],nextSeq:3},userId:user.id,pin,comment:'Испытание',evidence:{documentType:'Акт приёмки',documentReference:'Акт №707',comment:'Подписанные реквизиты',stageUids:['ui-done']}});
      return reviewer.keyFingerprint;
    },pin);
    fs.writeFileSync(path.join(work,'reviewer-fingerprint.txt'),originalFingerprint);
    if(mode==='personal')await require('./personal-window.cjs')(page,root,work,pin);
  }
  await page.reload();await page.waitForFunction(()=>window.ProductionDbExchange && document.querySelector('#importBtn') && !document.querySelector('#networkLoginModal')?.classList.contains('open'));
  // Dismiss the optional first-login guide if opened. Use the public menu event.
  await page.evaluate(()=>{document.querySelector('#onboardingModal.open [data-close="onboardingModal"]')?.click();document.querySelector('details.more-actions').open=true;document.querySelector('#importBtn').click()});
  await page.locator('#exchangeDbModal.open').waitFor();
  if(!isShared){
    if(process.env.PC_COMPARE_DIR){
      await require('./browser-parity/layout.cjs').layout(page,'native',process.env.PC_COMPARE_DIR);
      await page.setViewportSize(realViewport);
      console.log('Native transfer dialog captured at four viewport sizes.');
    }
    assert.equal(await page.locator('#xdbExportPane select,#xdbExportPane input').count(),0);
    assert.equal(await page.locator('#xdbGo').innerText(),'Скачать базу');
    await page.locator('#xdbPass').fill(pass);await page.locator('#xdbPin').fill(pin);await page.locator('#xdbGo').click();
    await page.waitForFunction(()=>document.querySelector('#xdbStatus').textContent.includes('.pcdb'));
    const f=(await page.locator('#xdbStatus').innerText()).trim().split('\n').at(-1);assert.ok(fs.existsSync(f));fs.copyFileSync(f,path.join(work,'roundtrip.pcdb'));
    assert.notEqual(fs.readFileSync(f).subarray(0,16).toString(),'SQLite format 3\0');
  }else{
    await page.locator('#xdbImportTab').click();await page.locator('#xdbFile').setInputFiles(path.join(work,'roundtrip.pcdb'));
    await page.locator('#xdbPass').fill(pass);await page.locator('#xdbInspect').click();
    await page.locator('#xdbMapping [data-trust]').check();await page.locator('#xdbMapping [data-profiles]').check();
    await page.locator('#xdbPlan').click();await page.waitForFunction(()=>document.querySelector('#xdbPlanRows').childElementCount>0);
    await page.locator('#xdbPin').fill(pin);await page.locator('#xdbComment').fill('Подтверждаю тестовый перенос');await page.locator('#xdbGo').click();
    await page.waitForFunction(()=>document.querySelector('#xdbStatus').textContent.includes('Приём записан'));
    const projects=await page.evaluate(()=>window.__TAURI__.core.invoke('production_list_projects'));assert.equal(projects.length,1);assert.equal(projects[0].stageCount,2);
    const acts=await page.evaluate(id=>window.__TAURI__.core.invoke('audit_list_events',{projectId:id}),projects[0].projectId);assert.ok(acts.some(e=>e.evidenceReference==='Акт №707'));
    assert.notEqual(fs.readFileSync(path.join(root,'shared/database/production-cycle.db')).subarray(0,16).toString(),'SQLite format 3\0');
  }
  if(!isShared){
    await page.locator('#exchangeDbModal [data-close="exchangeDbModal"]').first().click();
    if(process.env.PC_COMPARE_DIR){
      await page.locator('#loadJsonBtn').click();
      await page.locator('[data-open-project-id]').first().click();
      await page.waitForFunction(()=>document.querySelector('#projectName').value==='Проверка обмена');
      await require('./browser-parity/views.cjs').compareViews(page,'native',process.env.PC_COMPARE_DIR);
      await page.setViewportSize(realViewport);
      console.log('Four native workspaces captured.');
    }
    await page.locator('#profilesBtn').click();
    await page.locator('#createUserDetails summary').click();
    async function create(name,role,newPin){
      await page.locator('#newAuditUserName').fill(name);
      await page.locator('#newAuditUserRole').selectOption(role);
      await page.locator('#newAuditUserPin').fill(newPin);
      await page.locator('#newAuditUserPinConfirm').fill(newPin);
      await page.locator('#authorizingUserPin').fill(pin);
      await page.locator('#createAuditUserBtn').click();
      await page.waitForFunction(name=>document.querySelector('#auditUserError .ok')?.textContent.includes(name),name);
    }
    await create('Второй администратор QA','admin','847591');
    await create('Руководитель QA','project_manager','159374');
    const list=()=>page.evaluate(()=>window.__TAURI__.core.invoke('audit_list_users'));
    const [owner,worker]=await list().then(users=>[users.find(u=>u.displayName==='Испытатель'),users.find(u=>u.displayName==='Руководитель QA')]);
    const login=(userId,pass)=>page.evaluate(async({userId,pass})=>{
      await window.__TAURI__.core.invoke('local_logout');
      return window.__TAURI__.core.invoke('local_login',{userId,pin:pass});
    },{userId,pass});
    async function reloadActive(){
      await page.reload();
      await page.locator('#personalPinBtn').waitFor({state:'visible'});
      await page.evaluate(()=>document.querySelector('#onboardingModal.open [data-close="onboardingModal"]')?.click());
    }
    await login(worker.id,'159374');await reloadActive();
    await page.locator('#personalPinBtn').click();
    await page.locator('#currentPersonalPin').fill('159374');
    await page.locator('#newPersonalPin').fill('573291');
    await page.locator('#repeatPersonalPin').fill('573291');
    await page.locator('#savePersonalPinBtn').click();
    await page.locator('#personalPinModal').waitFor({state:'hidden'});
    await assert.rejects(login(worker.id,'159374'));
    await login(worker.id,'573291');await reloadActive();
    await page.locator('#profilesBtn').click();
    await page.locator('#createUserDetails').waitFor({state:'hidden'});
    await assert.rejects(page.evaluate(({userId,pin})=>window.__TAURI__.core.invoke('audit_create_user',{input:{displayName:'Недопустимый QA',role:'project_manager',pin,adminUserId:userId,adminPin:pin}}),{userId:worker.id,pin:'573291'}));
    await login(owner.id,pin);await reloadActive();
    await page.locator('#profilesBtn').click();
    await page.locator('[data-admin-user-edit="'+worker.id+'"]').click();
    await page.locator('[data-user-action="delete"]').click();
    await page.locator('[data-user-field="comment"]').fill('Проверка удаления');
    await page.locator('[data-user-field="admin-pin"]').fill(pin);
    await page.locator('[data-user-form="delete"] button[type=submit]').click();
    await page.waitForFunction(()=>document.querySelector('#adminUserManagement .notice.ok')?.textContent.includes('Профиль удалён'));
    await assert.rejects(login(worker.id,'573291'));
    const removed=(await list()).find(u=>u.id===worker.id);
    assert.ok(removed.deleted&&!removed.active&&removed.keyFingerprint===worker.keyFingerprint);
    await login(owner.id,pin);await reloadActive();
    await page.evaluate(()=>{document.querySelector('details.more-actions').open=true;document.querySelector('#demoBtn').click()});
    await page.locator('#treeBody [data-stage-uid="d4"]').waitFor();
    await page.locator('#hideDependentStages').check();
    assert.equal(await page.locator('#treeBody [data-stage-uid="d4"]').count(),0);
    assert.equal(await page.locator('#treeBody [data-stage-uid="d3"]').count(),1);
    assert.equal(await page.locator('#treeBody tr.root').count(),1);
    await page.locator('#ganttTab').click();
    assert.ok(await page.locator('#ganttHideDependentStages').isChecked());
    assert.doesNotMatch(await page.locator('#ganttChart').innerText(),/Блок управления/);
    await page.locator('#ganttHideDependentStages').uncheck();
    assert.match(await page.locator('#ganttChart').innerText(),/Блок управления/);
    console.log('Native profiles, personal PIN, signed removal and dependent-stage visibility passed.');
  }else{
    const status=await page.evaluate(()=>window.__TAURI__.core.invoke('local_status'));
    assert.equal(status.maximum,15);
    await page.locator('#exchangeDbModal [data-close="exchangeDbModal"]').first().click();
    await page.locator('#loadJsonBtn').click();
    const row=page.locator('[data-open-project-id]').first();
    const id=Number(await row.getAttribute('data-open-project-id'));
    await row.click();
    await page.locator('#projectsModal').waitFor({state:'hidden'});
    assert.equal(await page.locator('#projectName').inputValue(),'Проверка обмена');
    await page.locator('#loadJsonBtn').click();
    await page.locator('[data-delete-project-id="'+id+'"]').click();
    const deletion=page.locator('[data-project-delete-form]');
    await deletion.locator('input[name=pin]').fill('000000');
    await deletion.locator('button[type=submit]').click();
    await page.locator('#catalogNotice.err').waitFor();
    await deletion.locator('input[name=pin]').fill(pin);
    await deletion.locator('button[type=submit]').click();
    await page.waitForFunction(()=>document.querySelector('#catalogNotice.ok')?.textContent.includes('удалён'));
    assert.equal(await page.locator('[data-open-project-id="'+id+'"]').count(),0);
    assert.equal(await page.locator('#projectName').inputValue(),'');
    const audit=await page.evaluate(async id=>{
      const api=window.__TAURI__.core;
      return {project:await api.invoke('production_load_snapshot_by_id',{projectId:id}),events:await api.invoke('audit_list_events',{projectId:id})};
    },id);
    assert.equal(audit.project,null);
    assert.equal(audit.events[0].eventType,'project_deleted');
    assert.ok(audit.events.some(e=>e.eventType==='database_exchange'));
    console.log('Native administrator deleted an open project without completing its stages; audit retained.');
  }
  console.log('Packaged Windows UI passed: '+mode);
 }catch(e){
  if(page && process.env.PC_COMPARE_DIR)await page.screenshot({path:path.join(process.env.PC_COMPARE_DIR,'native-error.png'),timeout:6000}).catch(()=>{});
  if(fs.existsSync(report))console.error(fs.readFileSync(report,'utf8'));
  if(page)console.error(await page.evaluate(()=>({status:document.querySelector('#xdbStatus')?.textContent,modal:[...document.querySelectorAll('.modal.open')].map(x=>x.id),page:location.href})).catch(()=>null));throw e;
 }finally{
  if(page){try{await page.evaluate(()=>window.__TAURI__.core.invoke('local_logout'))}catch{}}
  if(browser)await browser.close();
  // Runner is single-use and contains only the application processes started by this test.
  try{execFileSync('taskkill',['/T','/F','/IM','production-cycle.exe'],{stdio:'ignore'})}catch{}
  if(!child.killed)child.kill();if(!unlock.killed)unlock.kill()
 }
};run().catch(e=>{console.error(e);process.exitCode=1});
