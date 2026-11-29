'use strict';
const fs=require('node:fs'),path=require('node:path'),net=require('node:net'),assert=require('node:assert/strict'),{spawn,execFileSync}=require('node:child_process');
const {layout,screens}=require('./layout.cjs');
const tls=require('./https-utils.cjs');
const [stage,temp,proof]=process.argv.slice(2), sleep=ms=>new Promise(r=>setTimeout(r,ms));
const source=path.join(temp,'roundtrip.pcdb'),filePass='QAFileTransfer729418',adminPin='729418',reviewPin='682073';
const fingerprint=fs.readFileSync(path.join(temp,'reviewer-fingerprint.txt'),'utf8');
async function freePort(){const s=net.createServer();await new Promise(r=>s.listen(0,'127.0.0.1',r));const p=s.address().port;await new Promise(r=>s.close(r));return p}
async function until(f,msg){const end=Date.now()+60000;while(Date.now()<end){if(await f())return;await sleep(120)}throw Error(msg)}
async function fill(page,selector,value){await page.$eval(selector,(el,v)=>{el.value=v;el.dispatchEvent(new Event('input',{bubbles:true}));el.dispatchEvent(new Event('change',{bubbles:true}));},value)}
async function click(page,selector){await page.$eval(selector,el=>{if(el.disabled)throw Error('Disabled '+el.id);el.click();});}
async function openExchange(page){await page.evaluate(()=>{document.querySelector('#onboardingModal.open [data-close="onboardingModal"]')?.click();document.querySelector('details.more-actions').open=true;document.querySelector('#importBtn').click()});await page.waitForSelector('#exchangeDbModal.open');}
const call=(page,name,args={})=>page.evaluate((n,a)=>window.ProductionServer.invoke(n,a),name,args);
async function run(name,binary,puppeteer){
  const root=path.join(temp,'work-'+name),port=await freePort(),url='https://127.0.0.1:'+port;
  fs.cpSync(stage,root,{recursive:true});const settings=path.join(root,'config/server.json'),conf=JSON.parse(fs.readFileSync(settings,'utf8'));conf.listen='127.0.0.1:'+port;conf.publicUrl=url;conf.tls=true;fs.writeFileSync(settings,JSON.stringify(conf));
  const trust=tls.prepare(root);
  const exe=path.join(root,'production-cycle-server.exe'),host=spawn(exe,['--root',root,'--serve'],{stdio:['ignore','pipe','pipe']});
  let startup='';host.stdout.on('data',s=>startup+=s);host.stderr.on('data',s=>startup+=s);
  let browser,page,step='start',errors=[];
  try{
    await until(async()=>{if(host.exitCode!==null)throw Error('Host stopped '+startup);try{return (await tls.request(url+'/health',trust.pem)).status===200}catch{return false}},'Server did not start '+startup);
    browser=await puppeteer.launch({browser:name==='firefox'?'firefox':'chrome',executablePath:binary,headless:true,extraPrefsFirefox:{'security.enterprise_roots.enabled':true},timeout:80000,protocolTimeout:65000,args:name==='firefox'?[]:['--no-first-run','--no-default-browser-check','--disable-background-networking','--disable-sync']});
    page=await browser.newPage();page.setDefaultTimeout(30000);
    page.on('pageerror',e=>errors.push(String(e.message||e)));
    await page.goto(url);await page.waitForSelector('#phrase');
    await fill(page,'#phrase','QAWorkspaceOnly731947');await fill(page,'#confirm','QAWorkspaceOnly731947');await click(page,'form button');
    step='bootstrap';
    await page.waitForSelector('#xdbFirstImport',{visible:true});await click(page,'#xdbFirstImport');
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
    step='preferred settings';
    const prefs=await call(page,'statistics_preferences_load');
    assert.ok(prefs.ownerToken);await assert.rejects(call(page,'statistics_preferences_clear_draft',{ownerToken:'outdated'}));
    await call(page,'network_logout');await page.reload();await page.waitForSelector('#networkLoginModal.open');
    await fill(page,'#networkLoginUser',String(admin.id));await fill(page,'#networkLoginPin',adminPin);await click(page,'#networkLoginBtn');await page.waitForSelector('#personalPinBtn',{visible:true});
    await sleep(410);await page.evaluate(()=>document.querySelector('#onboardingModal.open [data-close="onboardingModal"]')?.click());
    step='layout';await openExchange(page);await layout(page,name,proof);
    step='download';
    await page.evaluate(()=>document.addEventListener('click',e=>{const a=e.target.closest('a[download]');if(a)window.lastDatabaseDownload=a.download},true));
    await fill(page,'#xdbPass',filePass);await fill(page,'#xdbPin',adminPin);await click(page,'#xdbGo');
    await page.waitForFunction(()=>String(window.lastDatabaseDownload||'').endsWith('.pcdb'));
    const exported=await page.evaluate(async (pin,passphrase)=>{const res=await fetch('/api/download',{method:'POST',headers:{'Content-Type':'application/json','X-Production-Request':'1'},body:JSON.stringify({pin,passphrase})});if(!res.ok)throw Error(await res.text());return [...new Uint8Array(await res.arrayBuffer())]},adminPin,filePass);
    assert.ok(exported.length>4096);assert.notEqual(Buffer.from(exported).subarray(0,16).toString(),'SQLite format 3\0');
    fs.writeFileSync(path.join(temp,name+'.pcdb'),Buffer.from(exported));
    step='idempotent import';
    await click(page,'#xdbImportTab');await (await page.$('#xdbFile')).uploadFile(source);await fill(page,'#xdbPass',filePass);await click(page,'#xdbInspect');await page.waitForSelector('#xdbPlan',{visible:true});
    if(await page.$('#xdbMapping [data-trust]'))await click(page,'#xdbMapping [data-trust]');
    await click(page,'#xdbPlan');await page.waitForFunction(()=>!document.querySelector('#xdbGo').disabled);await fill(page,'#xdbPin',adminPin);await fill(page,'#xdbComment','Повторная загрузка исходной базы');await click(page,'#xdbGo');
    await page.waitForFunction(()=>document.querySelector('#xdbStatus').textContent.includes('Приём записан'));
    assert.equal((await call(page,'production_list_projects')).length,1);
    assert.equal((await events()).filter(e=>e.evidenceReference==='Акт №707').length,1);
    const audit=await call(page,'audit_verify_log',{adminUserId:admin.id,adminPin,projectId:null});assert.equal(audit.invalidEvents,0,JSON.stringify(audit.errors));
    await click(page,'#exchangeDbModal [data-close]');await click(page,'#loadJsonBtn');await page.waitForSelector('[data-open-project-id]');await click(page,'[data-open-project-id]');await page.waitForFunction(()=>document.querySelector('#projectName').value==='Проверка обмена');
    const tabs=['registry','deadlines','gantt','statistics'];
    for(const [width,height] of screens){
      await page.setViewport({width,height,deviceScaleFactor:1});
      for(const tab of tabs){
        step=tab+' '+width;await click(page,'#'+tab+'Tab');await page.waitForFunction(tab=>document.querySelector('#'+tab+'View').getAttribute('aria-hidden')==='false',{},tab);
        if(tab==='statistics')await page.waitForFunction(()=>document.querySelector('#statisticsView .dashboard, #statisticsView [data-widget], #statisticsView .pc-dashboard, #statisticsView .dashboard-grid, #statisticsMount .panel') || document.querySelector('#statisticsView').innerText.includes('Портфель'));
        const info=await page.evaluate(tab=>({width:innerWidth,scroll:document.documentElement.scrollWidth,view:document.querySelector('#'+tab+'View').getBoundingClientRect().width,body:document.querySelector('#'+tab+'View').innerText.slice(0,450)}),tab);
        assert.ok(info.view>100&&info.scroll<=width+2,JSON.stringify(info));assert.doesNotMatch(info.body,/Не удалось загрузить статистику/);
        if(width===1366)await page.screenshot({path:path.join(proof,name+'-'+tab+'.png')});
      }
    }
    await click(page,'#registryTab');
    step='print';await page.evaluate(()=>window.print=()=>{window.qaPrint=true});await click(page,'#printStructureBtn');await page.waitForFunction(()=>window.qaPrint===true);
    await page.pdf({path:path.join(proof,name+'-structure.pdf'),printBackground:true,preferCSSPageSize:true});
    await page.evaluate(()=>window.dispatchEvent(new Event('afterprint')));
    assert.deepEqual(errors,[]);
    const result={browser:name,version:process.env['PC_'+name.toUpperCase()+'_VERSION'],engine:await browser.version(),userAgent:await page.evaluate(()=>navigator.userAgent),widths:screens,views:tabs,originalKey:fingerprint,act:'Акт №707',signed:true,duplicateActs:0,archiveBytes:exported.length,print:true,errors};
    fs.writeFileSync(path.join(proof,name+'-results.json'),JSON.stringify(result,null,2));console.log('BROWSER PASS '+JSON.stringify(result));
  }catch(e){if(page){console.error('Stage',step,await page.evaluate(()=>({title:document.title,status:document.querySelector('#xdbStatus')?.textContent,login:document.querySelector('#networkLoginStatus')?.textContent,stats:document.querySelector('#statisticsView')?.innerText.slice(0,400),errors:document.querySelector('output')?.textContent})).catch(()=>({})),errors);await page.screenshot({path:path.join(proof,name+'-error.png')}).catch(()=>{});}throw e}
  finally{if(browser)await browser.close();if(host.exitCode===null){try{execFileSync(exe,['--root',root,'--stop'],{timeout:10000,stdio:'ignore'})}catch{host.kill()}}trust.remove();}
}
(async()=>{const p=await import('puppeteer-core'),failures=[];for(const name of ['edge','chrome','firefox','yandex']){try{await run(name,process.env['PC_'+name.toUpperCase()],p)}catch(e){console.error(name,e);failures.push(name+' '+e.message)}}if(failures.length)throw Error(failures.join('\n'));})().catch(e=>{console.error(e);process.exitCode=1});
