'use strict';
const assert=require('node:assert/strict');
const fs=require('node:fs'),path=require('node:path'),net=require('node:net');
const {spawn,execFileSync}=require('node:child_process');
const {performance}=require('node:perf_hooks');
const [work,evidence]=process.argv.slice(2);
const delay=ms=>new Promise(resolve=>setTimeout(resolve,ms));

async function verify(){
  const root=path.join(work,'timed-backup');fs.cpSync(path.join(work,'unpacked'),root,{recursive:true});
  const listener=net.createServer();await new Promise(r=>listener.listen(0,'127.0.0.1',r));
  const port=listener.address().port;await new Promise(r=>listener.close(r));
  const url='http://127.0.0.1:'+port,config=path.join(root,'config/server.json');
  const settings=JSON.parse(fs.readFileSync(config,'utf8'));Object.assign(settings,{listen:'127.0.0.1:'+port,publicUrl:url,tls:false});fs.writeFileSync(config,JSON.stringify(settings));
  const binary=path.join(root,'production-cycle-server.exe');const server=spawn(binary,['--root',root,'--serve'],{stdio:'ignore'});
  let cookie='';
  async function post(endpoint,payload){
    const response=await fetch(url+endpoint,{method:'POST',signal:AbortSignal.timeout(30000),headers:{Origin:url,'Content-Type':'application/json','X-Production-Request':'1',Cookie:cookie},body:JSON.stringify(payload)});
    const newCookie=response.headers.get('set-cookie');if(newCookie)cookie=newCookie.split(';')[0];
    const data=await response.json();if(!response.ok||data.ok===false)throw Error((payload.command||endpoint)+': '+(data.error||String(response.status)));return data.result;
  }
  const call=(command,args={})=>post('/api/invoke',{command,args});
  try{
    let healthy=false;for(let n=0;n<60;n++){try{if((await fetch(url+'/health',{signal:AbortSignal.timeout(2500)})).ok){healthy=true;break}}catch{}await delay(150)}assert.ok(healthy);
    const began=performance.now(),phrase='TimeBackupQA394275';await post('/api/vault',{phrase,confirm:phrase});
    await call('network_login',{userId:null,pin:''});const pin='746825';
    const admin=await call('audit_create_user',{input:{displayName:'Проверка автокопии',role:'admin',pin}});
    const auth={adminUserId:admin.id,adminPin:pin};const schedule=await call('backup_schedule_status');assert.equal(schedule.intervalSeconds,600);
    const workbook=await call('production_excel_template');
    const {snapshot}=await call('production_import_excel',{fileName:'Проверка.xlsx',base64:workbook.base64});
    snapshot.project.name='До автокопирования';snapshot.stages.forEach(s=>s.status='new');
    const save=(s)=>call('audit_save_snapshot',{snapshot:s,userId:admin.id,pin,comment:'Испытание автокопии',evidence:null});
    const first=await save(snapshot);const fileName=first.backup.fileName;
    const backupDir=path.join(root,'server-data','backups'),slot=path.join(backupDir,fileName);
    const original=fs.readFileSync(slot);assert.notEqual(original.subarray(0,16).toString(),'SQLite format 3\0');const stat=fs.statSync(slot);
    const manual=await call('backup_create',auth);const manualPath=path.join(backupDir,manual.fileName),manualBytes=fs.readFileSync(manualPath);
    const load=()=>call('production_load_snapshot_by_id',{projectId:first.projectId});
    const changed=await load();changed.project.name='Состояние через десять минут';const second=await save(changed);assert.equal(second.backup,null);
    assert.deepEqual(fs.readFileSync(slot),original);await call('network_logout');
    console.log('Signed project saved. Waiting for the server timer with every user signed out.');
    // No tab, requests or active sessions while waiting for the shipped server's timer.
    let elapsed=0;
    while(performance.now()-began<660_000){
      if(server.exitCode!==null)throw Error('Server stopped during the timed test');
      if(fs.statSync(slot).mtimeMs!==stat.mtimeMs){elapsed=(performance.now()-began)/1000;break}
      await delay(600);
    }
    assert.ok(elapsed>=599&&elapsed<=660,'First timed replacement, seconds: '+elapsed);
    assert.notDeepEqual(fs.readFileSync(slot),original);
    assert.deepEqual(fs.readFileSync(manualPath),manualBytes);
    assert.deepEqual(fs.readdirSync(backupDir).filter(n=>n.endsWith('.db')).sort(),[fileName,manual.fileName].sort());
    await call('network_login',{userId:admin.id,pin});const list=await call('backup_list');assert.ok(list.some(b=>b.fileName===fileName&&b.valid));
    const third=await load();third.project.name='Поздняя правка';await save(third);
    const automatic=list.find(b=>b.fileName===fileName);await call('backup_restore',{...auth,fileName,expectedCreatedAt:automatic.createdAt});
    assert.equal((await load()).project.name,'Состояние через десять минут');
    const result={intervalSeconds:600,observedSeconds:Number(elapsed.toFixed(1)),fileName,automaticFiles:1,manualPreserved:true,restored:true,withoutClient:true};
    console.log('TIMED BACKUP PASS '+JSON.stringify(result));fs.writeFileSync(path.join(evidence,'timed-backup.json'),JSON.stringify(result,null,2));
  }finally{try{execFileSync(binary,['--root',root,'--stop'],{stdio:'ignore',timeout:15000})}catch{server.kill()}}
}
verify().catch(e=>{console.error(e);process.exitCode=1});
