'use strict';
const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const {spawn,execFileSync}=require('node:child_process');

// Both tabs deliberately use 127.0.0.1 in the same Chrome profile. Cookies are
// host-scoped, so this also verifies that logging in offline preserves the server session.
async function fieldRoundtrip(options){
  const {browser,central,kit,temp,downloads,passphrase,admin,adminPin,reviewer,reviewPin,click,fill,call,until,completeDownload,openExchange}=options;
  const root=path.join(temp,'offline-from-chrome');
  fs.cpSync(kit,root,{recursive:true});
  const exe=path.join(root,'production-cycle-server.exe'),url='http://127.0.0.1:8081';
  const host=spawn(exe,['--root',root,'--offline-workstation','--serve'],{stdio:'ignore'});
  let page;
  try{
    await until(async()=>{try{return (await fetch(url+'/health')).ok}catch{return false}},'Offline workstation startup');
    page=await browser.newPage();page.setDefaultTimeout(30000);
    const outside=[];
    await page.setRequestInterception(true);
    page.on('request',r=>{
      const target=new URL(r.url());
      if(['http:','https:'].includes(target.protocol)&&target.origin!==url){
        outside.push(target.origin);void r.abort();return;
      }
      void r.continue();
    });
    await page.goto(url);await page.waitForSelector('#phrase');
    const vault='QAFieldWorkstation628471';await fill(page,'#phrase',vault);await fill(page,'#confirm',vault);await click(page,'form button');
    await page.waitForSelector('#xdbFirstImport',{visible:true});
    const issued={passphrase,data:fs.readFileSync(path.join(temp,'chrome.pcdb')).toString('base64')};
    const summary=await call(page,'exchange_bootstrap_preview',issued);
    await call(page,'exchange_bootstrap_commit',{...issued,token:summary.token,trust:true,adminId:summary.admins[0].id,pin:adminPin});
    await call(page,'network_logout');await page.reload();await page.waitForSelector('#networkLoginModal.open');
    const worker=(await call(page,'audit_list_users')).find(u=>u.keyFingerprint===reviewer.keyFingerprint);
    assert.ok(worker);
    await fill(page,'#networkLoginUser',String(worker.id));await fill(page,'#networkLoginPin',reviewPin);await click(page,'#networkLoginBtn');
    await page.waitForSelector('#personalPinBtn',{visible:true});
    const project=(await call(page,'production_list_projects'))[0],stage='ui-stage';
    const text='Примечание с автономного рабочего места';
    await call(page,'exchange_add_note',{project:project.projectId,stage,text,pin:reviewPin});
    const name=await call(page,'exchange_export',{passphrase,pin:reviewPin});
    const downloaded=await completeDownload(downloads,f=>f===name);
    const current=await call(central,'network_status');assert.equal(current.userId,admin.id);
    const change={data:downloaded.toString('base64'),passphrase};
    const discovered=await call(central,'exchange_preview',{...change,choices:null});
    const choices=discovered.projects.map(p=>({guid:p.guid,target:p.target??0,stageLinks:{}}));
    assert.ok(discovered.projects.every(p=>p.target>0&&!p.removed));
    const incoming=path.join(temp,'signed-field-return.pcdb');fs.writeFileSync(incoming,downloaded);
    await central.bringToFront();await click(central,'#registryTab');
    await openExchange(central);await click(central,'#xdbImportTab');await (await central.$('#xdbFile')).uploadFile(incoming);
    await fill(central,'#xdbPass',passphrase);await click(central,'#xdbInspect');await central.waitForSelector('#xdbPlan',{visible:true});
    if(await central.$('#xdbMapping [data-trust]'))await click(central,'#xdbMapping [data-trust]');
    await click(central,'#xdbPlan');await central.waitForFunction(()=>document.querySelector('#xdbStatus').textContent.includes('Предпросмотр готов'));
    const notesBefore=await call(central,'exchange_notes',{project:choices[0].target,stage});assert.ok(!notesBefore.some(note=>note.after===text));
    await fill(central,'#xdbPin',adminPin);await fill(central,'#xdbComment','Приём подписанного примечания');await click(central,'#xdbGo');
    await central.waitForFunction(()=>document.querySelector('#xdbStatus').textContent.includes('Приём записан'));await click(central,'#xdbClose');
    const notes=await call(central,'exchange_notes',{project:discovered.projects[0].target,stage});
    const matches=notes.filter(note=>note.after===text&&note.author===worker.displayName);
    assert.equal(matches.length,1);assert.deepEqual(outside,[]);
    console.log('FIELD PASS: central Chrome issued a complete file, the same browser signed offline with the original key and returned the note to the still-authenticated central tab.');
    return true;
  }finally{
    if(page)await page.close();
    try{execFileSync(exe,['--root',root,'--offline-workstation','--stop'],{stdio:'ignore',timeout:15000})}catch{host.kill()}
  }
}
module.exports={fieldRoundtrip};
