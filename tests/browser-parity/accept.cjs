'use strict';
const fs=require('node:fs'),path=require('node:path'),net=require('node:net'),assert=require('node:assert/strict'),{spawn,execFileSync}=require('node:child_process');
const {layout,screens}=require('./layout.cjs');
const tls=require('./https-utils.cjs');
const [stage,temp,proof,selectedBrowser]=process.argv.slice(2), sleep=ms=>new Promise(r=>setTimeout(r,ms));
const source=path.join(temp,'roundtrip.pcdb'),filePass='QAFileTransfer729418',adminPin='729418',reviewPin='682073';
const transferFixture=process.env.CYCLE_QA_FIXTURES;
const fingerprint=transferFixture ? null : fs.readFileSync(path.join(temp,'reviewer-fingerprint.txt'),'utf8');
async function freePort(){const s=net.createServer();await new Promise(r=>s.listen(0,'127.0.0.1',r));const p=s.address().port;await new Promise(r=>s.close(r));return p}
async function until(f,msg){const end=Date.now()+60000;while(Date.now()<end){if(await f())return;await sleep(120)}throw Error(msg)}
async function fill(page,selector,value){
  await page.waitForSelector(selector);
  await page.evaluate((s,v)=>{const el=document.querySelector(s);el.value=v;el.dispatchEvent(new Event('input',{bubbles:true}));el.dispatchEvent(new Event('change',{bubbles:true}));},selector,value);
}
async function click(page,selector){
  await page.waitForSelector(selector);
  await page.evaluate(s=>{const el=document.querySelector(s);if(el.disabled)throw Error('Disabled '+el.id);el.click();},selector);
}
async function completeDownload(directory,match,expected){
  let lastSize=-1,finished;
  await until(()=>{
    const entries=fs.readdirSync(directory);
    const name=entries.find(match);
    if(!name||entries.some(s=>s.endsWith('.part')||s.endsWith('.crdownload')))return false;
    const file=path.join(directory,name),size=fs.statSync(file).size;
    if(size>0&&(!expected||size===expected)&&size===lastSize){finished=file;return true}
    lastSize=size;return false;
  },'Browser did not finish saving the requested file');
  return fs.readFileSync(finished);
}
async function openExchange(page){await page.evaluate(()=>{document.querySelector('#onboardingModal.open [data-close="onboardingModal"]')?.click();document.querySelector('details.more-actions').open=true;document.querySelector('#importBtn').click()});await page.waitForSelector('#exchangeDbModal.open');}
const call=(page,name,args={})=>page.evaluate((n,a)=>window.ProductionServer.invoke(n,a),name,args);
async function run(name,binary,puppeteer){
  const root=path.join(temp,'work-'+name),port=await freePort(),url='https://127.0.0.1:'+port;
  fs.cpSync(stage,root,{recursive:true});const settings=path.join(root,'config/server.json'),conf=JSON.parse(fs.readFileSync(settings,'utf8'));conf.listen='127.0.0.1:'+port;conf.publicUrl=url;conf.tls=true;fs.writeFileSync(settings,JSON.stringify(conf));
  if(transferFixture && name==='chrome'){
    fs.mkdirSync(path.join(root,'server-data'),{recursive:true});
    fs.copyFileSync(path.join(transferFixture,'prior.db'),path.join(root,'server-data/production-cycle.db'));
  }
  const trust=tls.prepare(root);
  const exe=path.join(root,'production-cycle-server.exe'),host=spawn(exe,['--root',root,'--serve'],{stdio:['ignore','pipe','pipe']});
  let startup='';host.stdout.on('data',s=>startup+=s);host.stderr.on('data',s=>startup+=s);
  let browser,page,step='start',errors=[],requests=[],downloadBytes=0,displayMode='window';
  try{
    await until(async()=>{if(host.exitCode!==null)throw Error('Host stopped '+startup);try{return (await tls.request(url+'/health',trust.pem)).status===200}catch{return false}},'Server did not start '+startup);
    const downloadDir=path.join(temp,'downloads-'+name);fs.mkdirSync(downloadDir,{recursive:true});
    if(name==='yandex'){
      try{browser=await require('./yandex.cjs').launchYandexWindow(puppeteer,binary,temp,downloadDir,url)}
      catch(error){displayMode='headless';console.log('Yandex window automation: '+error.message+' Checking the installed browser in headless mode.')}
      if(!browser){
        try{
          browser=await puppeteer.launch({browser:'chrome',executablePath:binary,headless:true,pipe:true,ignoreDefaultArgs:['--hide-scrollbars'],waitForInitialPage:false,timeout:25000,protocolTimeout:25000,downloadBehavior:{policy:'allow',downloadPath:downloadDir},args:['--no-first-run','--disable-background-networking','--disable-sync']});
        }catch(error){console.log('Yandex automation pipe: '+error.message+' Retrying with the browser debugger port.')}
      }
    }
    const edgeProfile=path.join(temp,'edge-print-profile');
    if(name==='edge' && transferFixture){
      const printer={recentDestinations:[{id:'Save as PDF',origin:'local',account:''}],selectedDestinationId:'Save as PDF',version:2,isHeaderFooterEnabled:false};
      fs.mkdirSync(path.join(edgeProfile,'Default'),{recursive:true});
      fs.writeFileSync(path.join(edgeProfile,'Default','Preferences'),JSON.stringify({printing:{print_preview_sticky_settings:{appState:JSON.stringify(printer)}},savefile:{default_directory:path.resolve(proof)}}));
    }
    if(!browser)browser=await puppeteer.launch({...(name==='edge' && transferFixture?{userDataDir:edgeProfile}:{}),browser:name==='firefox'?'firefox':'chrome',executablePath:binary,headless:name==='yandex',ignoreDefaultArgs:name==='yandex'?['--hide-scrollbars']:undefined,waitForInitialPage:false,...(name==='firefox'?{extraPrefsFirefox:{'security.enterprise_roots.enabled':true,'browser.download.folderList':2,'browser.download.dir':downloadDir,'browser.download.useDownloadDir':true,'browser.helperApps.neverAsk.saveToDisk':'application/octet-stream,text/csv,application/json'}}:{downloadBehavior:{policy:'allow',downloadPath:downloadDir}}),timeout:80000,protocolTimeout:65000,args:name==='firefox'?[]:['--no-first-run','--no-default-browser-check','--disable-background-networking','--disable-sync',...(name==='edge' && transferFixture?['--kiosk-printing']:[])]});
    page=await browser.newPage();page.setDefaultTimeout(30000);
    page.on('requestfailed',r=>requests.push('FAILED '+r.url().split('/').slice(3).join('/')+' '+r.failure()?.errorText));
    page.on('request',r=>{if(requests.length===100)requests.shift();requests.push(r.method()+' '+r.url().split('/').slice(3).join('/'))});
    page.on('pageerror',e=>errors.push(String(e.message||e)));
    page.on('response',response=>{
      const resource=new URL(response.url());if(resource.pathname==='/api/download'&&response.ok())downloadBytes=Number(response.headers()['content-length']||0);if(requests.length===100)requests.shift();requests.push(response.status()+' '+resource.pathname);
      if(/\.(js|css|woff2?)$/.test(resource.pathname) && response.status()>=400){
        errors.push(response.status()+' '+resource.pathname);
      }
    });
    if(transferFixture){
      step='desktop database and responsive catalogue';
      await require('./desktop-transfer.cjs').verifyTransfer({page,name,url,temp,root,proof,fill,click,call});
      assert.deepEqual(errors,[]);
      return;
    }
    step='vault creation';
    await page.goto(url);await page.waitForSelector('#phrase');
    const phrase='Проверка базы 731947+&=';
    assert.equal(await page.$eval('form', f=>f.method),'post');
    await fill(page,'#phrase',phrase);await fill(page,'#confirm',phrase+'x');
    await Promise.all([page.waitForNavigation({waitUntil:'domcontentloaded'}),click(page,'form button')]);
    await page.waitForSelector('output[role=alert]');
    assert.match(await page.$eval('output',e=>e.textContent),/совпадать/);
    assert.equal(await page.$eval('#phrase',e=>e.value),'');
    await fill(page,'#phrase',phrase);await fill(page,'#confirm',phrase);
    await Promise.all([page.waitForNavigation({waitUntil:'domcontentloaded'}),click(page,'form button')]);
    step='bootstrap';
    await page.waitForSelector('#xdbFirstImport',{visible:true});
    for(let i=0;i<2;i++){await page.reload({waitUntil:'domcontentloaded'});await page.waitForSelector('#xdbFirstImport',{visible:true});assert.equal(await page.$('#confirm'),null);}
    await click(page,'#xdbFirstImport');
    await (await page.$('#xdbFile')).uploadFile(source);await fill(page,'#xdbPass',filePass);await click(page,'#xdbInspect');
    await page.waitForSelector('[data-admin]');await click(page,'[data-trust]');await fill(page,'#xdbPin','000000');await click(page,'#xdbGo');
    await page.waitForFunction(()=>document.querySelector('#xdbStatus').textContent.includes('Неверный PIN'));
    assert.equal((await call(page,'audit_list_users')).length,0);
    await fill(page,'#xdbPin',adminPin);await click(page,'#xdbGo');await page.waitForSelector('#networkLoginModal.open');
    const users=await call(page,'audit_list_users'),reviewer=users.find(u=>u.displayName==='Контролёр актов'),admin=users.find(u=>u.role==='admin');assert.equal(reviewer.keyFingerprint,fingerprint);
    await fill(page,'#networkLoginUser',String(reviewer.id));await fill(page,'#networkLoginPin',reviewPin);await click(page,'#networkLoginBtn');await page.waitForSelector('#personalPinBtn',{visible:true});
    await sleep(450);await page.evaluate(()=>document.querySelector('#onboardingModal.open [data-close="onboardingModal"]')?.click());
    step='signatures';
    const project=(await call(page,'production_list_projects'))[0],pid=project.projectId, events=()=>call(page,'audit_list_events',{projectId:pid});
    assert.equal((await events()).filter(e=>e.evidenceReference==='Акт №707').length,1);
    const snapshot=await call(page,'production_load_snapshot_by_id',{projectId:pid});
    snapshot.stages.find(s=>s.uid==='ui-stage').comment='Подпись из браузера '+name;
    const save=await call(page,'audit_save_snapshot',{snapshot,userId:reviewer.id,pin:reviewPin,comment:'Подпись браузера '+name,evidence:null});
    assert.equal((await events()).find(e=>e.eventId===save.changeEventId).keyFingerprint,fingerprint);
    await assert.rejects(call(page,'audit_delete_project',{projectId:pid,revision:save.baseRevision,pin:reviewPin}));
    await assert.rejects(call(page,'audit_create_user',{input:{displayName:'Проверка прав',pin:'392748',role:'reviewer',adminUserId:admin.id,adminPin}}));
    await assert.rejects(call(page,'backup_list'));await assert.rejects(call(page,'backup_schedule_status'));
    step='preferred settings';
    const prefs=await call(page,'statistics_preferences_load');
    assert.ok(prefs.ownerToken);await assert.rejects(call(page,'statistics_preferences_clear_draft',{ownerToken:'outdated'}));
    await call(page,'network_logout');await page.reload();await page.waitForSelector('#networkLoginModal.open');
    await fill(page,'#networkLoginUser',String(admin.id));await fill(page,'#networkLoginPin',adminPin);await click(page,'#networkLoginBtn');await page.waitForSelector('#personalPinBtn',{visible:true});
    await sleep(410);await page.evaluate(()=>document.querySelector('#onboardingModal.open [data-close="onboardingModal"]')?.click());
    step='layout';await openExchange(page);await layout(page,name,proof);
    step='download';
    await fill(page,'#xdbPass',filePass);await fill(page,'#xdbPin',adminPin);await click(page,'#xdbGo');
    const exported=await completeDownload(downloadDir,f=>/^ProductionCycle-[a-z0-9-]+\.pcdb$/i.test(f),downloadBytes);
    assert.ok(exported.length>4096);assert.notEqual(Buffer.from(exported).subarray(0,16).toString(),'SQLite format 3\0');
    fs.writeFileSync(path.join(temp,name+'.pcdb'),Buffer.from(exported));
    await call(page,'save_statistics_file',{name:'statistics-stages.csv',text:'\uFEFFПроект;Этап\r\nТест;Контроль'});
    const csv=await completeDownload(downloadDir,f=>f==='statistics-stages.csv',Buffer.byteLength('\uFEFFПроект;Этап\r\nТест;Контроль'));
    assert.equal(csv.toString('utf8'),'\uFEFFПроект;Этап\r\nТест;Контроль');

    step='idempotent import';
    await click(page,'#xdbImportTab');await (await page.$('#xdbFile')).uploadFile(source);await fill(page,'#xdbPass',filePass);await click(page,'#xdbInspect');await page.waitForSelector('#xdbPlan',{visible:true});
    if(await page.$('#xdbMapping [data-trust]'))await click(page,'#xdbMapping [data-trust]');
    assert.equal(await page.$eval('#xdbPlan',e=>e.textContent),'Обновить');
    await click(page,'#xdbPlan');await page.waitForFunction(()=>document.querySelector('#xdbStatus').textContent.includes('Предпросмотр готов'));
    assert.ok(await page.$eval('#xdbGo',e=>e.disabled));await fill(page,'#xdbPin',adminPin);await fill(page,'#xdbComment','Повторная загрузка исходной базы');await click(page,'#xdbGo');
    await page.waitForFunction(()=>document.querySelector('#xdbStatus').textContent.includes('Приём записан'));
    assert.equal((await call(page,'production_list_projects')).length,1);
    assert.equal((await events()).filter(e=>e.evidenceReference==='Акт №707').length,1);
    const audit=await call(page,'audit_verify_log',{adminUserId:admin.id,adminPin,projectId:null});assert.equal(audit.invalidEvents,0,JSON.stringify(audit.errors));
    await click(page,'#exchangeDbModal [data-close]');await click(page,'#loadJsonBtn');await page.waitForSelector('[data-open-project-id]');await click(page,'[data-open-project-id]');await page.waitForFunction(()=>document.querySelector('#projectName').value==='Проверка обмена');
    const tabs=await require('./views.cjs').compareViews(page,name,proof);
    step='print';
    for(const [button,section,format] of [['printStructureBtn','structure','A4'],['printGanttA4Btn','gantt-a4','A4'],['printGanttA3Btn','gantt-a3','A3']]){
      await click(page,section==='structure'?'#registryTab':'#ganttTab');
      await page.evaluate(()=>{window.qaPrint=false;window.print=()=>{window.qaPrint=true}});
      await click(page,'#'+button);await page.waitForFunction(()=>window.qaPrint===true);
      const rule=await page.$eval('#activePrintPage',el=>el.textContent);assert.ok(rule.includes(format+' landscape'),rule);
      // Firefox BiDi takes paper dimensions from the print settings. Read the size
      // requested by the actual application and exercise browser pagination at that size.
      await page.pdf({path:path.join(proof,name+'-'+section+'.pdf'),format,landscape:true,printBackground:true,preferCSSPageSize:true});
      await page.evaluate(()=>window.dispatchEvent(new Event('afterprint')));
    }
    step='statistics print';
    await click(page,'#statisticsTab');await page.waitForFunction(()=>document.querySelector('#statisticsMount [data-action="refresh"]:not([disabled])') && document.querySelector('#statisticsMount [data-widget]'));
    await page.waitForSelector('#statisticsMount [data-action="print"]',{visible:true});
    await page.evaluate(()=>{window.qaPrint=false;window.print=()=>{window.qaPrint=document.body.classList.contains('print-statistics')}});
    await page.click('#statisticsMount [data-action="print"]');await page.waitForFunction(()=>window.qaPrint===true);
    await page.evaluate(()=>window.dispatchEvent(new Event('afterprint')));
    let fieldRoundtrip=false;
    if(name==='chrome'){
      step='central to browser offline and back';
      fieldRoundtrip=await require('./field.cjs').fieldRoundtrip({browser,central:page,kit:stage,temp,downloads:downloadDir,passphrase:filePass,admin,adminPin,reviewer,reviewPin,click,fill,call,until,completeDownload,openExchange});
    }
    step='administration and recovery';
    const template=await call(page,'production_excel_template');
    const imported=await call(page,'production_import_excel',{fileName:'Образец.xlsx',base64:template.base64});
    assert.equal(imported.snapshot.project.orderNo,'000924-27');assert.equal(imported.snapshot.stages.length,5);
    const backup=await call(page,'backup_create',{adminUserId:admin.id,adminPin});assert.equal(backup.valid,true);
    await click(page,'#registryTab');await click(page,'#loadJsonBtn');
    await page.waitForSelector('[data-delete-project-id]');await click(page,'[data-delete-project-id]');
    await fill(page,'[data-project-delete-form] input[name=pin]',adminPin);
    await click(page,'[data-project-delete-form] button[type=submit]');
    await page.waitForFunction(()=>document.querySelector('#catalogNotice.ok')?.textContent.includes('удалён'));
    assert.equal((await call(page,'production_list_projects')).length,0);
    const restored=await call(page,'backup_restore',{fileName:backup.fileName,adminUserId:admin.id,adminPin});
    assert.equal(restored.projectCount,1);
    assert.equal((await events()).filter(e=>e.evidenceReference==='Акт №707').length,1);
    step='signed legacy import';
    const signedUpdate=await require('./signed-update.cjs').legacyUpdate({page,temp,name,admin,adminPin,call,click,fill,openExchange,proof});
    step='admin backup panel';
    await click(page,'#auditBtn');await page.waitForSelector('#adminLoginModal.open');
    await fill(page,'#adminLoginPin',adminPin);await click(page,'#confirmAdminLoginBtn');
    await page.waitForSelector('#auditBackupsTab',{visible:true});await click(page,'#auditBackupsTab');
    await page.waitForFunction(()=>document.querySelector('#backupPolicy').textContent.includes('10 минут')&&document.querySelector('[data-restore-backup="production-cycle_auto-save_latest.db"]'));
    assert.ok(await page.$('[data-restore-backup="production-cycle_manual_latest.db"]'));
    await page.screenshot({path:path.join(proof,name+'-admin-backups.png')});
    assert.deepEqual(errors,[]);
    const result={browser:name,displayMode,version:process.env['PC_'+name.toUpperCase()+'_VERSION'],engine:await browser.version(),userAgent:await page.evaluate(()=>navigator.userAgent),widths:screens,views:tabs,originalKey:fingerprint,act:'Акт №707',signed:true,signedUpdate,duplicateActs:0,archiveBytes:exported.length,print:true,fieldRoundtrip,excelStages:imported.snapshot.stages.length,restoredProjects:restored.projectCount,errors};
    fs.writeFileSync(path.join(proof,name+'-results.json'),JSON.stringify(result,null,2));console.log('BROWSER PASS '+JSON.stringify(result));
  }catch(error){
    const info={step,message:error.message,errors,requests:requests.slice(-35)};
    if(page){
      info.document=await page.evaluate(()=>({url:location.href,ready:document.readyState,network:document.querySelector('#networkState')?.textContent,modals:[...document.querySelectorAll('.modal-backdrop.open')].map(el=>el.id),htmlBytes:document.documentElement.outerHTML.length,body:document.body?.innerText.slice(0,650),scripts:[...document.scripts].slice(0,5).map(s=>s.src),title:document.title,status:document.querySelector('#xdbStatus')?.textContent,login:document.querySelector('#networkLoginStatus')?.textContent,stats:document.querySelector('#statisticsView')?.innerText.slice(0,400),errors:document.querySelector('output')?.textContent})).catch(()=>({}));
    }
    fs.writeFileSync(path.join(proof,name+'-error.json'),JSON.stringify(info,null,2));
    console.error('Stage',step,info);
    if(page)await page.screenshot({path:path.join(proof,name+'-error.png')}).catch(()=>{});
    throw error;
  }
  finally{
    if(browser){
      let timer;
      try{
        await Promise.race([browser.close(),new Promise((_,reject)=>{timer=setTimeout(()=>reject(Error('Browser teardown timed out')),12000)})]);
      }catch(error){
        console.warn('Closing the test browser: '+error.message);
        await browser.disconnect().catch(()=>{});
        browser.process()?.kill();
      }finally{clearTimeout(timer)}
    }
    if(host.exitCode===null){try{execFileSync(exe,['--root',root,'--stop'],{timeout:10000,stdio:'ignore'})}catch{host.kill()}}
    trust.remove();
  }
}
(async()=>{const p=await import('puppeteer-core'),failures=[];for(const name of selectedBrowser?[selectedBrowser]:['edge','chrome','firefox','yandex']){try{const bin=process.env['PC_'+name.toUpperCase()];if(!bin)throw Error('Branded browser could not be installed');await run(name,bin,p)}catch(e){console.error(name,e);failures.push(name+' '+e.message)}}if(failures.length)throw Error(failures.join('\n'));})().catch(e=>{console.error(e);process.exitCode=1});
