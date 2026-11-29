'use strict';
const fs=require('node:fs'),os=require('node:os'),path=require('node:path'),net=require('node:net'),assert=require('node:assert/strict'),{spawn,execFileSync}=require('node:child_process');
const tls=require('./https-utils.cjs'),[kit,work]=process.argv.slice(2);
async function main(){
  const root=path.join(work,'Сервер проверки');fs.cpSync(kit,root,{recursive:true});
  const ip=Object.values(os.networkInterfaces()).flat().find(a=>a.family==='IPv4'&&!a.internal)?.address;assert.ok(ip);
  const listener=net.createServer();await new Promise(r=>listener.listen(0,'0.0.0.0',r));const port=listener.address().port;await new Promise(r=>listener.close(r));
  const remote='https://'+ip+':'+port,local='https://127.0.0.1:'+port;
  const configure=path.join(root,'scripts/server/Configure-Server.ps1');
  assert.ok(fs.existsSync(configure),'Missing script in extracted kit: '+configure+'; root contains '+fs.readdirSync(root).join(', '));
  const configured=execFileSync(process.env.ComSpec||'cmd.exe',['/d','/c','CONFIGURE-SERVER.cmd','-Address',ip,'-Port',String(port)],{cwd:root,encoding:'utf8',timeout:30000});
  assert.ok(configured.includes(remote),'Published network address from Windows PowerShell');
  const settings=JSON.parse(fs.readFileSync(path.join(root,'config/server.json'),'utf8'));
  assert.equal(settings.listen,'0.0.0.0:'+port);assert.equal(settings.tls,true);assert.equal(settings.publicUrl,remote);
  assert.ok(fs.readFileSync(path.join(root,'Открыть_программу.url'),'ascii').includes(remote));
  const exe=path.join(root,'production-cycle-server.exe'),trust=tls.prepare(root);
  let serverProcess;
  async function start(){serverProcess=spawn(exe,['--root',root,'--serve'],{stdio:'ignore'});for(let i=0;i<90;i++){try{if((await tls.request(local+'/health',trust.pem)).status===200)return}catch{}await new Promise(r=>setTimeout(r,150))}throw Error('HTTPS readiness');}
  const post=(base,cmd,args,cookie)=>tls.request(base+'/api/invoke',trust.pem,{command:cmd,args},cookie,base);
  const unlock=(base,key,confirm)=>tls.request(base+'/api/vault',trust.pem,{phrase:key,confirm},undefined,base);
  const stop=()=>execFileSync(exe,['--root',root,'--stop'],{stdio:'ignore',timeout:20000});
  try{
    await start();const phrase='EphemeralDatabase713942';
    assert.equal((await unlock(remote,phrase,phrase)).status,403);
    assert.equal((await unlock(local,phrase,phrase)).status,200);
    assert.notEqual((await post(remote,'network_login',{userId:null,pin:''})).status,200);
    const setup=await post(local,'network_login',{userId:null,pin:''}),bootstrap=setup.headers['set-cookie'][0].split(';')[0];
    const make=await post(local,'audit_create_user',{input:{displayName:'Администратор проверки',role:'admin',pin:'741852'}},bootstrap);assert.equal(make.status,200);
    const id=JSON.parse(make.body).result.id;
    const login=await post(remote,'network_login',{userId:id,pin:'741852'});assert.equal(login.status,200);
    const cookie=login.headers['set-cookie'][0],session=cookie.split(';')[0];assert.match(cookie,/Secure/);assert.match(cookie,/HttpOnly/);assert.match(cookie,/SameSite=Strict/);
    assert.equal((await post(remote,'production_list_projects',{},session)).status,200);
    assert.equal((await tls.request(remote+'/api/invoke',trust.pem,{command:'production_list_projects',args:{}},session,'https://unrelated.invalid')).status,403);
    for(const file of ['/server-data/production-cycle.db','/tls/server-key.pem','/config/server.json'])assert.equal((await tls.request(remote+file,trust.pem)).status,404,file);
    stop();await start();
    assert.equal((await post(remote,'production_list_projects',{},session)).status,423);
    assert.notEqual((await unlock(local,'IncorrectPhrase721982')).status,200);assert.equal((await unlock(local,phrase)).status,200);
    assert.notEqual((await post(remote,'production_list_projects',{},session)).status,200);
    assert.equal((await post(remote,'network_login',{userId:id,pin:'741852'})).status,200);
    const raw=fs.readFileSync(path.join(root,'server-data','production-cycle.db'));assert.notEqual(raw.subarray(0,16).toString(),'SQLite format 3\0');
    await verifyOffline(root,exe);
    console.log('HTTPS PASS: encrypted central and offline stores run independently; remote client authentication, local bootstrap and restart with the original keys.');
  }finally{try{stop()}catch{serverProcess?.kill()}trust.remove();}
}
async function verifyOffline(root,exe) {
  assert.match(fs.readFileSync(path.join(root,'OFFLINE.cmd'),'ascii'),/--offline-workstation/);
  const process=spawn(exe,['--root',root,'--offline-workstation','--serve'],{stdio:'ignore'});
  const local='http://127.0.0.1:8081';
  const headers={'Content-Type':'application/json','X-Production-Request':'1',Origin:local};
  try{
    let ready=false;
    for(let i=0;i<70;i++){
      if(process.exitCode!==null)throw Error('Offline server exited '+process.exitCode);
      try{if((await fetch(local+'/health')).ok){ready=true;break}}catch{}
      await new Promise(r=>setTimeout(r,150));
    }
    assert.ok(ready,'Offline server readiness');
    const phrase='TestLocalOffline731849';
    assert.ok((await fetch(local+'/api/vault',{method:'POST',headers,body:JSON.stringify({phrase,confirm:phrase})})).ok);
    const result=await fetch(local+'/api/invoke',{method:'POST',headers,body:JSON.stringify({command:'network_status',args:{}})});
    assert.equal((await result.json()).result.maximum,1);
    const users=await fetch(local+'/api/invoke',{method:'POST',headers,body:JSON.stringify({command:'audit_list_users',args:{}})});
    assert.deepEqual((await users.json()).result,[]);
    const data=fs.readFileSync(path.join(root,'offline-data','production-cycle.db'));
    assert.notEqual(data.subarray(0,16).toString(),'SQLite format 3\0');
  }finally{
    try{execFileSync(exe,['--root',root,'--offline-workstation','--stop'],{stdio:'ignore',timeout:20000})}catch{process.kill()}
  }
}
main().catch(e=>{console.error(e);process.exitCode=1});
