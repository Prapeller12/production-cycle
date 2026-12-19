'use strict';
// Acceptance of the exact signed-off archives on a disposable Windows runner.
const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');
const {spawn,execFileSync}=require('node:child_process');
const {setTimeout:delay}=require('node:timers/promises');
const [root,edition]=process.argv.slice(2), personal=edition==='Test';
const exe=path.join(root,personal?'ProductionCycle-Test.exe':'production-cycle-server.exe');
const data=path.join(root,personal?'test-data':'server-data');
const origin='http://127.0.0.1:'+(personal?'18080':'8080');
const pin='615872',nextPin='986931';
function client(){
  let cookie='';
  return async(command,args={})=>{
    const download=command==='exchange_export';
    const r=await fetch(origin+(download?'/api/download':'/api/invoke'),{method:'POST',headers:{Origin:origin,Cookie:cookie,'Content-Type':'application/json','X-Production-Request':'1'},body:JSON.stringify(download?args:{command,args})});
    if(r.headers.has('set-cookie'))cookie=r.headers.get('set-cookie').split(';')[0];
    if(download&&r.ok)return Buffer.from(await r.arrayBuffer());
    const body=await r.json();
    if(!r.ok||!body.ok)throw Error(command+' '+r.status+' '+body.error);
    return body.result;
  };
}
let proc;
async function start(manual){
  proc=spawn(exe,manual?[]:['--serve'],{cwd:root,stdio:'ignore'});
  for(let i=0;i<100;i++){
    if(proc.exitCode!==null)throw Error('EXE exit '+proc.exitCode);
    try{if((await fetch(origin+'/health')).ok){execFileSync(exe,['--check'],{timeout:12000});return}}catch{}
    await delay(200);
  }
  throw Error('Program did not start');
}
async function stop(){
  if(!proc||proc.exitCode!==null)return;
  execFileSync(exe,['--stop'],{timeout:32000});
  for(let i=0;i<100&&proc.exitCode===null;i++)await delay(100);
  assert.equal(proc.exitCode,0);
}
async function main(){
  assert(!fs.existsSync(data));
  // A real first launch with no command-line options, plus a repeat launch in the same folder.
  await start(true);
  execFileSync(exe,[],{timeout:20000});
  assert.equal(proc.exitCode,null);
  await stop();
  console.log(edition,'PASS first launch, second launch, stop');
  await start(false);
  const call=client();
  await call('network_login',{userId:null,pin:''});
  const admin=await call('audit_create_user',{input:{displayName:'Проверка выпуска',role:'admin',isAdmin:true,pin}});
  const auth={adminUserId:admin.id,adminPin:pin};
  const operator=await call('audit_create_user',{input:{displayName:'Проверяющий выпуска',role:'reviewer',pin,...auth}});
  assert.equal((await call('network_status')).maximum,15);
  const seats=[];
  for(let n=0;n<14;n++){
    const user=client();
    const login=await user('network_login',{userId:operator.id,pin});
    assert.equal(login.state,'active');assert.equal(login.occupied,n+2);seats.push(user);
  }
  const retry=client(),request=()=>retry('network_login',{userId:operator.id,pin});
  assert.equal((await request()).state,'full');
  await seats.pop()('network_logout');
  assert.equal((await request()).occupied,15);
  await retry('network_logout');
  for(const seat of seats)await seat('network_logout');
  assert.equal((await call('network_status')).occupied,1);
  console.log(edition,'PASS 15 active session cookies; rejected 16th; re-entry after release');
  const book=await call('production_excel_template');
  const {snapshot}=await call('production_import_excel',{fileName:'Образец.xlsx',base64:book.base64});
  assert.equal(snapshot.stages.length,5);
  assert.equal(snapshot.project.orderNo,'000924-27');
  assert.equal((await call('production_validate',{snapshot})).valid,true);
  // The template is dated in 2027. Use dates relative to the Windows host,
  // including both sides of the seven-day boundary.
  function localDay(offset){
    const d=new Date();d.setDate(d.getDate()+offset);
    return [String(d.getFullYear()),String(d.getMonth()+1).padStart(2,'0'),String(d.getDate()).padStart(2,'0')].join('-');
  }
  snapshot.project.start=localDay(-20);snapshot.project.deadline=localDay(30);
  const depth=s=>s.parentUid?1+depth(snapshot.stages.find(v=>v.uid===s.parentUid)):0;
  [...snapshot.stages].sort((a,b)=>depth(a)-depth(b)).forEach((s,i)=>{
    s.start=localDay(-10);s.deadline=localDay([12,8,7,0,-3][i]);
  });
  const saved=await call('audit_save_snapshot',{snapshot,userId:admin.id,pin,comment:'Сохранено из шаблона',evidence:null});
  const projectId=saved.projectId,load=()=>call('production_load_snapshot_by_id',{projectId});
  const original=await load();
  const report=await call('production_get_management_report',{snapshot:original});
  assert.equal(report.counts.total,5);
  const txt=await call('production_export_txt',{snapshot:original});
  assert.ok(txt.outgoingText.includes('000924-27'));assert.equal(txt.incomingText.trim().split('\n').length,6);
  const due=await call('production_list_deadline_control');
  assert.deepEqual(due.map(x=>[x.daysRemaining,x.riskGroup]),[[-3,'overdue'],[0,'today'],[7,'next_7_days']]);
  const backups=await call('backup_schedule_status');
  assert.equal(backups.intervalSeconds,600);
  console.log(edition,'PASS XLSX project, 5 stages, report, deadlines, both register TXT exports');
  const backup=await call('backup_create',auth);
  assert.equal(backup.valid,true);
  await call('audit_delete_project',{projectId,revision:original.baseRevision,pin});
  assert.equal((await call('production_list_projects')).length,0);
  await call('backup_restore',{fileName:backup.fileName,expectedCreatedAt:backup.createdAt,...auth});
  assert.deepEqual(await load(),original);
  const raw=await call('exchange_export',{passphrase:'Temporary QA file 836412',pin});
  assert.ok(raw.length>4096);
  assert.notEqual(raw.subarray(0,15).toString(),'SQLite format 3');
  console.log(edition,'PASS backup, deletion, restoration and encrypted exchange download');
  await call('local_change_personal_pin',{currentPin:pin,newPin:nextPin});
  await call('network_logout');await stop();
  await start(false);
  await assert.rejects(call('network_login',{userId:admin.id,pin}),/Неверный PIN/);
  await call('network_login',{userId:admin.id,pin:nextPin});
  assert.deepEqual(await load(),original);
  assert.equal((await call('audit_verify_log',{projectId:null,...auth,adminPin:nextPin})).invalidEvents,0);
  await call('network_logout');
  assert.ok(fs.existsSync(path.join(data,'users.db'))&&fs.existsSync(path.join(data,'production-cycle.db')));
  console.log(edition,'PASS new PIN, restart, signed history, two stores');
}
main().catch(e=>{console.error(e);process.exitCode=1}).finally(stop);
