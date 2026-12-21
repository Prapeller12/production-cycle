'use strict';
(() => {
  if(!window.__PRODUCTION_SERVER__?.enabled)return;
  const headers={'Content-Type':'application/json','X-Production-Request':'1'};
  const fullFileCommands=new Set(['exchange_preview','exchange_commit','exchange_bootstrap_preview','exchange_bootstrap_commit','exchange_sync_preview','exchange_sync_commit','exchange_single_preview','exchange_single_commit','exchange_single_catalog']);
  function save(blob,name){
    const url=URL.createObjectURL(blob),link=document.createElement('a');
    link.href=url;link.download=name;document.body.append(link);link.click();link.remove();
    setTimeout(()=>URL.revokeObjectURL(url),60000);
    return name;
  }
  async function invoke(command,args={}){
    if(command==='save_statistics_file'){
      if(!/^[^/\\]+\.(csv|json)$/i.test(args.name))throw Error('Недопустимое имя статистического отчёта.');
      await invoke('validate_statistics_export',args);
      return save(new Blob(['\uFEFF',args.text.replace(/^\uFEFF+/,'')],{type:args.name.endsWith('.json')?'application/json':'text/csv;charset=utf-8'}),args.name);
    }
    const project=command==='exchange_single_export',download=project||command==='exchange_export';
    const path=project?'/api/download/project':download?'/api/download':fullFileCommands.has(command)?'/api/exchange':'/api/invoke';
    let reply;
    try{reply=await fetch(path,{method:'POST',credentials:'same-origin',cache:'no-store',headers,body:JSON.stringify(download?args:{command,args})});}
    catch{throw Error('Нет соединения с сервером. Проверьте подключение перед повторным сохранением.');}
    if(download&&reply.ok){
      const name=(project?/filename="(ProductionCycle-[a-z0-9-]+\.pcproj)"/i:/filename="(ProductionCycle-[a-z0-9-]+\.pcdb)"/i).exec(reply.headers.get('Content-Disposition')||'')?.[1];
      if(!name)throw Error('Сервер не передал имя файла базы.');
      return save(await reply.blob(),name);
    }
    const body=await reply.json();
    if(!reply.ok||!body.ok)throw Error(body.error||'Не удалось выполнить операцию.');
    return body.result;
  }
  // Session cookies survive refresh and opening another tab. The explicit logout
  // button and server-side inactivity timeout release the workstation.
  window.ProductionServer={invoke};
})();
