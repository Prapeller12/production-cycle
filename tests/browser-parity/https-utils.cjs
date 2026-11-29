const fs=require('node:fs'),path=require('node:path'),https=require('node:https'),crypto=require('node:crypto'),{execFileSync}=require('node:child_process');
function prepare(root){
  const exe=path.join(root,'production-cycle-server.exe');
  execFileSync(exe,['--root',root,'--init'],{stdio:'ignore',timeout:20000});
  const cert=path.join(root,'server.cer'),der=fs.readFileSync(cert),thumb=crypto.createHash('sha1').update(der).digest('hex');
  // The Windows runner is disposable and elevated. CurrentUser Root can open
  // an interactive trust dialog. Machine Root is also read by Firefox enterprise roots.
  execFileSync('certutil.exe',['-f','-addstore','Root',cert],{stdio:'pipe',timeout:20000});
  return {pem:fs.readFileSync(path.join(root,'tls/server.pem')),remove(){execFileSync('certutil.exe',['-delstore','Root',thumb],{stdio:'pipe',timeout:20000})}};
}
function request(url,ca,post,cookie,origin){
  return new Promise((resolve,reject)=>{
    const body=post===undefined?null:Buffer.from(JSON.stringify(post));
    const headers=body?{'Content-Type':'application/json','X-Production-Request':'1','Content-Length':body.length}:{};
    if(cookie)headers.Cookie=cookie;if(origin)headers.Origin=origin;
    const req=https.request(url,{method:body?'POST':'GET',ca,rejectUnauthorized:true,headers,timeout:5000},res=>{const data=[];res.on('data',b=>data.push(b));res.on('end',()=>resolve({status:res.statusCode,headers:res.headers,body:Buffer.concat(data)}))});
    req.on('error',reject);req.on('timeout',()=>req.destroy(Error('HTTPS timeout')));req.end(body);
  });
}
module.exports={prepare,request};
