'use strict';
// Self-contained upgrade on a temporary local folder with the synthetic QA database.
const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const {spawn,execFileSync}=require('node:child_process');
const {createHash}=require('node:crypto');
const {setTimeout:sleep}=require('node:timers/promises');
const [oldKit,kit,fixtures]=process.argv.slice(2);
const work=fs.mkdtempSync(path.join(require('node:os').tmpdir(),'pc-upgrade-'));
const root=path.join(work,'application');
const exe=path.join(root,'production-cycle-server.exe');
const digest=file=>createHash('sha256').update(fs.readFileSync(file)).digest('hex');
const configFile=path.join(root,'config/server.json'),key=path.join(root,'server-data/vault-key.dpapi');
const pin='837492',passphrase='Synthetic file transfer 729418';
let server,origin,cookie='';
async function start(){
  cookie='';
  server=spawn(exe,['--root',root,'--serve'],{stdio:'ignore'});
  for(let n=0;n<100;n++){
    if(server.exitCode!==null)throw Error('Local test server stopped unexpectedly');
    try{if((await fetch(origin+'/health')).ok)return}catch{}
    await sleep(200);
  }
  throw Error('Local test server not ready');
}
async function stop(){
  if(!server||server.exitCode!==null)return;
  execFileSync(exe,['--root',root,'--stop'],{timeout:15000});
  for(let n=0;n<100&&server.exitCode===null;n++)await sleep(100);
  assert.notEqual(server.exitCode,null);
}
async function call(command,args={}){
  const download=command==='exchange_export';
  const route=download?'download':command.startsWith('exchange_')?'exchange':'invoke';
  const r=await fetch(origin+'/api/'+route,{method:'POST',headers:{Origin:origin,Cookie:cookie,'Content-Type':'application/json','X-Production-Request':'1'},body:JSON.stringify(download?args:{command,args})});
  if(r.headers.has('set-cookie'))cookie=r.headers.get('set-cookie').split(';')[0];
  if(download&&r.ok)return Buffer.from(await r.arrayBuffer());
  const body=await r.json();
  if(!r.ok||!body.ok)throw Error(command+' '+r.status+' '+body.error);
  return body.result;
}
async function firstTransfer(){
  fs.cpSync(kit,root,{recursive:true});
  origin=JSON.parse(fs.readFileSync(configFile,'utf8')).publicUrl;
  await start();
  await call('network_login',{userId:null,pin:''});
  const admin=await call('audit_create_user',{input:{displayName:'Администратор получателя',pin,role:'admin',isAdmin:true}});
  assert.equal((await call('production_list_projects')).length,0);
  const payload={passphrase:'',data:fs.readFileSync(path.join(fixtures,'newer.db')).toString('base64')};
  const plan=await call('exchange_sync_preview',{...payload,compareIfStale:true});
  assert.equal(plan.summary.newProjects,3);
  assert.equal(plan.summary.addedStages,101);
  assert.equal(plan.summary.importedDone,3);
  await call('exchange_sync_commit',{...payload,token:plan.token,trust:true,pin,comment:'Первый перенос в настроенную систему'});
  const list=()=>call('production_list_projects');
  const original=await list(), project=original.find(p=>p.name==='Стенд 1');
  const load=()=>call('production_load_snapshot_by_id',{projectId:project.projectId});
  const before=await load();
  assert.equal(project.doneCount,3);
  assert.deepEqual(before.stages.filter(x=>x.status==='done').map(x=>x.uid).sort(),['QA-SYNC-CHILD','S2','S3']);
  await call('network_logout');
  await stop();
  await start();
  const users=await call('audit_list_users');
  assert.equal(users.length,1);
  await call('network_login',{userId:admin.id,pin});
  assert.deepEqual((await list()).sort((a,b)=>a.projectId-b.projectId),original.sort((a,b)=>a.projectId-b.projectId));
  assert.deepEqual(await load(),before);
  const comparison=await call('exchange_sync_preview',{...payload,compareIfStale:true});
  assert.equal(comparison.readOnly,true);
  assert.equal(comparison.summary.alreadyDone,3);
  assert.equal(comparison.summary.skippedDone,0);
  await assert.rejects(call('exchange_sync_commit',{...payload,token:plan.token,trust:true,pin,compareIfStale:true,comment:'Повтор'}),/строго более нов/);
  await call('network_logout');
  await stop();
  fs.renameSync(root,path.join(work,'initial-test'));
  console.log('TRANSFER PASS: admin-only destination, 101 stages, three completed before and after restart, no repeated write');
}
async function test(){
  await firstTransfer();
  fs.cpSync(oldKit,root,{recursive:true});
  const expected={'50493858021':'2665e29d07f97c71d5c8d182c1958d23b1d23b3de2bf122dcbf91bdb557eeaab',
                  '47875485876':'585d8f2235c3642f0d93ad658f115b7e73fef8ed3761af6f0685855d92afca32',
                  '49121152387':'ef1493a7ee054ce4c0d2c3023f9d99df8953d3be371ebb80ff73604e25fc4966'};
  assert.equal(digest(exe),expected[process.argv[5]]);
  const cfg=JSON.parse(fs.readFileSync(configFile,'utf8'));
  assert.equal(cfg.listen,'127.0.0.1:8080');origin=cfg.publicUrl;
  const settingsHash=digest(configFile);
  await start();
  await call('network_login',{userId:null,pin:''});
  const payload={passphrase:'',data:fs.readFileSync(path.join(fixtures,'desktop.db')).toString('base64')};
  const plan=await call('exchange_bootstrap_preview',payload);
  await call('exchange_bootstrap_commit',{...payload,adminId:plan.admins[0].id,trust:true,token:plan.token,pin});
  await call('network_logout');
  const users=await call('audit_list_users'),admin=users.find(u=>u.role==='admin');
  const login=user=>call('network_login',{userId:user.id,pin});
  await login(admin);
  const projects=await call('production_list_projects');
  const snapshots=()=>Promise.all(projects.map(p=>call('production_load_snapshot_by_id',{projectId:p.projectId})));
  const original=await snapshots();
  const stages=original.reduce((n,x)=>n+x.stages.length,0);
  assert.equal(stages,100);
  const proof=()=>call('audit_verify_log',{projectId:null,adminUserId:admin.id,adminPin:pin});
  const before=await proof();
  assert.equal(before.invalidEvents,0);
  assert.ok(before.validEvents>0);
  const backup=await call('backup_create',{adminUserId:admin.id,adminPin:pin});
  assert.ok(backup.valid);
  await stop();
  const keyHash=digest(key);
  const files=JSON.parse(fs.readFileSync('scripts/browser/multibrowser-files.json','utf8'));
  for(const name of files){
    assert.ok(name==='BUILD.txt'||name==='production-cycle-server.exe'||/^frontend\/[a-zA-Z0-9_./-]+$/.test(name));
    assert.ok(!name.includes('..'));
    fs.copyFileSync(path.join(kit,name),path.join(root,name));
  }
  await start();
  assert.equal(digest(configFile),settingsHash);
  assert.equal(digest(key),keyHash);
  assert.deepEqual(await call('audit_list_users'),users);
  await login(admin);
  const after=await proof();
  assert.equal(after.invalidEvents,0);
  assert.equal(after.validEvents,before.validEvents);
  // The verifier emits one entry per project from an unordered HashMap.
  // Sort complete (project, hash) entries, never the events in a chain.
  assert.deepEqual([...after.chainHeads].sort(),[...before.chainHeads].sort());
  assert.deepEqual(await call('production_list_projects'),projects);
  assert.deepEqual(await snapshots(),original);
  const exported=await call('exchange_export',{passphrase,pin});
  assert.ok(exported.length>4096);
  assert.notEqual(exported.subarray(0,15).toString(),'SQLite format 3');
  await assert.rejects(call('exchange_sync_preview',{data:exported.toString('base64'),passphrase}),/строго более нов/);
  const log=fs.readFileSync(path.join(root,'server-data/export-history.jsonl'),'utf8').trim();
  const receipt=JSON.parse(log);
  assert.equal(receipt.actorId,admin.id);assert.equal(receipt.bytes,exported.length);
  assert.ok(!log.includes(passphrase));assert.ok(!('pin' in receipt));
  const pm=await call('audit_create_user',{input:{displayName:'Учебный руководитель',role:'project_manager',pin,adminUserId:admin.id,adminPin:pin}});
  await call('network_logout');
  await login(pm);
  await assert.rejects(call('exchange_export',{passphrase,pin}),/администратор/);
  await call('network_logout');
  await login(admin);
  const restored=await call('backup_restore',{fileName:backup.fileName,expectedCreatedAt:backup.createdAt,adminUserId:admin.id,adminPin:pin});
  assert.ok(restored);
  assert.equal((await proof()).invalidEvents,0);
  assert.deepEqual(await call('production_list_projects'),projects);
  assert.deepEqual(await snapshots(),original);
  await call('network_logout');
  await stop();
  // Shorter deadlines only for this disposable copy. The production overlay
  // has already been checked above using the previous release's unchanged config.
  fs.writeFileSync(configFile,JSON.stringify({...cfg,idleTimeoutSeconds:60,sessionLifetimeSeconds:65}));
  await start();
  await login(admin);
  const adminCookie=cookie;
  cookie='';
  const reviewer=users.find(u=>u.role==='reviewer');
  await login(reviewer);
  const reviewerCookie=cookie;
  const poll=async (session,args={})=>{cookie=session;return call('network_status',args)};
  const startTime=Date.now();
  let idleExpired=false,activeExtended=false;
  for(let n=0;n<36;n++){
    await sleep(2000);
    const passive=await poll(reviewerCookie);
    const active=await poll(adminCookie,{inputOwner:admin.id});
    if(!passive.active && active.active)idleExpired=true;
    if(active.active&&active.idleRemaining>=57&&active.lifetimeRemaining<35)activeExtended=true;
    if(!active.active)break;
  }
  assert.ok(Date.now()-startTime>=64000);
  assert.ok(activeExtended && idleExpired);
  assert.equal((await poll(adminCookie,{inputOwner:admin.id})).active,false);
  assert.equal((await poll(reviewerCookie,{inputOwner:reviewer.id})).occupied,0);
  await login(reviewer);
  assert.equal((await call('network_status')).active,true);
  await call('network_logout');
  await stop();
  console.log('TIMEOUT PASS', JSON.stringify({idleExpired,activeExtended,absoluteExpired:true,reauthenticated:true}));
  console.log('UPGRADE PASS', JSON.stringify({projects:projects.length,stages,users:users.length,events:before.validEvents,priorBackupRestored:true,configurationAndKeyUnchanged:true,exportPermissions:true}));
}
test().catch(error=>{console.error(error);process.exitCode=1}).finally(()=>{if(server&&server.exitCode===null)server.kill()});
