'use strict';
const assert=require('node:assert/strict');
const fs=require('node:fs');
const path=require('node:path');

async function verifyTransfer({page, name, url, temp, root, proof, fill, click, call}) {
  const fixtures=process.env.CYCLE_QA_FIXTURES;
  await page.goto(url,{waitUntil:'domcontentloaded'});
  if (name==='chrome') {
    await fill(page,'#phrase','Incorrect fixture phrase');
    await Promise.all([page.waitForNavigation(),click(page,'form button')]);
    await page.waitForSelector('output[role=alert]');
    assert.equal(fs.existsSync(path.join(root,'server-data/vault-key.dpapi')),false);
    await fill(page,'#phrase','Previous fixture 837492');
    await Promise.all([page.waitForNavigation(),click(page,'form button')]);
  }
  await page.waitForSelector('#xdbFirstImport',{visible:true});
  await page.reload({waitUntil:'domcontentloaded'});
  await page.waitForSelector('#xdbFirstImport',{visible:true});
  assert.equal(await page.$('#phrase'),null);
  assert.ok(fs.statSync(path.join(root,'server-data/vault-key.dpapi')).size>32);
  await click(page,'#xdbFirstImport');
  await (await page.$('#xdbFile')).uploadFile(path.join(fixtures,'desktop.db'));
  await click(page,'#xdbInspect');
  await page.waitForSelector('[data-admin]');
  assert.equal(await page.$eval('#xdbPassLabel',e=>e.getClientRects().length),0);
  assert.match(await page.$eval('#xdbMapping',e=>e.textContent),/Профилей: 2 · Проектов: 3 · Этапов: 100/);
  await click(page,'[data-trust]');
  await fill(page,'#xdbPin','000000');
  await click(page,'#xdbGo');
  await page.waitForFunction(()=>document.querySelector('#xdbStatus').textContent.includes('Неверный PIN'));
  assert.equal((await call(page,'audit_list_users')).length,0);
  await fill(page,'#xdbPin','837492');
  await click(page,'#xdbGo');
  await page.waitForSelector('#networkLoginModal.open');
  const users=await call(page,'audit_list_users');
  assert.equal(users.length,2);
  const reviewer=users.find(u=>u.role==='reviewer');
  assert.equal(reviewer.keyFingerprint,fs.readFileSync(path.join(fixtures,'fingerprint.txt'),'utf8'));
  const admin=users.find(u=>u.role==='admin');
  await fill(page,'#networkLoginUser',String(admin.id));
  await fill(page,'#networkLoginPin','837492');
  await click(page,'#networkLoginBtn');
  await page.waitForSelector('#personalPinBtn',{visible:true});
  await page.waitForSelector('#importBtn:not([hidden])');
  const [fixtureProject]=await call(page,'production_list_projects');
  const scratch=await call(page,'production_load_snapshot_by_id',{projectId:fixtureProject.projectId});
  scratch.databaseId=null;
  scratch.baseRevision=null;
  scratch.project.name='Проверка истории удалённого проекта';
  scratch.project.orderNo='7186';
  const saved=await call(page,'audit_save_snapshot',{snapshot:scratch,userId:admin.id,pin:'837492',comment:'Проверка журнала',evidence:null});
  await call(page,'audit_delete_project',{projectId:saved.projectId,revision:saved.baseRevision,pin:'837492'});
  const journal=await call(page,'audit_list_events',{projectId:null});
  assert.ok(journal.some(event=>event.projectId===saved.projectId && event.eventType==='project_deleted'));
  assert.ok(!(await call(page,'production_list_projects')).some(project=>project.projectId===saved.projectId));
  const expected={displayName:reviewer.displayName,role:reviewer.role,active:reviewer.active,deleted:reviewer.deleted,keyFingerprint:reviewer.keyFingerprint};
  await page.waitForFunction(()=>document.querySelector('#sessionEnterprise').textContent==='Предприятие не назначено');
  await click(page,'#profilesBtn');
  await click(page,'[data-admin-user-edit="'+reviewer.id+'"]');
  await fill(page,'[data-user-field="enterprise"]','Тестовое предприятие');
  await fill(page,'[data-user-field="comment"]','Назначение площадки');
  await fill(page,'[data-user-field="admin-pin"]','837492');
  await click(page,'[data-user-action="save"]');
  await page.waitForFunction(()=>document.querySelector('[data-user-message].ok'));
  assert.equal((await call(page,'audit_list_users')).find(u=>u.id===reviewer.id).enterprise,'Тестовое предприятие');
  await require('./admin-directory.cjs').verifyAdminDirectory({page,name,url,admin,reviewer,call,click,proof});
  const backup=await call(page,'backup_create',{adminUserId:admin.id,adminPin:'837492'});
  assert.ok(backup.valid);
  assert.ok(fs.statSync(path.join(root,'server-data/users.db')).size>0);
  assert.notEqual(fs.readFileSync(path.join(root,'server-data/users.db')).subarray(0,16).toString(),'SQLite format 3\0');
  await call(page,'network_logout');
  await page.reload({waitUntil:'domcontentloaded'});
  await page.waitForSelector('#networkLoginModal.open');
  await fill(page,'#networkEnterprise','org:тестовое предприятие');
  assert.deepEqual(await page.$$eval('#networkLoginUser option',xs=>xs.map(x=>Number(x.value))),[reviewer.id]);
  await fill(page,'#networkNameSearch','Отсутствующий сотрудник');
  assert.equal(await page.$eval('#networkLoginBtn',e=>e.disabled),true);
  await fill(page,'#networkNameSearch',reviewer.displayName.slice(0,3).toLowerCase());
  assert.equal(await page.$eval('#networkLoginBtn',e=>e.disabled),false);
  await fill(page,'#networkEnterprise','');
  await fill(page,'#networkNameSearch','');
  assert.deepEqual(await page.$$eval('#networkLoginUser option',xs=>xs.map(x=>Number(x.value))),[admin.id]);
  await fill(page,'#networkEnterprise','org:тестовое предприятие');
  for(const width of [390,1366]){
    await page.setViewport({width,height:800,deviceScaleFactor:1});
    const fits=await page.$$eval('#networkLoginModal select,#networkNameSearch,#networkLoginBtn',xs=>xs.every(x=>{const r=x.getBoundingClientRect();return r.width>0 && r.left>=0 && r.right<=innerWidth+1;}));
    assert.ok(fits,'Login filters overflow at '+width);
    await page.screenshot({path:path.join(proof,name+'-login-'+width+'.png')});
  }
  await fill(page,'#networkLoginUser',String(reviewer.id));
  await fill(page,'#networkLoginPin','837492');
  await click(page,'#networkLoginBtn');
  await page.waitForSelector('#personalPinBtn',{visible:true});
  await page.waitForFunction(()=>document.querySelector('#sessionEnterprise').textContent==='Моё предприятие: Тестовое предприятие');
  assert.ok(await page.$eval('#importBtn',el=>el.hidden));
  await assert.rejects(call(page,'exchange_export',{passphrase:'Synthetic data 837492',pin:'837492'}),/администратор/);
  const timers=await call(page,'network_status');
  assert.ok(timers.idleRemaining>0 && timers.idleRemaining<=900 && timers.lifetimeRemaining<=28800);
  assert.equal(timers.pinLimits,undefined);
  if(name==='chrome'){
    const adminContext=await page.browser().createBrowserContext();
    try{
      const other=await adminContext.newPage();
      await other.goto(url,{waitUntil:'domcontentloaded'});
      await other.waitForFunction(()=>window.ProductionServer);
      await call(other,'network_login',{userId:admin.id,pin:'837492'});
      await call(other,'audit_admin_update_user',{input:{targetUserId:reviewer.id,displayName:reviewer.displayName,role:reviewer.role,active:true,expected,enterprise:'Вторая площадка',expectedEnterprise:'Тестовое предприятие',adminUserId:admin.id,adminPin:'837492',comment:'Перевод сотрудника'}});
      await page.waitForFunction(()=>document.querySelector('#sessionEnterprise').textContent==='Моё предприятие: Вторая площадка');
      await call(other,'network_logout');
    }finally{await adminContext.close();}
  }
  const projects=await call(page,'production_list_projects');
  assert.deepEqual(projects.map(p=>p.stageCount).sort((a,b)=>a-b),[15,34,51]);
  for(const project of projects){
    const snapshot=await call(page,'production_load_snapshot_by_id',{projectId:project.projectId});
    assert.equal(snapshot.stages.length,project.stageCount);
    assert.equal(snapshot.stages.filter(s=>s.parentUid==='S1').length,project.stageCount-1);
  }
  const snapshot=await call(page,'production_load_snapshot_by_id',{projectId:projects[0].projectId});
  snapshot.stages[0].comment='Проверка сохранения подписи';
  await call(page,'audit_save_snapshot',{snapshot,userId:reviewer.id,pin:'837492',comment:'Проверка переноса',evidence:null});
  const events=await call(page,'audit_list_events',{projectId:projects[0].projectId});
  assert.ok(events.some(e=>e.keyFingerprint===reviewer.keyFingerprint));
  await page.evaluate(()=>document.querySelector('#onboardingModal.open [data-close="onboardingModal"]')?.click());
  await click(page,'#loadJsonBtn');
  await page.waitForSelector('#projectsModal.open .project-list-row');
  await page.waitForFunction(()=>[...document.fonts].some(face=>face.family.includes('Golos Text') && face.status==='loaded'));
  // Allow a delayed first-login response to arrive while the catalogue is open.
  await new Promise(resolve=>setTimeout(resolve,700));
  assert.equal(await page.$eval('#onboardingModal',el=>el.classList.contains('open')),false);
  const widths=[1600,1366,1024,800,390];
  for (const width of widths) {
    await page.setViewport({width,height:800,deviceScaleFactor:1});
    await page.waitForFunction(w=>innerWidth===w,{},width);
    const state=await page.evaluate(()=>{
      const rows=[...document.querySelectorAll('#projectsList .project-list-row')];
      const head=document.querySelector('#projectsList .project-list-head');
      const x=e=>Math.round(e.getBoundingClientRect().left);
      const dialog=document.querySelector('#projectsModal .modal').getBoundingClientRect();
      const within=e=>{const r=e.getBoundingClientRect();return r.width>0&&r.x>=dialog.left-1&&r.right<=dialog.right+1};
      return {header:head.getBoundingClientRect().height>0,columns:[...head.children].map(x),
        rows:rows.map(r=>[...r.children].map(x)),controls:rows.every(r=>[...r.querySelectorAll('button')].every(within)),
        label:getComputedStyle(rows[0].querySelector('[data-label]'),'::before').content,
        dialogFits:dialog.left>=-1 && dialog.right<=document.documentElement.clientWidth+1};
    });
    assert.equal(state.rows.length,3);
    assert.ok(state.dialogFits && state.controls, name+' overflow at '+width+' '+JSON.stringify(state));
    if(width>960){
      assert.ok(state.header);
      assert.equal(new Set(state.columns).size,6);
      for(const row of state.rows)row.forEach((v,i)=>assert.ok(Math.abs(v-state.columns[i])<=2,name+' header misalignment '+width+' '+JSON.stringify(state)));
    }else{
      assert.equal(state.header,false);
      assert.ok(!['none','normal','""'].includes(state.label));
      assert.equal(new Set(state.rows[0]).size,width<=540?1:2);
    }
    await page.screenshot({path:path.join(proof,name+'-'+width+'.png')});
  }
  await click(page,'[data-close="projectsModal"]');
  await page.evaluate(()=>document.querySelector('#onboardingModal.open [data-close="onboardingModal"]')?.click());
  await click(page,'#statisticsTab');
  const chart=id=>'#statisticsMount section[data-widget="'+id+'"]';
  await page.waitForSelector(chart('enterpriseMix'),{visible:true});
  await fill(page,'#statisticsMount [data-filter="asOf"]','2027-01-01');
  const values=sel=>page.$$eval(sel,nodes=>nodes.map(n=>Number(n.textContent)));
  assert.deepEqual(await values(chart('overdueAge')+' .pc-age-bars b'),[0,100,0,0]);
  assert.deepEqual(await values(chart('projectReadiness')+' li b'),[3,0,0,0]);
  assert.deepEqual(await values(chart('enterpriseMix')+' .pc-mix-values b'),[0,0,100]);
  for(const width of [390,1366]){
    await page.setViewport({width,height:850,deviceScaleFactor:1});
    for(const id of ['projectReadiness','overdueAge','enterpriseMix']){
      const entry=await page.$(chart(id));
      const fits=await entry.evaluate(el=>[el,...el.querySelectorAll('.pc-ring,li b,li button')].every(n=>{const b=n.getBoundingClientRect();return b.width>0 && b.left>=-1 && b.right<=innerWidth+1}));
      assert.ok(fits,name+' chart overflow '+id+' '+width);
      await entry.evaluate(el=>el.scrollIntoView({block:'center'}));
      assert.equal(await page.$eval('#onboardingModal',el=>el.classList.contains('open')),false,'Registry guide covers '+id);
      const unobstructed=await entry.evaluate(el=>{
        const b=el.getBoundingClientRect(), y=Math.min(innerHeight-1,Math.max(0,b.top)+Math.min(32,b.height/2));
        return el.contains(document.elementFromPoint(b.left+b.width/2,y));
      });
      assert.ok(unobstructed,'Chart is covered: '+id+' '+width);
      await entry.screenshot({path:path.join(proof,name+'-'+id+'-'+width+'.png')});
    }
  }
  await click(page,chart('enterpriseMix')+' [data-action="filter-group"]');
  assert.equal(await page.$eval('#statisticsMount [data-filter="enterprise"]',n=>n.value),'Площадка');
  await click(page,'#statisticsMount [data-action="settings"]');
  await click(page,'#statisticsMount [data-widget-toggle="overdueAge"]');
  await click(page,'#statisticsMount [data-action="save-settings"]');
  await page.waitForSelector('#statisticsMount [data-action="settings"]');
  await page.reload({waitUntil:'domcontentloaded'});
  await page.waitForSelector('#personalPinBtn',{visible:true});
  await click(page,'#statisticsTab');
  await page.waitForSelector('#statisticsMount [data-action="settings"]:not([disabled])');
  assert.equal(await page.$(chart('overdueAge')),null);
  assert.ok(await page.$(chart('enterpriseMix')));
  if(name==='edge')await require('./gantt-paper.cjs').verifyEdgePrint({page,proof,projects,click,fill});
  await require('./project-sync.cjs').verifySync({page,root,temp,name,fixtures,call,fill,click,admin,url});
  if(name==='chrome')await require('./session-return.cjs').verifySessionReturn({page,url,reviewer,admin,fill,click});
  const result={completedFromFile:3,completedWithAdminReview:1,completedWithValidEvidence:3,allVisibleAfterToggle:52,edgeNativePrint:name==='edge',adminProjectSync:true,adminDirectory:true,liveOnlineTransitions:true,retainedDeletedProjectHistory:true,sessionReturn:name==='chrome',browser:name, version:process.env['PC_'+name.toUpperCase()+'_VERSION'], widths, profiles:2, stages:[51,34,15],dashboardCharts:3,chartWidths:[390,1366],chartPreferencesSaved:true,employeeEnterprise:true,liveReassignment:name==="chrome",signed:true,enterpriseFilter:true,encryptedProfiles:true,loginWidths:[390,1366],legacyTransition:name==='chrome'};
  fs.writeFileSync(path.join(proof,name+'-transfer.json'),JSON.stringify(result,null,2));
  console.log('BROWSER PASS '+JSON.stringify(result));
}
module.exports={verifyTransfer};
