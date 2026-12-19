const fs=require('node:fs'),path=require('node:path'),net=require('node:net'),{spawn}=require('node:child_process');
async function launchYandexWindow(puppeteer,binary,work,downloadPath,startUrl){
  const probe=net.createServer();
  await new Promise((resolve,reject)=>{probe.once('error',reject);probe.listen(0,'127.0.0.1',resolve)});
  const port=probe.address().port;await new Promise(resolve=>probe.close(resolve));
  const profile=path.join(work,'yandex-visible-profile');fs.mkdirSync(profile,{recursive:true});
  const process=spawn(binary,['--user-data-dir='+profile,'--remote-debugging-port='+port,'--remote-debugging-address=127.0.0.1','--no-first-run','--no-default-browser-check',startUrl],{stdio:'ignore'});
  process.unref();
  try{
    const deadline=Date.now()+22000;
    while(Date.now()<deadline){
      let version;
      try{const response=await fetch('http://127.0.0.1:'+port+'/json/version',{signal:AbortSignal.timeout(800)});if(response.ok)version=await response.json()}catch{}
      if(version?.webSocketDebuggerUrl){
        return await puppeteer.connect({browserWSEndpoint:version.webSocketDebuggerUrl,defaultViewport:null,protocolTimeout:65000,downloadBehavior:{policy:'allow',downloadPath}});
      }
      await new Promise(resolve=>setTimeout(resolve,160));
    }
    throw Error('Visible Yandex did not expose its local browser automation port (launcher exit '+process.exitCode+').');
  }catch(error){if(process.exitCode===null)process.kill();throw error}
}
module.exports={launchYandexWindow};
