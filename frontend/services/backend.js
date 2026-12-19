'use strict';
(() => {
  const D=Production.domain,X=Production.exchange;
  const native=()=>Boolean(window.ProductionServer||(window.__TAURI__&&window.__TAURI__.core&&typeof window.__TAURI__.core.invoke==='function'));
  const localCommands={network_status:'local_status',network_login:'local_login',network_save_draft:'local_save_draft',network_logout:'local_logout',network_finish_eviction:'local_finish_eviction'};
  const invoke=(command,args={})=>window.ProductionServer?window.ProductionServer.invoke(command,args):window.__TAURI__.core.invoke(window.ProductionDesktop?(localCommands[command]||command):command,args);
  function toSnapshot(state){
    return {
      databaseId:Number.isSafeInteger(state.databaseId)?state.databaseId:null,
      baseRevision:typeof state.baseRevision==='string'?state.baseRevision:null,
      project:{
        ...(state.project.topic ? {topic:state.project.topic} : {}),
        name:state.project.name,
        orderNo:state.project.orderNo,
        initiator:state.project.initiator,
        executor:state.project.executor,
        enterprise:state.project.addressees,
        start:state.project.start,
        deadline:state.project.deadline
      },
      stages:state.stages.map(s=>({...s})),
      nextSeq:state.nextSeq
    };
  }
  function fromSnapshot(snapshot){
    if(!snapshot)return null;
    return {
      databaseId:Number.isSafeInteger(snapshot.databaseId)?snapshot.databaseId:null,
      baseRevision:typeof snapshot.baseRevision==='string'?snapshot.baseRevision:null,
      project:{
        ...(snapshot.project.topic ? {topic:snapshot.project.topic} : {}),
        name:snapshot.project.name,
        orderNo:snapshot.project.orderNo,
        initiator:snapshot.project.initiator,
        executor:snapshot.project.executor,
        addressees:snapshot.project.enterprise,
        start:snapshot.project.start,
        deadline:snapshot.project.deadline
      },
      stages:snapshot.stages.map(s=>({...s})),
      nextSeq:snapshot.nextSeq,
      collapsed:{}
    };
  }
  const issueMessages=items=>(items||[]).map(item=>typeof item==='string'?item:item.message||String(item));
  async function validate(state){
    if(!native())return D.validate(state);
    const result=await invoke('production_validate',{snapshot:toSnapshot(state)});
    return {errors:issueMessages(result.errors),warnings:issueMessages(result.warnings)};
  }
  async function save(state){
    if(!native())return false;
    return invoke('production_save_snapshot',{snapshot:toSnapshot(state)});
  }
  async function listAuditUsers(){
    if(!native())return [];
    return invoke('audit_list_users');
  }
  async function createAuditUser(input){
    if(!native())throw Error('Профили подписи доступны только в Windows-приложении.');
    return invoke('audit_create_user',{input});
  }
  async function authorizeAdmin(userId,pin){
    if(!native())throw Error('Вход администратора доступен только в Windows-приложении.');
    await invoke('audit_authorize_admin',{userId:Number(userId),pin});
    return true;
  }
  async function updateAuditUser(input){
    if(!native())throw Error('Управление пользователями доступно в Windows-приложении.');
    return invoke('audit_admin_update_user',{input});
  }
  async function deleteProject(projectId,revision,pin){
    return invoke('audit_delete_project',{projectId:Number(projectId),revision,pin});
  }
  async function deleteAuditUser(input){
    return invoke('audit_admin_delete_user',{input});
  }
  async function changePersonalPin(currentPin,newPin){
    return invoke('local_change_personal_pin',{currentPin,newPin});
  }
  async function auditUserStatistics(targetUserId,adminUserId,adminPin,from=null,to=null,offset=0){
    if(!native())throw Error('Статистика пользователя доступна в Windows-приложении.');
    return invoke('audit_admin_user_statistics',{targetUserId:Number(targetUserId),adminUserId:Number(adminUserId),adminPin,from:from||null,to:to||null,offset:Number(offset)});
  }
  async function saveSigned(state,confirmation){
    if(!native())throw Error('Подписанное сохранение доступно только в Windows-приложении.');
    return invoke('audit_save_snapshot',{snapshot:toSnapshot(state),userId:Number(confirmation.userId),pin:confirmation.pin,comment:confirmation.comment,evidence:confirmation.evidence||null});
  }
  async function listAuditEvents(projectId=null){
    if(!native())return [];
    return invoke('audit_list_events',{projectId:Number.isSafeInteger(projectId)?projectId:null});
  }
  async function verifyAuditLog(adminUserId,adminPin,projectId=null){
    if(!native())throw Error('Проверка журнала доступна только в Windows-приложении.');
    return invoke('audit_verify_log',{adminUserId:Number(adminUserId),adminPin,projectId:Number.isSafeInteger(projectId)?projectId:null});
  }
  async function load(orderNo){
    if(!native())return null;
    return fromSnapshot(await invoke('production_load_snapshot',{orderNo:String(orderNo||'').trim()}));
  }
  async function loadById(projectId){
    if(!native())return null;
    return fromSnapshot(await invoke('production_load_snapshot_by_id',{projectId:Number(projectId)}));
  }
  async function listProjects(){
    if(!native())return [];
    return invoke('production_list_projects');
  }
  async function listDeadlineControl(){
    if(!native())return [];
    return (await invoke('production_list_deadline_control'))||[];
  }
  async function listBackups(){
    if(!native())return [];
    return (await invoke('backup_list'))||[];
  }
  async function createBackup(adminUserId,adminPin){
    if(!native())throw Error('Резервные копии доступны только в Windows-приложении.');
    return invoke('backup_create',{adminUserId:Number(adminUserId),adminPin});
  }
  async function restoreBackup(fileName,adminUserId,adminPin,expectedCreatedAt){
    if(!native())throw Error('Восстановление доступно только в Windows-приложении.');
    return invoke('backup_restore',{fileName,adminUserId:Number(adminUserId),adminPin,expectedCreatedAt});
  }
  // Do not use sessionStorage for this ID. Duplicating a tab may copy that storage.
  let draftWindowId;
  function currentWindowId(){
    if(!draftWindowId){
      const bytes=window.crypto.getRandomValues(new Uint8Array(16));
      draftWindowId=Array.from(bytes,v=>v.toString(16).padStart(2,'0')).join('');
    }
    return draftWindowId;
  }
  async function networkStatus(inputOwner=null,watchProjectId=null){
    if(!native())return {enabled:false,active:true,occupied:1,maximum:1,evictionRequested:false};
    const args={};
    if(window.ProductionServer){
      if(Number.isSafeInteger(inputOwner))args.inputOwner=inputOwner;
      if(Number.isSafeInteger(watchProjectId))args.watchProjectId=watchProjectId;
    }
    const result=await invoke('network_status',args);
    return result&&typeof result.enabled==='boolean'?result:{enabled:false,active:true,occupied:1,maximum:1,evictionRequested:false};
  }
  async function networkLogin(userId,pin){
    if(!native())return {state:'standalone',occupied:1,maximum:1};
    return invoke('network_login',{userId:userId!==null&&userId!==undefined&&String(userId).trim()!==''&&Number.isSafeInteger(Number(userId))&&Number(userId)>0?Number(userId):null,pin:String(pin||'')});
  }
  async function networkSaveDraft(state,ownerId){
    if(!native())return {location:'standalone',savedAt:new Date().toISOString()};
    const args={snapshot:toSnapshot(state)};
    if(window.ProductionServer){args.ownerId=ownerId;args.windowId=currentWindowId()}
    return invoke('network_save_draft',args);
  }
  async function networkLogout(){
    if(!native())return true;
    await invoke('network_logout');return true;
  }
  async function networkFinishEviction(){
    if(!native())return true;
    await invoke('network_finish_eviction');return true;
  }
  function localDictionary(kind,state){
    const values=[];
    if(kind==='projectName')values.push(state.project.name);
    if(kind==='initiator')values.push(state.project.initiator);
    if(kind==='executor')values.push(state.project.executor,...state.stages.map(s=>s.executor));
    if(kind==='enterprise')values.push(state.project.addressees,...state.stages.map(s=>s.addressees));
    if(kind==='stageTitle')values.push(...state.stages.map(s=>s.title));
    const counts=new Map();for(const raw of values){const value=String(raw||'').trim();if(value)counts.set(value,(counts.get(value)||0)+1)}
    return [...counts].sort((a,b)=>a[0].localeCompare(b[0],'ru')).map(([value,usageCount])=>({value,usageCount,projectCount:1}));
  }
  async function listDictionary(kind,state){return native()?invoke('production_list_dictionary',{kind}):localDictionary(kind,state)}
  async function replaceDictionaryValue(kind,fromValue,toValue,confirmation=null){
    if(!native())throw Error('Изменение базы справочников доступно только в Windows-приложении.');
    if(!confirmation)throw Error('Для изменения справочника требуется подпись.');
    return invoke('audit_replace_dictionary_value',{kind,fromValue,toValue,userId:Number(confirmation.userId),pin:confirmation.pin,comment:confirmation.comment});
  }
  async function exportPair(state){
    if(!native())return X.exportPair(state);
    const bundle=await invoke('production_export_txt',{snapshot:toSnapshot(state)});
    return {out:bundle.outgoingText,in:bundle.incomingText,outFileName:bundle.outgoingFileName,inFileName:bundle.incomingFileName};
  }
  async function excelTemplate(){
    const template=Production.importTemplate;
    if(!template||!template.fileName||!template.base64)throw Error('В комплекте отсутствует образец Excel. Распакуйте новый ZIP целиком.');
    return {fileName:template.fileName,base64:template.base64,sha256:template.sha256};
  }
  async function claimOnboarding(){return (window.ProductionServer||window.ProductionDesktop)?invoke('ui_claim_onboarding'):{show:false}}
  async function importExcel(file){
    if(!window.ProductionServer&&!window.ProductionDesktop)throw Error('Импорт Excel доступен в программе.');
    if(!file||!String(file.name||'').toLowerCase().endsWith('.xlsx'))throw Error('Выберите файл .xlsx по образцу программы.');
    if(!file.size||file.size>5*1024*1024)throw Error('Файл пуст или превышает 5 МиБ.');
    const base64=await new Promise((resolve,reject)=>{const reader=new FileReader();reader.onerror=()=>reject(Error('Не удалось прочитать Excel.'));reader.onload=()=>{try{const bytes=new Uint8Array(reader.result),parts=[];for(let i=0;i<bytes.length;i+=8192)parts.push(String.fromCharCode.apply(null,bytes.subarray(i,i+8192)));resolve(btoa(parts.join('')))}catch(error){reject(error)}};reader.readAsArrayBuffer(file)});
    const result=await invoke('production_import_excel',{fileName:file.name,base64});
    return {state:fromSnapshot(result.snapshot),rows:result.rows,warnings:result.warnings};
  }
  async function report(state){
    if(!native())return D.report(state);
    const value=await invoke('production_get_management_report',{snapshot:toSnapshot(state)});
    return {
      rows:value.stages.map(row=>({stage:row.stage,depth:row.depth,visualStatus:row.visualStatus,daysRemaining:row.daysRemaining,completionConfirmation:row.completionConfirmation||null})),
      counts:{new:value.counts.newCount,work:value.counts.work,hold:value.counts.hold,done:value.counts.done,overdue:value.counts.overdue},
      total:value.counts.total,
      donePercent:value.counts.donePercent,
      dueSoon:value.counts.dueWithin7Days,
      overdueHeld:value.overdueHeld,
      status:value.status,
      projectDays:value.projectDays,
      projectOverdue:value.projectOverdue
    };
  }
  async function saveStatisticsFile(name,text){if(!native())throw Error('Экспорт доступен в программе.');return invoke('save_statistics_file',{name,text});}
  async function printStatistics(){
    if(window.__TAURI__?.core?.invoke)return window.__TAURI__.core.invoke('print_report');
    return window.print();
  }
  async function loadStatisticsPreferences(){if(!native())throw Error('Для персональных настроек нужен вход в программу.');return invoke('statistics_preferences_load');}
  async function saveStatisticsPreferences(settings,expectedRevision,ownerToken){return invoke('statistics_preferences_save',{settings,expectedRevision,ownerToken});}
  async function saveStatisticsPreferencesDraft(settings,expectedRevision,ownerToken){return invoke('statistics_preferences_save_draft',{settings,expectedRevision,ownerToken});}
  async function clearStatisticsPreferencesDraft(ownerToken){return invoke('statistics_preferences_clear_draft',{ownerToken});}
  Production.backend=Object.freeze({loadStatisticsPreferences,saveStatisticsPreferences,saveStatisticsPreferencesDraft,clearStatisticsPreferencesDraft,saveStatisticsFile,printStatistics,native,toSnapshot,fromSnapshot,validate,save,saveSigned,listAuditUsers,createAuditUser,authorizeAdmin,updateAuditUser,deleteProject,deleteAuditUser,changePersonalPin,auditUserStatistics,listAuditEvents,verifyAuditLog,load,loadById,listProjects,listDeadlineControl,listBackups,createBackup,restoreBackup,networkStatus,networkLogin,networkLogout,networkSaveDraft,networkFinishEviction,listDictionary,replaceDictionaryValue,exportPair,report,excelTemplate,importExcel,claimOnboarding});
})();
