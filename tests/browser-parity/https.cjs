'use strict';
const fs=require('node:fs'),os=require('node:os'),path=require('node:path'),net=require('node:net'),assert=require('node:assert/strict'),{spawn,execFileSync}=require('node:child_process');
const tls=require('./https-utils.cjs'),[kit,work]=process.argv.slice(2);
async function main(){
  const root=path.join(work,'tls-concurrency');fs.cpSync(kit,root,{recursive:true});
  const ip=Object.values(os.networkInterfaces()).flat().find(a=>a.family==='IPv4'&&!a.internal)?.address;assert.ok(ip);
  const listener=net.createServer();await new Promise(r=>listener.listen(0,'0.0.0.0',r));const port=listener.address().port;await new Promise(r=>listener.close(r));
  const remote='https://'+ip+':'+port,local='https://127.0.0.1:'+port;
  const config=path.join(root,'config/server.json'),v=JSON.parse(fs.readFileSync(config,'utf8'));Object.assign(v,{listen:'0.0.0.0:'+port,publicUrl:remote,tls:true});fs.writeFileSync(config,JSON.stringify(v));
  const exe=path.join(root,'production-cycle-server.exe'),trust=tls.prepare(root);
  let process;
  async function start(){process=spawn(exe,['--root',root,'--serve'],{stdio:'ignore'});for(let i=0;i<90;i++){try{if((await tls.request(local+'/health',trust.pem)).status===200)return}catch{}await new Promise(r=>setTimeout(r,150))}throw Error('HTTPS readiness');}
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
    console.log('HTTPS PASS: remote client with verified certificate, protected local bootstrap, restart, original PIN, cookie expiry and encrypted database.');
  }finally{try{stop()}catch{process?.kill()}trust.remove();}
}
main().catch(e=>{console.error(e);process.exitCode=1});
