
(() => {
'use strict';
const {STATUS}=Production.config;
const D=Production.domain, J=Production.projectFile, B=Production.backend;
function emptyProject(){return {databaseId:null,project:{name:'',orderNo:'',initiator:'',executor:'',addressees:'',start:'',deadline:''},stages:[],nextSeq:1,collapsed:{}}}
let state=emptyProject();
let interruptedWorkspace=null;
let editStageUid=null, previewKind='out', exportCache=null,completionFilter='active',activeView='registry',ganttScale='quarter',hideDependentStages=false,structureCollapsed=true,importFile=null,importCandidate=null,importReadVersion=0,dictionaryEntries=[],deadlineControlItems=[],auditUsers=[],pendingSignatureAction=null,persistedStatuses=new Map(),adminSession=null,onboardingStep=0;
let networkMode=false,networkSessionActive=false,networkSessionUserId=null,networkSessionRole=null,networkTimer=null,networkDraftTimer=null,lastNetworkDraftFingerprint='',networkEvictionStarted=false,networkTransition=false,networkPollPending=null,networkDraftPending=null,networkEpoch=0;
let showDeletedUsers=false, onlineUserIds=new Set();
const modalReturnFocus=new Map();
let statisticsController=null;

const $=id=>document.getElementById(id);
const autonomous=Boolean(window.__PRODUCTION_SERVER__?.autonomous);
if(autonomous){
  $('autonomousNotice').hidden=false;
  document.title+=' · Автономная версия';
  $('localHelpOpen').onclick=()=>$('localHelp').showModal();
  $('adminSetupIntro').querySelector('span').textContent='Автономная версия · Первый запуск';
  $('adminSetupIntro').querySelector('p').textContent='Это новая пустая база для вашего профиля Windows. Укажите ФИО и придумайте PIN. Импорт нужен только для переноса прежних данных.';
}
if(window.__PRODUCTION_SERVER__?.testEdition){
  $('testEditionNotice').hidden=false;
  document.title='ТЕСТ · '+document.title;
}
const userAdministration=window.ProductionUserAdministration.create({container:$('adminUserManagement'),backend:B,getAdmin:()=>adminSession,getEpoch:()=>networkEpoch,onSaved:async user=>{if(adminSession?.id===user.id){adminSession={...user};$('adminSessionLabel').textContent='Администратор: '+user.displayName;}await refreshAuditUsers();}});
$('auditUsers').addEventListener('click',async event=>{if(!adminSession)return;const button=event.target.closest('[data-admin-user-edit],[data-admin-user-statistics]');if(!button)return;const edit=button.dataset.adminUserEdit,user=auditUsers.find(item=>item.id===Number(edit||button.dataset.adminUserStatistics));if(user){if(edit)userAdministration.edit(user);else userAdministration.statistics(user);}});
$('refreshAuditDirectory').addEventListener('click',async event=>{
 const button=event.currentTarget;
 button.disabled=true;
 try{await Promise.all([refreshAuditUsers(),pollNetworkSession()]);}catch(error){message('err','Не удалось обновить пользователей: '+error);}
 finally{button.disabled=false;}
});
$('toggleDeletedUsers').addEventListener('click',()=>{
 if(!adminSession)return;
 showDeletedUsers=!showDeletedUsers;
 if(!showDeletedUsers)userAdministration.closeDeleted();
 renderAuditUserList();
});
const els={projectName:$('projectName'),orderNo:$('orderNo'),initiator:$('initiator'),executor:$('executor'),projectAddressees:$('projectAddressees'),projectStart:$('projectStart'),projectDeadline:$('projectDeadline')};

function clean(v){return String(v??'').trim()}
function safeOrderToken(v){return D.orderToken(v)}
function rootId(){return safeOrderToken(state.project.orderNo)}
function stageId(s){return D.stageId(state,s)}
function uid(){if(crypto.randomUUID)return 'u'+crypto.randomUUID();const bytes=new Uint8Array(16);crypto.getRandomValues(bytes);return 'u'+Array.from(bytes,value=>value.toString(16).padStart(2,'0')).join('')}
function byUid(id){return state.stages.find(s=>s.uid===id)||null}
function childrenOf(parentUid){return D.children(state,parentUid)}
function hasChildren(id){return childrenOf(id).length>0}
function directChildCount(id){return childrenOf(id).length}
function fullDate(v){return D.fullDate(v)}
function isoToday(){return D.today()}
function daysLeft(v){return D.daysLeft(v,isoToday())}
function deadlineRelation(s){if(!D.validDate(s.deadline)||!D.validDate(state.project.deadline))return'';return s.deadline===state.project.deadline?'equal':s.deadline>state.project.deadline?'beyond':''}
function derivedStageVisualStatus(s){return D.visualStatus(s,isoToday())}
function rootVisualStatus(){return D.projectStatus(state,isoToday())}
function statusText(k){return k==='overdue'?'Просрочено':STATUS[k]||k}
function escapeHtml(s){return String(s??'').replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#039;'}[c]))}
function icon(name,extra=''){return `<svg class="ui-icon ui-icon-${name}${extra?' '+extra:''}" viewBox="0 0 24 24" aria-hidden="true" focusable="false"><use href="#ui-icon-${name}" xmlns:xlink="http://www.w3.org/1999/xlink" xlink:href="#ui-icon-${name}"></use></svg>`}
function hydrateStaticIcons(root=document){root.querySelectorAll('span.ui-icon').forEach(source=>{const token=Array.from(source.classList).find(name=>name.startsWith('ui-icon-'));if(!token)return;const name=token.slice(8),extra=Array.from(source.classList).filter(value=>value!=='ui-icon'&&value!==token).join(' '),template=document.createElement('div');template.innerHTML=icon(name,extra);source.parentNode.replaceChild(template.firstElementChild,source)})}
function rememberPersistedStatuses(){persistedStatuses=new Map(state.stages.map(stage=>[stage.uid,stage.status]))}
function newlyCompletedStages(model=state){return model.stages.filter(stage=>stage.status==='done'&&persistedStatuses.get(stage.uid)!=='done')}
function cloneState(model=state){return {databaseId:model.databaseId,baseRevision:model.baseRevision,project:{...model.project},stages:model.stages.map(stage=>({...stage})),nextSeq:model.nextSeq,collapsed:{...(model.collapsed||{})}}}
function stageByUid(model,id){return model.stages.find(stage=>stage.uid===id)||null}
function completionTargets(model,uids){const wanted=new Set(uids||[]);return model.stages.filter(stage=>wanted.has(stage.uid))}
function updateFromForm(){for(const [k,el] of Object.entries(els)){const key=k==='projectName'?'name':k==='projectAddressees'?'addressees':k==='projectStart'?'start':k==='projectDeadline'?'deadline':k;state.project[key]=clean(el.value)}render(false)}
function syncForm(){els.projectName.value=state.project.name;els.orderNo.value=state.project.orderNo;els.initiator.value=state.project.initiator;els.executor.value=state.project.executor;els.projectAddressees.value=state.project.addressees||'';els.projectStart.value=state.project.start;els.projectDeadline.value=state.project.deadline}
Object.values(els).forEach(el=>el.addEventListener('input',updateFromForm));
hydrateStaticIcons();

const primaryStageButton=document.createElement('button');primaryStageButton.className='btn primary stage-primary-btn';primaryStageButton.innerHTML=icon('plus')+'Создать этап';primaryStageButton.onclick=()=>openStageModal(null);
function placePrimaryStageButton(){const emptySlot=$('emptyStageButtonSlot'),inlineSlot=$('inlineStageButtonSlot'),wrap=document.querySelector('.table-wrap');if(state.stages.length){wrap.classList.add('has-stages');inlineSlot.appendChild(primaryStageButton)}else{wrap.classList.remove('has-stages');emptySlot.appendChild(primaryStageButton)}}

function stageMatchesFilter(s){return completionFilter==='all'||(completionFilter==='done'?s.status==='done':s.status!=='done')}
function renderStructure(){
 const box=$('structureTree');
 if(!state.project.name&&!state.project.orderNo&&!state.stages.length){box.innerHTML='<div class="structure-empty">Заполните основной проект и добавьте этапы — здесь появится схема подчинённости.</div>';return}
 function nodeHtml(label,title,executor,deadline,isRoot=false){return `<div class="structure-node ${isRoot?'root-node':''}"><span class="tree-id">${escapeHtml(label)}</span><span class="tree-name">${escapeHtml(title||'Без названия')}</span>${executor?`<span class="tree-meta">${escapeHtml(executor)}</span>`:''}${deadline?`<span class="tree-meta">до ${escapeHtml(fullDate(deadline))}</span>`:''}</div>`}
 const ul=document.createElement('ul'),root=document.createElement('li');root.innerHTML=nodeHtml('Заказ № '+rootId(),state.project.name,state.project.executor,state.project.deadline,true);ul.appendChild(root);const parents=new Map([[null,root]]);
 for(const {stage:s} of D.preorder(state)){const parent=parents.get(s.parentUid||null);if(!parent)continue;let children=Array.from(parent.children).find(e=>e.tagName==='UL');if(!children){children=document.createElement('ul');parent.appendChild(children)}const li=document.createElement('li');li.innerHTML=nodeHtml(stageId(s),s.title,s.executor,s.deadline);children.appendChild(li);parents.set(s.uid,li)}box.replaceChildren(ul);
}
function toggleStructure(){structureCollapsed=!structureCollapsed;$('structureContent').classList.toggle('collapsed',structureCollapsed);$('toggleStructureBtn').querySelector('.structure-toggle-label').textContent=structureCollapsed?'Развернуть':'Свернуть';$('toggleStructureBtn').setAttribute('aria-expanded',String(!structureCollapsed))}

function buildStructurePrint(){
 const p=state.project,rootLabel=`Заказ № ${rootId()||'—'}`;
 const rows=[`<div class="structure-print-row root" style="--depth:0"><div class="structure-print-node"><span class="structure-print-id">${escapeHtml(rootLabel)}</span><strong>${escapeHtml(p.name||'Без названия')}</strong><span>${escapeHtml(p.executor||'Исполнитель не указан')}</span><span>до ${escapeHtml(fullDate(p.deadline)||'—')}</span></div></div>`];
 for(const {stage:s,depth} of D.preorder(state)){const parent=s.parentUid?stageId(byUid(s.parentUid)):rootLabel,visual=derivedStageVisualStatus(s);rows.push(`<div class="structure-print-row" style="--depth:${depth+1}${document.documentMode?';margin-left:'+((depth+1)*4)+'mm':''}"><div class="structure-print-connector">↳</div><div class="structure-print-node"><span class="structure-print-id">${escapeHtml(stageId(s))}</span><strong>${escapeHtml(s.title)}</strong><span>${escapeHtml(s.executor)}</span><span>${escapeHtml(statusText(visual))}</span><span>до ${escapeHtml(fullDate(s.deadline))}</span><small>Подчинён: ${escapeHtml(parent)}</small></div></div>`)}
 $('structurePrint').innerHTML=`<div class="structure-print-header"><div><h1>Структура подчинённости</h1><div>${escapeHtml(rootLabel)} · ${escapeHtml(p.name||'Без названия')}</div></div><div>Сформировано: ${reportGeneratedAt()}<br>Этапов: ${state.stages.length}</div></div><div class="structure-print-tree">${rows.join('')}</div>`;
}
function preparePrintPage(size='A4',margin=8){
 let style=$('activePrintPage');if(!style){style=document.createElement('style');style.id='activePrintPage';document.head.appendChild(style)}
 const rules=`@page{size:${size} landscape;margin:${margin}mm}`;if(style.styleSheet)style.styleSheet.cssText=rules;else style.textContent=rules;
}
function clearPrintPage(){const style=$('activePrintPage');if(style)style.parentNode.removeChild(style)}
function printFailure(error,restore=null){if(restore)restore();message('err','Не удалось открыть печать: '+String(error&&error.message||error)+'. Повторите попытку или откройте этот адрес в другом установленном браузере.')}
function invokePrintDialog(restore){try{if(window.__TAURI__)window.__TAURI__.core.invoke('print_report').catch(error=>printFailure(error,restore));else window.print()}catch(error){printFailure(error,restore)}}
function schedulePrint(restore){let called=false;const run=()=>{if(called)return;called=true;clearTimeout(fallback);invokePrintDialog(restore)};const fallback=setTimeout(run,180);requestAnimationFrame(()=>requestAnimationFrame(run))}
function printStructure(){
 if(!state.project.name&&!state.project.orderNo&&!state.stages.length){message('err','Заполните проект для печати структуры подчинённости.');return}
 try{
 buildStructurePrint();preparePrintPage('A4',10);const oldTitle=document.title;document.body.classList.add('print-structure');document.title=`Структура Заказ ${fileSafe(state.project.orderNo)}`;
 let restored=false;const restore=()=>{if(restored)return;restored=true;document.body.classList.remove('print-structure');$('structurePrint').innerHTML='';document.title=oldTitle;clearPrintPage();window.removeEventListener('afterprint',restore)};window.addEventListener('afterprint',restore);
 message('ok','Структура подчинённости подготовлена к печати в A4, альбомная ориентация. Если окно печати не появилось, нажмите Ctrl+P.');
 void $('structurePrint').offsetWidth;schedulePrint(restore)
 }catch(error){printFailure(error)}
}

function render(showMessage=false){
 updateSavedState();updateUserActions();
 const context=state.project.name||state.project.orderNo?`${state.project.orderNo?'Заказ № '+state.project.orderNo+' · ':''}${state.project.name||'Без названия'}`:'Новый проект';
 $('projectContext').textContent=context;$('workspaceTitle').textContent=context;$('taskCounter').textContent=`Этапов: ${state.stages.length}`;renderStructure();
 const counts={work:0,done:0,overdue:0,new:0,hold:0};state.stages.forEach(s=>counts[derivedStageVisualStatus(s)]++);
 $('sumWork').textContent=counts.work;$('sumDone').textContent=counts.done;$('sumOverdue').textContent=counts.overdue;$('sumNew').textContent=counts.new;$('sumHold').textContent=counts.hold;
 const body=$('treeBody');body.innerHTML='';
 if(state.project.name||state.project.orderNo||state.stages.length){body.appendChild(makeRootRow());}
 let visible=0;
 for(const {stage:s,depth} of D.visibleStageRows(state,{hideDependents:hideDependentStages,honorCollapsed:true})){if(stageMatchesFilter(s)){visible++;body.appendChild(makeStageRow(s,depth+1))}}
 $('showDoneStages').setAttribute('aria-pressed',String(completionFilter==='done'));
 $('showDoneStages').disabled=!counts.done && completionFilter!=='done';
 $('showDoneStages').title=completionFilter==='done'?'Вернуться ко всем этапам':'Показать выполненные этапы, включая зависимые';
 const hidden=state.stages.length-visible;
 $('stageFilterHint').hidden=!hidden || (visible>0 && completionFilter!=='active');
 $('hiddenStageCount').textContent=visible===0
   ? 'В реестре '+state.stages.length+' эт. Все строки скрыты фильтром или свёрнуты.'
   : 'Показано '+visible+' из '+state.stages.length+'. '+(counts.done?'Фильтр скрывает выполненные этапы ('+counts.done+').':'Часть этапов свёрнута или скрыта.');
 $('emptyState').style.display=state.stages.length?'none':'block';placePrimaryStageButton();
 renderGantt();
 scheduleNetworkDraft();
 if(showMessage)message('ok','Структура обновлена.');
}
function setDependentStageVisibility(hidden){
 hideDependentStages=hidden;$('hideDependentStages').checked=hidden;$('ganttHideDependentStages').checked=hidden;
 if(hidden)state.collapsed.__root=false;
}
function makeRootRow(){const tr=document.createElement('tr');tr.className='root';const st=rootVisualStatus(),dl=daysLeft(state.project.deadline);tr.innerHTML=`
<td data-label="Действия"><button class="btn small" aria-label="${state.collapsed.__root?'Развернуть':'Свернуть'} все этапы" data-act="toggleRoot">${icon('chevron-down',state.collapsed.__root?'root-toggle-collapsed':'')}<span>${state.collapsed.__root?'Развернуть':'Свернуть'}</span></button></td>
<td data-label="ID"><span class="id-badge">Заказ № ${escapeHtml(rootId())}</span></td>
<td data-label="Проект"><div class="tree-cell"><span class="node-icon">З</span><div><span class="node-title">${escapeHtml(state.project.name||'Без названия')}</span><span class="subnote">Основной проект · Заказ № ${escapeHtml(state.project.orderNo||'—')}</span></div></div></td>
<td data-label="Исполнитель">${escapeHtml(state.project.executor||'—')}</td><td data-label="Инициатор">${escapeHtml(state.project.initiator||'—')}</td>
<td data-label="Статус"><span class="status-badge ${st}"><span class="status-dot ${st}"></span>${statusText(st)}</span></td>
<td data-label="Начало">${fullDate(state.project.start)||'—'}</td><td data-label="Срок исполнения" class="deadline ${dl!==null&&dl<0&&st!=='done'?'overdue':''}">${fullDate(state.project.deadline)||'—'}</td>
<td data-label="Осталось" class="left ${dl!==null&&dl<0&&st!=='done'?'overdue':dl!==null&&dl<=7?'soon':''}">${st==='done'?'—':dl===null?'—':dl<0?`Просрочено на ${Math.abs(dl)} дн.`:dl===0?'Сегодня':`${dl} дн.`}</td>`;
 tr.querySelector('[data-act="toggleRoot"]').onclick=()=>{state.collapsed.__root=!state.collapsed.__root;render()};return tr}
function makeStageRow(s,depth){const tr=document.createElement('tr');tr.dataset.stageUid=s.uid;const st=derivedStageVisualStatus(s),dl=daysLeft(s.deadline),kids=hasChildren(s.uid),deadlineState=deadlineRelation(s);if(deadlineState==='beyond')tr.classList.add('deadline-beyond-project');const deadlineWarning=deadlineState==='equal'?'<span class="deadline-warning" title="Срок этапа равен сроку основного проекта" aria-label="Срок этапа равен сроку основного проекта">!</span>':'';const leftText=st==='done'?'—':dl===null?'—':dl<0?`Просрочено на ${Math.abs(dl)} дн.`:dl===0?'Сегодня':`${dl} дн.`;tr.innerHTML=`
<td data-label="Действия"><div class="row-actions"><button class="btn small" aria-label="Открыть этап ${escapeHtml(stageId(s))}" data-act="edit">${icon('edit')}Открыть</button><button class="btn small" aria-label="Копировать этап ${escapeHtml(stageId(s))}" title="Создать новый этап по образцу выбранного, без зависимых этапов и подтверждения выполнения" data-act="copy">${icon('copy')}Копировать</button></div></td>
<td data-label="ID"><span class="id-badge">${escapeHtml(stageId(s))}</span></td>
<td data-label="Этап / структура"><div class="tree-cell"><span class="tree-prefix" style="--depth:${Math.max(1,depth)};width:${Math.max(1,depth)*15}px"></span><button class="expander ${kids?'':'placeholder'}" aria-expanded="${String(!state.collapsed[s.uid])}" aria-label="${state.collapsed[s.uid]?'Развернуть':'Свернуть'} зависимые этапы ${escapeHtml(stageId(s))}" title="${state.collapsed[s.uid]?'Развернуть зависимые этапы':'Свернуть зависимые этапы'}" data-act="toggle">${icon('chevron-right')}</button><span class="node-icon">Э</span><div><span class="node-title">${escapeHtml(s.title)}</span><span class="connection-chip">${escapeHtml(s.parentUid?stageId(byUid(s.parentUid)):'Заказ № '+rootId())}</span>${deadlineState==='beyond'?'<span class="deadline-text-warning">Срок позже срока проекта</span>':''}</div></div></td>
<td data-label="Исполнитель">${escapeHtml(s.executor)}</td><td data-label="Адресат">${escapeHtml(s.addressees||'—')}</td><td data-label="Статус"><span class="status-badge ${st}"><span class="status-dot ${st}"></span>${statusText(st)}</span></td><td data-label="Начало">${fullDate(s.start)}</td><td data-label="Срок исполнения" class="deadline ${dl!==null&&dl<0&&st!=='done'?'overdue':''}">${fullDate(s.deadline)}</td><td data-label="Осталось" class="left ${dl!==null&&dl<0&&st!=='done'?'overdue':dl!==null&&dl<=7?'soon':''}">${leftText}${deadlineWarning}</td>`;
 tr.querySelector('[data-act="edit"]').onclick=()=>openStageModal(s.parentUid,s.uid);tr.querySelector('[data-act="copy"]').onclick=()=>copyStage(s.uid);tr.querySelector('[data-act="toggle"]').onclick=()=>{state.collapsed[s.uid]=!state.collapsed[s.uid];render()};return tr}

function descendants(id){return D.descendants(state,id)}
function completeRootProject(){if(!state.stages.length){message('err','В основном проекте нет этапов для завершения.');return}const completionStageUids=state.stages.filter(stage=>persistedStatuses.get(stage.uid)!=='done').map(stage=>stage.uid);if(!completionStageUids.length){message('ok','Основной проект уже выполнен.');return}if(!confirm(`Завершить основной проект и все незавершённые этапы (${completionStageUids.length})?`))return;const candidate=cloneState();for(const stage of candidate.stages)stage.status='done';openSignature({type:'save',state:candidate,completionStageUids,completionScopeLabel:'Будет завершён основной проект и все его этапы:',defaultComment:`Завершение основного проекта Заказ № ${rootId()}`})}
function updateCompletionScope(){const s=editStageUid?byUid(editStageUid):null,branch=s?[s.uid,...descendants(s.uid)]:[],completing=$('stageStatus').value==='done'&&persistedStatuses.get(s?.uid)!=='done',show=Boolean(s&&branch.length>1&&completing);$('completionScopeField').classList.toggle('visible',show);$('completionScopeField').classList.toggle('danger-selection',show&&$('completionScope').value==='branch');$('completionScopeHelp').textContent=show?($('completionScope').value==='branch'?`Массовое действие: будут завершены ${branch.length} этапа(ов), включая все зависимые.`:`Безопасный вариант: завершится только выбранный этап; ${branch.length-1} зависимых этапов останутся без изменений.`):'';$('saveStageBtn').innerHTML=completing?icon('chevron-right')+'Перейти к подтверждению':icon('check')+'Применить к проекту'}
function clearStageErrors(){const error=$('stageFormError');error.innerHTML='';['stageTitle','stageParent','stageExecutor','stageAddressees','stageStart','stageDeadline','stageStatus','completionScope'].forEach(id=>$(id).removeAttribute('aria-invalid'))}
function stageError(text,fieldIds=[]){const error=$('stageFormError');error.innerHTML=`<div class="notice err">${escapeHtml(text)}</div>`;fieldIds.forEach(id=>$(id).setAttribute('aria-invalid','true'));const first=fieldIds.length?$(fieldIds[0]):error;first.focus();return false}
function openStageModal(parentUid=null,editUid=null){editStageUid=editUid;clearStageErrors();const s=editUid?byUid(editUid):null,source=s||(parentUid?byUid(parentUid):state.project)||state.project;$('stageModalTitle').textContent=s?'Редактирование этапа':'Новый этап';
 // A completed navigation notice must not cover editor controls on narrow IE windows.
 if($('messageArea').querySelector('.notice.ok'))clearMessage();
 const parentSel=$('stageParent');parentSel.innerHTML=`<option value="">Заказ № ${escapeHtml(rootId())} — основной проект</option>`;const blocked=editUid?descendants(editUid):new Set();if(editUid)blocked.add(editUid);
 for(const {stage:x,depth} of D.preorder(state)){if(!blocked.has(x.uid)){const o=document.createElement('option');o.value=x.uid;o.textContent='— '.repeat(depth)+stageId(x)+' · '+x.title;parentSel.appendChild(o)}}
 $('stageTitle').value=s?s.title:'';$('stageExecutor').value=source.executor||'';$('stageAddressees').value=source.addressees||'';$('stageStart').value=source.start||isoToday();$('stageDeadline').value=source.deadline||'';$('stageStatus').value=s?s.status:'new';$('stageComment').value=s?(s.comment||''):'';parentSel.value=s?(s.parentUid||''):(parentUid||'');$('completionScope').value='stage';
 const seq=s?s.seq:state.nextSeq;$('stageIdPreview').textContent=rootId()+'-'+String(seq).padStart(3,'0');$('deleteStageBtn').hidden=!s;$('createChildStageBtn').hidden=!s;updateCompletionScope();window.ProductionDbExchange.stageNotes(state.databaseId,editUid);openModal('stageModal')}
function createChildFromOpenStage(){const parentUid=editStageUid;if(!parentUid)return;closeModal('stageModal');openStageModal(parentUid,null)}
function copyStage(sourceUid){
 const source=byUid(sourceUid);if(!source)return;
 openStageModal(source.parentUid||null);
 $('stageModalTitle').textContent='Копирование этапа';
 $('stageTitle').value=source.title+' — копия';
 $('stageExecutor').value=source.executor||'';$('stageAddressees').value=source.addressees||'';
 $('stageStart').value=source.start||'';$('stageDeadline').value=source.deadline||'';
 $('stageComment').value=source.comment||'';$('stageStatus').value='new';
 updateCompletionScope();$('stageTitle').focus();$('stageTitle').select();
}
function sameUidSet(left,right){return left.length===right.length&&left.every(uid=>right.includes(uid))}
function saveStage(){clearStageErrors();const title=clean($('stageTitle').value),executor=clean($('stageExecutor').value),addressees=clean($('stageAddressees').value),start=$('stageStart').value,deadline=$('stageDeadline').value,status=$('stageStatus').value,comment=clean($('stageComment').value),parentUid=$('stageParent').value||null;const missing=[];if(!title)missing.push('stageTitle');if(!executor)missing.push('stageExecutor');if(!addressees)missing.push('stageAddressees');if(!start)missing.push('stageStart');if(!deadline)missing.push('stageDeadline');if(!status)missing.push('stageStatus');if(missing.length)return stageError('Заполните выделенные обязательные поля этапа.',missing);if(start>deadline)return stageError('Дата начала этапа не может быть позже срока исполнения.',['stageStart','stageDeadline']);
 if(parentUid&&(parentUid===editStageUid||(editStageUid&&descendants(editStageUid).has(parentUid))||!byUid(parentUid)))return stageError('Выбран недопустимый головной этап.',['stageParent']);if(!D.validDate(start)||!D.validDate(deadline))return stageError('Проверьте даты этапа.',['stageStart','stageDeadline']);if([title,executor,addressees].some(v=>/[\t\r\n]/.test(v)))return stageError('Уберите TAB и переносы строк из текстовых полей.',['stageTitle','stageExecutor','stageAddressees']);
 const completing=status==='done'&&(!editStageUid||persistedStatuses.get(editStageUid)!=='done'),reopening=Boolean(editStageUid&&persistedStatuses.get(editStageUid)==='done'&&status!=='done'),candidate=cloneState();let editedUid=editStageUid;
 if(editStageUid){const s=stageByUid(candidate,editStageUid);Object.assign(s,{title,executor,addressees,start,deadline,status,comment,parentUid})}else{const siblings=childrenOf(parentUid);editedUid=uid();candidate.stages.push({uid:editedUid,seq:candidate.nextSeq++,sort:siblings.length+1,parentUid,title,executor,addressees,start,deadline,status,comment})}
 let completionStageUids=[];if(completing){completionStageUids=[editedUid];if(editStageUid&&$('completionScope').value==='branch'){completionStageUids=[editStageUid,...descendants(editStageUid)];for(const targetUid of completionStageUids){const target=stageByUid(candidate,targetUid);if(target&&target.status!=='done')target.status='done'}}completionStageUids=completionStageUids.filter(targetUid=>persistedStatuses.get(targetUid)!=='done')}
 if(completing&&B.native()){const actualUids=newlyCompletedStages(candidate).map(stage=>stage.uid);if(!sameUidSet(completionStageUids,actualUids)){const extras=actualUids.filter(uid=>!completionStageUids.includes(uid)).map(uid=>stageByUid(candidate,uid)).filter(Boolean).map(stage=>stageId(stage));return stageError(`Нельзя завершить только выбранный этап: в проекте уже отмечены как выполненные несохранённые этапы ${extras.join(', ')||'из другой группы этапов'}. Сначала сохраните или верните их в прежний статус.`,['stageStatus',...($('completionScopeField').classList.contains('visible')?['completionScope']:[])])}}
 closeModal('stageModal');if(completing&&B.native()){openSignature({type:'save',state:candidate,completionStageUids,primaryStageUid:editedUid,defaultComment:completionStageUids.length>1?`Завершение головного и зависимых этапов ${stageId(byUid(editStageUid))}`:`Завершение этапа ${stageId(stageByUid(candidate,editedUid))}`});return}
 if(reopening&&B.native()){openSignature({type:'save',state:candidate,requiredRoles:['admin'],primaryStageUid:editedUid,defaultComment:`Возврат этапа ${stageId(stageByUid(candidate,editedUid))} в работу`});return}
 state=candidate;render();refreshAutocomplete();if(completing&&completionFilter==='active')messageWithAction('info',`Этап ${stageId(stageByUid(candidate,editedUid))} выполнен и скрыт фильтром «Только невыполненные».`,'Показать все этапы',showAllStages);else message('ok','Изменения этапа применены. Подпишите и сохраните проект, чтобы записать их в базу.')}
function deleteStage(u){const s=byUid(u);if(!s)return;const kids=childrenOf(u);const msg=kids.length?`Удалить «${s.title}» и все его зависимые этапы? Это затронет не менее ${kids.length+1} элементов.`:`Удалить этап «${s.title}»?`;if(!confirm(msg))return;const del=new Set([u]);let changed=true;while(changed){changed=false;for(const x of state.stages)if(x.parentUid&&del.has(x.parentUid)&&!del.has(x.uid)){del.add(x.uid);changed=true}}state.stages=state.stages.filter(x=>!del.has(x.uid));closeModal('stageModal');editStageUid=null;render();message('ok',`Удалено элементов: ${del.size}. Для записи в базу подпишите и сохраните проект.`)}

function clearMessage(){const area=$('messageArea');area.innerHTML='';area.classList.remove('visible')}
function message(type,text){const area=$('messageArea');area.innerHTML=`<div class="notice ${type}"><span>${escapeHtml(text)}</span><button class="notice-close" aria-label="Закрыть уведомление">${icon('close')}</button></div>`;area.classList.add('visible');area.querySelector('.notice-close').onclick=clearMessage;if(type!=='err')setTimeout(()=>{if(area.textContent.includes(text))clearMessage()},8500)}
function messageWithAction(type,text,label,action){const area=$('messageArea');area.innerHTML=`<div class="notice ${type}"><span>${escapeHtml(text)}</span><button class="btn small" data-notice-action>${icon('chevron-right')}${escapeHtml(label)}</button><button class="notice-close" aria-label="Закрыть уведомление">${icon('close')}</button></div>`;area.classList.add('visible');area.querySelector('[data-notice-action]').onclick=()=>{action();clearMessage()};area.querySelector('.notice-close').onclick=clearMessage}
function selectStageFilter(mode,reveal=false){
 completionFilter=mode;$('completionFilter').value=mode;$('ganttCompletionFilter').value=mode;
 if(reveal){setDependentStageVisibility(false);state.collapsed={}}
 render();
}
function showAllStages(){selectStageFilter('all',true)}
async function showValidation(){let v;try{v=await B.validate(state)}catch(e){v={errors:['Backend: '+e],warnings:[]}}if(v.errors.length)message('err','Проверка не пройдена: '+v.errors.join(' · '));else if(v.warnings.length)message('warn','Ошибок нет: '+v.warnings.join(' · '));else message('ok','Проверка пройдена. Структура готова к экспорту двух TXT.');return v}

function reportGeneratedAt(){const d=new Date(),p=n=>String(n).padStart(2,'0');return `${p(d.getDate())}.${p(d.getMonth()+1)}.${d.getFullYear()} ${p(d.getHours())}:${p(d.getMinutes())}`}
function reportDaysText(v,status){const d=daysLeft(v);if(status==='done')return '—';if(d===null)return '—';if(d<0)return `просрочено ${Math.abs(d)} дн.`;if(d===0)return 'сегодня';return `${d} дн.`}
function reportDateHtml(value){const text=fullDate(value)||'—',parts=text.match(/^(\d{2}\.\d{2}\.)(\d{4})$/);return parts?`<span class="report-date-part">${parts[1]}</span><wbr><span class="report-date-part">${parts[2]}</span>`:escapeHtml(text)}
function reportStatusHtml(value){return escapeHtml(statusText(value)).replace('Просрочено','Просро&shy;чено').replace('Выполнено','Выпол&shy;нено').replace('Приостановлено','Приоста&shy;новлено')}
function reportDaysHtml(value,status){const text=reportDaysText(value,status);return text.startsWith('просрочено ')?`<span class="report-days-label">просро&shy;чено</span><span class="report-days-number">${escapeHtml(text.slice(11))}</span>`:escapeHtml(text)}
function confirmationDate(value){if(!value)return '—';const date=new Date(value);return Number.isNaN(date.getTime())?String(value):date.toLocaleString('ru-RU',{day:'2-digit',month:'2-digit',year:'numeric',hour:'2-digit',minute:'2-digit'})}
function buildPdfReport(model){
 const p=state.project,c=model.counts,total=model.total,donePct=model.donePercent,rootStatus=model.status,projectDays=model.projectDays;
 const dueSoon=model.dueSoon;
 const risks=[];if(c.overdue)risks.push(`<strong>Просрочено этапов:</strong> ${c.overdue}`);if(dueSoon)risks.push(`<strong>Срок в ближайшие 7 дней:</strong> ${dueSoon}`);if(c.hold)risks.push(`<strong>Приостановлено:</strong> ${c.hold}`);if(model.projectOverdue)risks.push('<strong>Срок исполнения проекта истёк.</strong>');if(model.overdueHeld)risks.push('<strong>Приостановленных этапов с истёкшим сроком:</strong> '+model.overdueHeld);if(!risks.length)risks.push('Отклонений по проверяемым срокам на дату отчёта не выявлено.');
 const projectRemaining=projectDays===null?'—':projectDays<0?`просрочено ${Math.abs(projectDays)} дн.`:projectDays===0?'срок сегодня':`${projectDays} дн.`;
 const field=(label,value,colspan=1)=>`<td class="report-field" colspan="${colspan}"><div class="report-field-label">${escapeHtml(label)}</div><div class="report-field-value">${escapeHtml(value||'—')}</div></td>`;
 // Reserve room for every digit of the last row number; take it from the title column.
 const indexWidth=Math.max(3.5,String(Math.max(1,total)).length*1.7+1.2);
 const rows=model.rows.map(({stage:s,depth,visualStatus,daysRemaining,completionConfirmation},i)=>{const st=visualStatus||derivedStageVisualStatus(s),d=Number.isInteger(daysRemaining)?daysRemaining:daysLeft(s.deadline),parent=s.parentUid?stageId(byUid(s.parentUid)):`Заказ № ${rootId()}`,rowClass=st==='overdue'?'report-overdue':st==='hold'?'report-hold':'';let confirmation='';if(st==='done'){confirmation=completionConfirmation?`<div class="report-confirmation"><b>Подтверждение:</b> ${escapeHtml(completionConfirmation.confirmer)} · ключ ${escapeHtml(completionConfirmation.keyFingerprint)} · ${escapeHtml(confirmationDate(completionConfirmation.createdAt))}<br>${escapeHtml(completionConfirmation.documentType)}: ${escapeHtml(completionConfirmation.documentReference)} · ${escapeHtml(completionConfirmation.comment)} · ${completionConfirmation.signatureValid?'подпись действительна':'подпись не прошла проверку'}</div>`:'<div class="report-confirmation legacy">Подтверждение отсутствует: этап был отмечен выполненным до внедрения подписанного журнала.</div>'}return `<tr class="${rowClass}"><td>${i+1}</td><td>${escapeHtml(stageId(s))}</td><td><div class="report-stage-name" style="padding-left:${Math.min(depth,4)*3}mm">${depth?'↳ ':''}${escapeHtml(s.title)}</div><div class="report-stage-parent" style="padding-left:${Math.min(depth,4)*3}mm">${s.parentUid?'Головной этап':'Основной проект'}: ${escapeHtml(parent)}</div>${confirmation}</td><td>${escapeHtml(s.executor)}</td><td><span class="report-status ${st}">${reportStatusHtml(st)}</span></td><td class="report-date">${reportDateHtml(s.start)}</td><td class="report-date">${reportDateHtml(s.deadline)}</td><td class="report-days ${d!==null&&d<0&&st!=='done'?'overdue':d!==null&&d<=7&&d>=0&&st!=='done'?'soon':''}">${reportDaysHtml(s.deadline,st)}</td></tr>`}).join('');
 $('pdfReport').innerHTML=`<div class="report-header"><div><div class="report-title">Отчёт по производственному проекту</div><div class="report-subtitle">Заказ № ${escapeHtml(p.orderNo||'—')} · ${escapeHtml(p.name||'Без названия')}</div></div><div class="report-meta">Сформировано: ${reportGeneratedAt()}<br>Источник: Конструктор производственного цикла</div></div>
 <table class="report-project" role="presentation"><colgroup><col style="width:25%"><col style="width:25%"><col style="width:25%"><col style="width:25%"></colgroup><tbody><tr>${field('Проект',p.name,2)}${field('Номер заказа',p.orderNo)}${field('Общий статус',statusText(rootStatus))}</tr><tr>${field('Предприятие',p.addressees)}${field('Инициатор',p.initiator)}${field('Исполнитель',p.executor)}${field('Период проекта',`${fullDate(p.start)||'—'} - ${fullDate(p.deadline)||'—'} · ${projectRemaining}`)}</tr></tbody></table>
 <table class="report-summary" role="presentation"><tbody><tr><td class="report-kpi"><div class="n">${total}</div><div class="l">Всего этапов</div></td><td class="report-kpi"><div class="n">${c.done}</div><div class="l">Выполнено (${donePct}%)</div></td><td class="report-kpi"><div class="n">${c.work}</div><div class="l">В работе</div></td><td class="report-kpi ${c.overdue?'alert':''}"><div class="n">${c.overdue}</div><div class="l">Просрочено</div></td><td class="report-kpi"><div class="n">${c.new}</div><div class="l">Не начато</div></td><td class="report-kpi ${c.hold?'warn':''}"><div class="n">${c.hold}</div><div class="l">Приоста&shy;новлено</div></td></tr></tbody></table>
 <div class="report-risk">${risks.join(' &nbsp; · &nbsp; ')}</div>
 <div class="report-section-title">Этапы и контроль сроков</div><table class="report-stage-table"><colgroup><col style="width:${indexWidth}%"><col style="width:9.5%"><col style="width:${27.5-indexWidth}%"><col style="width:15%"><col style="width:12%"><col style="width:10.5%"><col style="width:10.5%"><col style="width:14.5%"></colgroup><thead><tr><th>№</th><th>ID</th><th>Этап / структура</th><th>Исполнитель</th><th>Статус</th><th>Начало</th><th>Срок</th><th>Осталось</th></tr></thead><tbody>${rows||'<tr><td colspan="8">Этапы не созданы.</td></tr>'}</tbody></table>
 <div class="report-footer"><span>Отчёт отражает состояние проекта на момент формирования и рассчитывается по системной дате устройства.</span><span>Заказ № ${escapeHtml(p.orderNo||'—')}</span></div>`;
}
async function printPdfReport(){const v=await showValidation();if(v.errors.length)return;try{buildPdfReport(await B.report(state));const oldTitle=document.title;document.title=`Отчёт Заказ ${fileSafe(state.project.orderNo)}`;const restore=()=>{document.title=oldTitle;window.removeEventListener('afterprint',restore)};window.addEventListener('afterprint',restore);message('ok','Отчёт подготовлен к печати. Если окно не появилось, нажмите Ctrl+P.');setTimeout(()=>invokePrintDialog(restore),60)}catch(e){message('err','Не удалось сформировать отчёт: '+e)}}

function canExportForRegistry(){return (window.ProductionServer||window.ProductionDesktop)?networkSessionRole==='admin':Boolean(adminSession&&adminSession.role==='admin')}
function updateUserActions(){
 $('exportBtn').hidden=!canExportForRegistry();
 if(window.ProductionServer)$('importBtn').hidden=!networkSessionActive || networkSessionRole!=='admin';
 $('personalPinBtn').hidden=!B.native()||!networkSessionActive||!networkSessionUserId;
 $('auditBtn').hidden=Boolean(B.native()&&networkSessionRole!=='admin');
}
async function downloadImportTemplate(){
 const button=$('downloadImportTemplateBtn');button.disabled=true;
 try{if(window.ProductionDesktop){const path=await window.__TAURI__.core.invoke('save_excel_template');message('ok','Образец Excel сохранён: '+path);return}const template=await B.excelTemplate(),raw=atob(template.base64),bytes=new Uint8Array(raw.length);for(let i=0;i<raw.length;i++)bytes[i]=raw.charCodeAt(i);const blob=new Blob([bytes],{type:'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet'});
 if(navigator.msSaveOrOpenBlob)navigator.msSaveOrOpenBlob(blob,template.fileName);else{const a=document.createElement('a');a.href=URL.createObjectURL(blob);a.download=template.fileName;document.body.appendChild(a);a.click();setTimeout(()=>{URL.revokeObjectURL(a.href);a.remove()},1000)}
 message('ok','Образец Excel передан браузеру для сохранения. Заполните листы «Проект» и «Этапы».')
 }catch(error){message('err','Не удалось скачать образец: '+error)}finally{button.disabled=false}
}

async function exportData(){return B.exportPair(state)}
function previewText(tsv){return tsv.replace(/\t/g,' ⇥ ').replace(/\r\n/g,'\n')}
function fileSafe(v){return clean(v).replace(/[\\/:*?"<>|]+/g,'-').slice(0,80)||'проект'}
async function downloadText(name,txt,mime='text/plain;charset=utf-8'){
 if(window.__TAURI__){const path=await window.__TAURI__.core.invoke('save_file',{name,text:txt});message('ok','Файл сохранён: '+path);return true}
 const blob=new Blob(['\uFEFF'+txt],{type:mime});if(navigator.msSaveOrOpenBlob){navigator.msSaveOrOpenBlob(blob,name);return false}const a=document.createElement('a');a.href=URL.createObjectURL(blob);a.download=name;document.body.appendChild(a);a.click();setTimeout(()=>{URL.revokeObjectURL(a.href);a.remove()},1000);return false
}
async function openExport(){if(!canExportForRegistry()){message('err','Экспорт для Реестра доступен только администратору.');return}const v=await showValidation();if(v.errors.length)return;try{exportCache=await exportData();previewKind='out';document.querySelectorAll('.preview-tab').forEach(x=>x.classList.toggle('active',x.dataset.preview==='out'));const suffix=fileSafe(state.project.orderNo);$('outFileName').textContent=exportCache.outFileName||`Список исх. Заказ ${suffix}.txt`;$('inFileName').textContent=exportCache.inFileName||`Список вхд. Заказ ${suffix}.txt`;updatePreview();$('exportValidation').innerHTML=v.warnings.length?`<div class="notice warn">${v.warnings.map(escapeHtml).join('<br>')}</div>`:'';openModal('exportModal')}catch(e){message('err','Ошибка формирования TXT: '+e)}}
function updatePreview(){if(exportCache)$('txtPreview').textContent=previewText(exportCache[previewKind])}

function roleLabel(role){return ({admin:'Администратор',reviewer:'Проверяющий',project_manager:'Руководитель проекта',signer:'Проверяющий'})[role]||role}
function userOptions(users,roles=null){const values=users.filter(user=>user.active&&(!roles||roles.includes(user.role)));return values.map(user=>`<option value="${user.id}">${escapeHtml(user.displayName)} · ${escapeHtml(roleLabel(user.role))} · ${escapeHtml(user.keyFingerprint)}</option>`).join('')}
const USER_LIMIT=100,SESSION_LIMIT=15,ADMIN_LIMIT=2;
function updateAuditProfileMode(){
 const bootstrap=auditUsers.length===0,registered=auditUsers.filter(user=>!user.deleted),active=auditUsers.filter(user=>user.active),admins=active.filter(user=>user.role==='admin'),ownAdmin=adminSession&&admins.some(user=>user.id===adminSession.id);
 $('profileEnterprises').replaceChildren(...Array.from(new Set(registered.map(u=>u.enterprise).filter(Boolean))).sort((a,b)=>a.localeCompare(b,'ru')).map(name=>new Option(name,name)));
 $('xdbFirstImport').hidden=!bootstrap||!B.native();
 $('adminSetupIntro').classList.toggle('hidden-pane',!bootstrap);$('existingUsersSection').classList.toggle('hidden-pane',bootstrap);
 const details=$('createUserDetails'),allowed=bootstrap||Boolean(ownAdmin&&registered.length<USER_LIMIT);
 details.classList.toggle('bootstrap-mode',bootstrap);details.classList.toggle('hidden-pane',!allowed);details.open=allowed&&(bootstrap||details.open);
 const role=$('newAuditUserRole'),adminOption=role.querySelector('option[value="admin"]');
 adminOption.disabled=!bootstrap&&admins.length>=ADMIN_LIMIT;
 if(bootstrap)role.value='admin';else if(adminOption.disabled&&role.value==='admin')role.value='project_manager';
 $('userCapacity').textContent='Зарегистрировано: '+registered.length+' из '+USER_LIMIT+' · администраторы: '+admins.length+' из '+ADMIN_LIMIT;
 $('createUserSummary').textContent=bootstrap?'Создать администратора':'Добавить пользователя';$('createUserTitle').textContent=bootstrap?'Профиль администратора':'Новый пользователь';$('createUserHint').textContent=bootstrap?'Запомните PIN: он потребуется для входа и подписи.':'Выберите роль и создайте персональный PIN для сотрудника.';$('createAuditUserBtn').innerHTML=icon('key')+(bootstrap?'Создать администратора':'Создать профиль и ключ');$('createUserActionHint').textContent=bootstrap?'Второго администратора можно добавить позже.':'Создание подтверждает вошедший администратор своим PIN.';
 if(ownAdmin){$('authorizingUser').value=String(adminSession.id);$('authorizingUser').disabled=true;}
}
function paintAuditPresence(row){
 const online=onlineUserIds.has(Number(row.dataset.presenceId));
 row.classList.toggle('audit-user-online',online);
 row.querySelector('[data-online-badge]').hidden=!online;
}
function updateAuditPresence(ids){
 const hint=$('auditPresenceHint');
 if(hint)hint.hidden=ids!==null || !adminSession;
 const next=new Set((ids||[]).map(Number));
 if(next.size===onlineUserIds.size && [...next].every(id=>onlineUserIds.has(id)))return;
 onlineUserIds=next;
 $('auditUsers').querySelectorAll('[data-presence-id]').forEach(paintAuditPresence);
}
function renderAuditUserList(){
 const deletedCount=auditUsers.filter(user=>user.deleted).length;
 if(!adminSession || !deletedCount)showDeletedUsers=false;
 $('adminDirectoryControls').hidden=!adminSession;
 const toggle=$('toggleDeletedUsers');
 toggle.hidden=!adminSession || !deletedCount;
 toggle.setAttribute('aria-expanded',String(showDeletedUsers));
 toggle.textContent=showDeletedUsers?'Скрыть удалённых':'Показать удалённых ('+deletedCount+')';
 const visible=auditUsers.filter(user=>!user.deleted || showDeletedUsers);
 $('auditUsers').innerHTML=visible.map(user=>{
  const showPresence=adminSession && user.active && !user.deleted;
  const permission=user.deleted?'Удалён · история сохранена':user.active?'Вход и подпись разрешены':'Вход и подпись заблокированы';
  const edit=user.deleted?'':`<button class="btn small" type="button" data-admin-user-edit="${user.id}">Изменить</button>`;
  return `<div class="audit-user" data-profile-id="${user.id}" ${showPresence?'data-presence-id="'+user.id+'"':''}>
   <div><strong>${escapeHtml(user.displayName)}</strong>${showPresence?'<span class="audit-online-badge" data-online-badge hidden>В сети</span>':''}
   <span>${escapeHtml(roleLabel(user.role))} · ${escapeHtml(user.enterprise||'Предприятие не указано')}</span>
   <small class="audit-user-status">${permission}</small></div>
   <code title="Отпечаток открытого ключа">${escapeHtml(user.keyFingerprint)}</code>
   ${adminSession?`<div class="audit-user-tools">${edit}<button class="btn small" type="button" data-admin-user-statistics="${user.id}">Статистика</button></div>`:''}</div>`;
 }).join('');
 $('auditUsers').querySelectorAll('[data-presence-id]').forEach(paintAuditPresence);
}
async function refreshAuditUsers(){
 const epoch=networkEpoch;
 const directory=window.ProductionServer && networkSessionRole==='admin'
   ?await window.ProductionServer.invoke('audit_admin_directory'):null;
 const users=directory?directory.users:await B.listAuditUsers();
 if(epoch!==networkEpoch)return auditUsers;
 auditUsers=users;if(directory)updateAuditPresence(directory.onlineUserIds);
 const adminOptions=userOptions(auditUsers,['admin']);$('saveSigner').innerHTML=userOptions(auditUsers);$('authorizingUser').innerHTML=adminOptions;$('verifyAdmin').innerHTML=adminOptions;$('backupAdmin').innerHTML=adminOptions;$('adminLoginUser').innerHTML=adminOptions;
 renderAuditUserList();updateAuditProfileMode();return auditUsers;
}
const signatureFieldIds=['saveSigner','saveSignerPin','saveChangeComment','evidenceType','evidenceReference','evidenceComment'];
function clearSignatureErrors(){$('saveConfirmationError').innerHTML='';signatureFieldIds.forEach(id=>$(id).removeAttribute('aria-invalid'));$('completionTargetSummary').removeAttribute('aria-invalid');$('completionEvidence').classList.remove('has-error')}
function signatureError(text,fieldIds=[]){clearSignatureErrors();$('saveConfirmationError').innerHTML='<div class="notice err">'+escapeHtml(text)+'</div>';fieldIds.forEach(id=>$(id).setAttribute('aria-invalid','true'));(fieldIds.length?$(fieldIds[0]):$('saveConfirmationError')).focus();return false}
function completionMismatchError(){clearSignatureErrors();$('completionEvidence').classList.add('has-error');$('completionTargetSummary').setAttribute('aria-invalid','true');$('saveConfirmationError').innerHTML=`<div class="notice err"><div><b>Не удалось завершить этап.</b><br>В проекте изменён состав выполненных этапов. Вернитесь к этапу, проверьте поле «Объём завершения» и повторите подтверждение.</div><button class="btn small" data-return-stage>${icon('back')}Вернуться к этапу</button></div>`;const action=pendingSignatureAction;$('saveConfirmationError').querySelector('[data-return-stage]').onclick=()=>{const uid=action?.primaryStageUid,s=uid?byUid(uid):null;closeModal('saveConfirmationModal');if(s){openStageModal(s.parentUid,s.uid);$('completionScope').focus()}};$('completionTargetSummary').focus()}
async function openSignature(action){
 const epoch=networkEpoch;
 if(!B.native()){await action.browserFallback?.();return}
 try{await refreshAuditUsers();if(epoch!==networkEpoch)return;if(!auditUsers.length){message('err','Сначала создайте первый профиль администратора.');await openProfiles();$('createUserDetails').open=true;return}const actionState=action.state||state,completed=newlyCompletedStages(actionState),targetUids=action.completionStageUids||completed.map(stage=>stage.uid);if(action.type==='save'&&completed.length>1&&!action.completionStageUids){message('err','В проекте несколько несохранённых завершений. Откройте каждый этап и завершите его отдельно либо выберите головной и все зависимые этапы.');return}const needsEvidence=action.type==='save'&&completed.length>0,roles=action.requiredRoles||(action.type==='dictionary'?['reviewer','admin']:['project_manager','reviewer','admin']);$('saveSigner').innerHTML=userOptions(auditUsers,roles);if(action.type==='save'&&networkSessionActive&&networkSessionUserId!==null&&Array.from($('saveSigner').options).some(option=>option.value===String(networkSessionUserId)))$('saveSigner').value=String(networkSessionUserId);if(!$('saveSigner').options.length){message('err',roles.length===1&&roles[0]==='admin'?'Для возврата этапа в работу требуется профиль администратора.':'Нет доступного профиля с правом подписи.');return}pendingSignatureAction={...action,state:actionState,completionStageUids:targetUids};$('saveSignerPin').value='';$('saveChangeComment').value=action.defaultComment||'';$('evidenceType').value='';$('evidenceReference').value='';$('evidenceComment').value='';clearSignatureErrors();$('completionEvidence').classList.toggle('visible',needsEvidence);const targets=completionTargets(actionState,targetUids),scopeLabel=action.completionScopeLabel||(targets.length>1?'Будут завершены головной и зависимые этапы:':'Будет завершён только один этап:');$('completionTargetSummary').innerHTML=needsEvidence?`<strong>${escapeHtml(scopeLabel)}</strong>${targets.map(stage=>`${escapeHtml(stageId(stage))} · ${escapeHtml(stage.title)}`).join('<br>')}`:'';$('saveConfirmationTitle').textContent=needsEvidence?'Подтверждение выполнения':action.requiredRoles?.includes('admin')?'Возврат этапа в работу':'Подтверждение сохранения';$('saveConfirmationNote').textContent=action.requiredRoles?.includes('admin')?'Возврат выполненного этапа может подписать только администратор. Причина будет записана в журнал.':'Сохранение создаёт подписанную запись в неизменяемом журнале. PIN не записывается в базу данных.';openModal('saveConfirmationModal')
 }catch(e){message('err','Не удалось подготовить подпись: '+e)}
}
async function confirmSignedAction(){
 const epoch=networkEpoch,action=pendingSignatureAction;if(!action)return;const actionState=action.state||state,userId=Number($('saveSigner').value),pin=$('saveSignerPin').value,comment=clean($('saveChangeComment').value),needsEvidence=action.type==='save'&&newlyCompletedStages(actionState).length>0;
 clearSignatureErrors();const missing=[];if(!userId)missing.push('saveSigner');if(!pin)missing.push('saveSignerPin');if(!comment)missing.push('saveChangeComment');if(missing.length)return signatureError('Заполните выделенные обязательные поля подтверждения.',missing);
 let evidence=null;if(needsEvidence){evidence={documentType:$('evidenceType').value,documentReference:clean($('evidenceReference').value),comment:clean($('evidenceComment').value),stageUids:[...(action.completionStageUids||[])]};const evidenceMissing=[];if(!evidence.documentType)evidenceMissing.push('evidenceType');if(!evidence.documentReference)evidenceMissing.push('evidenceReference');if(!evidence.comment)evidenceMissing.push('evidenceComment');if(evidenceMissing.length)return signatureError('Заполните выделенные поля официального документа.',evidenceMissing);if(!evidence.stageUids.length)return completionMismatchError()}
 $('confirmSignedSaveBtn').disabled=true;
 try{
  if(action.type==='save'){const isNew=!Number.isSafeInteger(actionState.databaseId),completedBeforeSave=newlyCompletedStages(actionState),result=await B.saveSigned(actionState,{userId,pin,comment,evidence});if(epoch!==networkEpoch)return;actionState.databaseId=result.projectId;actionState.baseRevision=result.baseRevision;state=actionState;syncForm();render();savedSnapshot=J.fingerprint(state);rememberPersistedStatuses();updateSavedState();await refreshAutocomplete();if(completedBeforeSave.length&&completionFilter==='active'){const ids=completedBeforeSave.map(stage=>stageId(stage)).join(', ');messageWithAction('info',`${completedBeforeSave.length===1?'Этап':'Этапы'} ${ids} выполнен${completedBeforeSave.length===1?'':'ы'} и скрыт${completedBeforeSave.length===1?'':'ы'} фильтром «Только невыполненные».`,'Показать все этапы',showAllStages)}else message(result.backupWarning?'warn':'ok',result.backupWarning||(result.backup?(isNew?'Проект подписан, сохранён и включён в резервную копию.':'Изменения подписаны, сохранены в журнале и резервной копии.'):'Изменения подписаны и сохранены в базе.'))}
  else if(action.type==='dictionary'){
   const currentWasSaved=J.fingerprint(state)===savedSnapshot,result=await B.replaceDictionaryValue(action.kind,action.from,action.to,{userId,pin,comment});if(epoch!==networkEpoch)return;
   replaceCurrentDictionaryValue(action.kind,action.from,action.to);
   if(currentWasSaved&&Number.isSafeInteger(state.databaseId)){const refreshed=await B.loadById(state.databaseId);if(epoch!==networkEpoch)return;if(refreshed){state=refreshed;savedSnapshot=J.fingerprint(state);rememberPersistedStatuses()}}
   syncForm();render();updateSavedState();await refreshAutocomplete();await loadDictionary();const total=(result.affectedProjectRows||0)+(result.affectedStageRows||0);message('ok',`Изменение справочника подписано; обновлено строк: ${total}.`)
  }
  closeModal('saveConfirmationModal',true);pendingSignatureAction=null
 }catch(e){if(epoch!==networkEpoch)return;const text=String(e);if(text.includes('Состав подтверждаемых этапов'))completionMismatchError();else if(text.includes('ключ администратора')||text.includes('профиль администратора'))signatureError(text,['saveSigner','saveSignerPin']);else signatureError(text)}finally{$('confirmSignedSaveBtn').disabled=false}
}
function auditEventLabel(type){return ({project_created:'Создан проект',project_deleted:'Проект удалён',project_changed:'Изменён проект',project_saved:'Сохранён проект',stage_completed:'Подтверждено выполнение',dictionary_replaced:'Изменён справочник'})[type]||type}
function auditChangesHtml(changes){if(!Array.isArray(changes)||!changes.length)return'';return `<details class="audit-changes"><summary>${icon('chevron-right','audit-chevron')}Автоматически зафиксировано изменений: ${changes.length}</summary>${changes.map(change=>`<div class="audit-change"><b>${escapeHtml(change.entity)}${change.entityId?' '+escapeHtml(change.entityId):''} · ${escapeHtml(change.field==='Родитель'?'Головной этап / основной проект':change.field==='Дедлайн'?'Срок исполнения':change.field)}</b><span class="change-before">${escapeHtml(change.before)}</span><span class="change-arrow">→</span><span class="change-after">${escapeHtml(change.after)}</span></div>`).join('')}</details>`}
async function loadAuditEvents(){try{const events=await B.listAuditEvents(Number.isSafeInteger(state.databaseId)?state.databaseId:null);$('auditEvents').innerHTML=events.length?events.map(event=>`<article class="audit-event"><div><b>#${event.seq} · ${escapeHtml(auditEventLabel(event.eventType))}</b><time>${escapeHtml(confirmationDate(event.createdAt))}</time></div><p>${escapeHtml(event.comment)}</p>${auditChangesHtml(event.changes)}<small>${event.stageRegNumber?`Этап ${escapeHtml(event.stageRegNumber)} · `:''}${event.evidenceType?`${escapeHtml(event.evidenceType)}: ${escapeHtml(event.evidenceReference||'')} · `:''}${escapeHtml(event.actorName)} · ключ ${escapeHtml(event.keyFingerprint)}</small></article>`).join(''):'<div class="projects-empty">Для выбранного проекта событий пока нет.</div>'}catch(e){$('auditEvents').innerHTML=`<div class="notice err">${escapeHtml(e)}</div>`}}
function bytesText(value){const n=Number(value)||0;return n<1024?`${n} Б`:n<1048576?`${(n/1024).toFixed(1)} КБ`:`${(n/1048576).toFixed(1)} МБ`}
function backupKindText(kind){return ({'auto-save':'Автоматическая','exchange':'После обмена','manual':'Ручная','before-migration':'Перед миграцией','before-restore':'Перед восстановлением'})[kind]||kind}
let backupListVersion=0;
async function loadBackups(){
 const version=++backupListVersion,epoch=networkEpoch;
 try{
   const [backups,schedule]=await Promise.all([B.listBackups(),window.ProductionServer?window.ProductionServer.invoke('backup_schedule_status'):null]);
   if(version!==backupListVersion||epoch!==networkEpoch)return;
   if(schedule){
     $('backupPolicy').textContent='Каждые '+(schedule.intervalSeconds/60)+' минут сервер заменяет автоматическую копию всей базы. Ручная копия хранится отдельно до следующего ручного сохранения.';
     if(schedule.lastError)$('backupPolicy').textContent+=' Последняя попытка автоматического копирования завершилась ошибкой: '+schedule.lastError;
   }else{$('backupPolicy').textContent='Копия создаётся автоматически после каждого подписанного сохранения. Хранятся 10 последних копий.'}
   $('backupList').innerHTML=backups.length?backups.map(item=>`<div class="backup-row ${item.valid?'':'invalid'}"><div><strong>${escapeHtml(backupKindText(item.kind))}</strong><span>${escapeHtml(confirmationDate(item.createdAt))} · ${escapeHtml(bytesText(item.sizeBytes))} · проектов: ${item.projectCount} · событий: ${item.auditEventCount}</span>${item.validationError?`<span class="backup-error">${escapeHtml(item.validationError)}</span>`:''}</div><button class="btn small danger-outline" data-restore-backup="${escapeHtml(item.fileName)}" data-created-at="${escapeHtml(item.createdAt)}" ${item.valid?'':'disabled'}>${icon('refresh')}Восстановить базу…</button></div>`).join(''):'<div class="projects-empty">Резервных копий пока нет.</div>';$('backupList').querySelectorAll('[data-restore-backup]').forEach(button=>button.onclick=()=>restoreBackup(button.dataset.restoreBackup,button.dataset.createdAt))}catch(e){if(version!==backupListVersion||epoch!==networkEpoch)return;$('backupPolicy').textContent='Не удалось загрузить сведения о копиях.';$('backupList').innerHTML=`<div class="notice err">${escapeHtml(e)}</div>`}}
async function createBackup(){const userId=Number($('backupAdmin').value),pin=$('backupAdminPin').value;if(!userId||!pin){$('backupResult').innerHTML='<div class="notice err">Выберите администратора и введите PIN.</div>';return}try{const result=await B.createBackup(userId,pin);$('backupResult').innerHTML=`<div class="notice ok">Копия создана и проверена: ${escapeHtml(confirmationDate(result.createdAt))}, проектов: ${result.projectCount}.</div>`;await loadBackups()}catch(e){$('backupResult').innerHTML=`<div class="notice err">${escapeHtml(e)}</div>`}}
function resetAfterRestore(candidate){state=candidate||{databaseId:null,project:{name:'',orderNo:'',initiator:'',executor:'',addressees:'',start:'',deadline:''},stages:[],nextSeq:1,collapsed:{}};savedSnapshot=candidate?J.fingerprint(state):null;rememberPersistedStatuses();syncForm();render();refreshAutocomplete()}
async function restoreBackup(fileName,expectedCreatedAt){const epoch=networkEpoch,userId=Number($('backupAdmin').value),pin=$('backupAdminPin').value;if(!userId||!pin){$('backupResult').innerHTML='<div class="notice err">Для восстановления выберите администратора и введите PIN.</div>';return}if(!confirm('Восстановить выбранную копию? Текущее состояние базы будет предварительно сохранено отдельной страховой копией.'))return;try{const currentId=state.databaseId,result=await B.restoreBackup(fileName,userId,pin,expectedCreatedAt),candidate=Number.isSafeInteger(currentId)?await B.loadById(currentId):null;if(epoch!==networkEpoch)return;resetAfterRestore(candidate);$('backupResult').innerHTML=`<div class="notice ok"><b>Восстановление проверено.</b> Проектов: ${result.projectCount}; событий журнала: ${result.auditEventCount}; SQLite: ${escapeHtml(result.integrityCheck)}. Страховая копия: ${escapeHtml(result.safetyBackupFileName)}.</div>`;await refreshAuditUsers();await loadAuditEvents();await loadBackups()}catch(e){$('backupResult').innerHTML=`<div class="notice err">${escapeHtml(e)}</div>`}}
function setAuditView(view,focusTab=false){if(view!=='profiles')userAdministration.close();document.querySelectorAll('[data-audit-view]').forEach(button=>{const active=button.dataset.auditView===view;button.classList.toggle('active',active);button.setAttribute('aria-selected',String(active));button.tabIndex=active?0:-1;if(active&&focusTab)button.focus()});document.querySelectorAll('[data-audit-panel]').forEach(panel=>{const active=panel.dataset.auditPanel===view;panel.classList.toggle('hidden-pane',!active);panel.setAttribute('aria-hidden',String(!active))});if(view==='dictionary'){$('dictionarySearch').value='';loadDictionary()}if(view==='backups')void loadBackups()}
function updateAuditScope(){const text=Number.isSafeInteger(state.databaseId)?`Область: текущий проект — заказ № ${state.project.orderNo||'—'} · ${state.project.name||'Без названия'}`:'Область: вся база проектов';$('auditScope').textContent=text;$('verifyScope').textContent=text}
function setAdminPageMode(profilesOnly){if(window.ProductionServer && networkSessionActive)void pollNetworkSession();showDeletedUsers=false;userAdministration.close();renderAuditUserList();updateAuditProfileMode();$('auditModal').classList.toggle('profiles-only',profilesOnly);$('adminPageTitle').textContent=profilesOnly?'Пользователи и ключи':'Интерфейс администратора';$('adminPageDescription').textContent=profilesOnly?'Добавлять и удалять профили могут только администраторы. Сменить личный PIN можно в верхней панели.':'Пользователи, их статистика, справочники, подписанный журнал и резервные копии отделены от рабочего реестра.'}
async function openProfiles(){if(activeView==='statistics'&&statisticsController&&!await statisticsController.requestLeave())return;const epoch=networkEpoch;if(!B.native()){message('err','Профили подписи доступны только в Windows-приложении.');return}try{await refreshAuditUsers();if(epoch!==networkEpoch)return;adminSession=auditUsers.find(user=>user.active&&user.role==='admin'&&user.id===networkSessionUserId)||null;setAdminPageMode(true);setWorkspace('admin');setAuditView('profiles');$('adminSessionLabel').textContent=adminSession?'Администратор: '+adminSession.displayName:auditUsers.length?'Рабочие профили':'Первичная настройка администратора';if(!auditUsers.length)$('createUserDetails').open=true}catch(e){message('err','Не удалось открыть профили: '+e)}}
async function enterAdminWorkspace(user=null){if(activeView==='statistics'&&statisticsController&&!await statisticsController.requestLeave())return;adminSession=user;setAdminPageMode(false);setWorkspace('admin');setAuditView('journal');updateAuditScope();$('adminSessionLabel').textContent=user?`Администратор: ${user.displayName}`:'Первичная настройка администратора';$('auditVerification').innerHTML='';$('backupResult').innerHTML='';await Promise.all([loadAuditEvents(),loadBackups()])}
async function openAudit(){const epoch=networkEpoch;if(!B.native()){message('err','Интерфейс администратора доступен только в Windows-приложении.');return}try{await refreshAuditUsers();if(epoch!==networkEpoch)return;const admins=auditUsers.filter(user=>user.active&&user.role==='admin');if(!admins.length){await openProfiles();if(epoch!==networkEpoch)return;message('info','Создайте первый профиль. Он автоматически станет первым администратором.');return}if(B.native()){const current=admins.find(user=>user.id===networkSessionUserId);if(!current){message('err','Войдите в программу под своим профилем администратора.');return}$('adminLoginUser').innerHTML=userOptions([current]);}$('adminLoginPin').value='';$('adminLoginError').innerHTML='';openModal('adminLoginModal')}catch(e){message('err','Не удалось открыть вход администратора: '+e)}}
async function confirmAdminLogin(){const epoch=networkEpoch,userId=Number($('adminLoginUser').value),pin=$('adminLoginPin').value,user=auditUsers.find(item=>item.id===userId);if(!userId||!pin||(B.native()&&userId!==networkSessionUserId)){$('adminLoginError').innerHTML='<div class="notice err">Выберите администратора и введите PIN.</div>';return}try{await B.authorizeAdmin(userId,pin);if(epoch!==networkEpoch)return;closeModal('adminLoginModal');await enterAdminWorkspace(user)}catch(e){$('adminLoginError').innerHTML=`<div class="notice err">${escapeHtml(e)}</div>`}}
function closeAdminWorkspace(){adminSession=null;setAdminPageMode(false);setWorkspace('registry');$('adminLoginPin').value=''}
async function createAuditUser(){
 const epoch=networkEpoch;
 const displayName=clean($('newAuditUserName').value),pin=$('newAuditUserPin').value,pinConfirm=$('newAuditUserPinConfirm').value,bootstrap=auditUsers.length===0,adminUserId=bootstrap?null:adminSession?.id,adminPin=$('authorizingUserPin').value||null;
 if(!displayName){$('auditUserError').innerHTML='<div class="notice err">Введите ФИО пользователя.</div>';$('newAuditUserName').focus();return}
 if(pin.length<6){$('auditUserError').innerHTML='<div class="notice err">PIN должен содержать не менее 6 символов.</div>';$('newAuditUserPin').focus();return}
 if(pin!==pinConfirm){$('auditUserError').innerHTML='<div class="notice err">Введённые PIN не совпадают.</div>';$('newAuditUserPinConfirm').focus();return}
 if(!bootstrap&&(!adminUserId||!adminPin)){$('auditUserError').innerHTML='<div class="notice err">Введите свой PIN администратора.</div>';$('authorizingUserPin').focus();return}
 const input={displayName,enterprise:$('newAuditUserEnterprise').value.trim(),pin,role:bootstrap?'admin':$('newAuditUserRole').value,isAdmin:false,adminUserId,adminPin};$('createAuditUserBtn').disabled=true;
 try{const user=await B.createAuditUser(input);if(epoch!==networkEpoch)return;if(networkMode&&bootstrap){try{const login=await B.networkLogin(user.id,pin);if(epoch!==networkEpoch)return;if(login.state!=='active')throw Error('Повторите вход в программу.');activateNetworkSession({active:true,userId:user.id,occupied:login.occupied,maximum:login.maximum,displayName:user.displayName,role:user.role,enterprise:user.enterprise},false);adminSession=user;$('adminSessionLabel').textContent='Администратор: '+user.displayName}catch(error){if(epoch!==networkEpoch)return;await initializeNetworkMode();message('err','Профиль создан. Повторите вход: '+error)}}$('newAuditUserName').value='';$('newAuditUserEnterprise').value='';$('newAuditUserPin').value='';$('newAuditUserPinConfirm').value='';$('authorizingUserPin').value='';$('auditUserError').innerHTML=`<div class="notice ok">Создан профиль «${escapeHtml(user.displayName)}» (${escapeHtml(roleLabel(user.role))}). Отпечаток ключа: ${escapeHtml(user.keyFingerprint)}.</div>`;await refreshAuditUsers();if(!adminSession&&user.role==='admin'){$('adminSessionLabel').textContent=`Администратор: ${user.displayName}`;$('createUserDetails').open=false}}catch(e){$('auditUserError').innerHTML=`<div class="notice err">${escapeHtml(e)}</div>`}finally{$('createAuditUserBtn').disabled=false}
}
async function verifyAudit(){const userId=Number($('verifyAdmin').value),pin=$('verifyAdminPin').value;if(!userId||!pin){$('auditVerification').innerHTML='<div class="notice err">Выберите администратора и введите PIN.</div>';return}try{const result=await B.verifyAuditLog(userId,pin,Number.isSafeInteger(state.databaseId)?state.databaseId:null),ok=result.invalidEvents===0;$('auditVerification').innerHTML=`<div class="notice ${ok?'ok':'err'}"><b>${ok?'Проверка пройдена':'Обнаружены нарушения'}.</b> Проверено: ${result.checkedEvents}; действительных: ${result.validEvents}; ошибок: ${result.invalidEvents}.<br>${result.errors.map(escapeHtml).join('<br>')}</div>`;await loadAuditEvents()}catch(e){$('auditVerification').innerHTML=`<div class="notice err">${escapeHtml(e)}</div>`}}

const dictionaryKinds=['projectName','initiator','executor','enterprise','stageTitle'];
const dictionaryLists={projectName:'projectNameOptions',initiator:'initiatorOptions',executor:'executorOptions',enterprise:'enterpriseOptions',stageTitle:'stageTitleOptions'};
async function refreshAutocomplete(){
 if(window.ProductionServer&&!networkSessionUserId)return;
 const epoch=networkEpoch;
 try{
  for(const kind of dictionaryKinds){
   const items=await B.listDictionary(kind,state);
   if(epoch!==networkEpoch)return;
   $(dictionaryLists[kind]).innerHTML=items.map(x=>`<option value="${escapeHtml(x.value)}"></option>`).join('');
  }
 }catch(_error){}
}
function renderDictionary(){
 const query=clean($('dictionarySearch').value).toLocaleLowerCase('ru'),items=dictionaryEntries.filter(x=>x.value.toLocaleLowerCase('ru').includes(query));
 $('dictionaryList').innerHTML=items.length?items.map(x=>{const index=dictionaryEntries.indexOf(x);return `<div class="dictionary-row"><strong title="${escapeHtml(x.value)}">${escapeHtml(x.value)}</strong><span>${x.usageCount}</span><span>${x.projectCount}</span><button class="btn small danger-outline" data-dictionary-index="${index}">${icon('edit')}Заменить везде…</button></div>`}).join(''):'<div class="projects-empty">Наименования не найдены.</div>';
 $('dictionaryList').querySelectorAll('[data-dictionary-index]').forEach(button=>button.onclick=()=>renameDictionaryValue(Number(button.dataset.dictionaryIndex)));
}
async function loadDictionary(){
 const epoch=networkEpoch,kind=$('dictionaryKind').value;
 $('dictionaryList').innerHTML='<div class="projects-empty">Загрузка…</div>';
 try{const entries=await B.listDictionary(kind,state);if(epoch!==networkEpoch||kind!==$('dictionaryKind').value)return;dictionaryEntries=entries;renderDictionary()}catch(e){$('dictionaryList').innerHTML=`<div class="notice err">Не удалось прочитать справочник: ${escapeHtml(e)}</div>`}
}
function replaceCurrentDictionaryValue(kind,from,to){
 const replace=(object,key)=>{if(object[key]===from)object[key]=to};
 if(kind==='projectName')replace(state.project,'name');
 if(kind==='initiator')replace(state.project,'initiator');
 if(kind==='executor'){replace(state.project,'executor');state.stages.forEach(s=>replace(s,'executor'))}
 if(kind==='enterprise'){replace(state.project,'addressees');state.stages.forEach(s=>replace(s,'addressees'))}
 if(kind==='stageTitle')state.stages.forEach(s=>replace(s,'title'));
}
async function renameDictionaryValue(index){
 const entry=dictionaryEntries[index];if(!entry)return;const kind=$('dictionaryKind').value,to=clean(prompt('Введите единое корректное написание:',entry.value));if(!to||to===entry.value)return;
 if(/[\t\r\n]/.test(to)){message('err','Наименование не должно содержать TAB или перенос строки.');return}
 if(!confirm(`Заменить «${entry.value}» на «${to}» во всех сохранённых проектах выбранной категории?`))return;
 if(B.native()){openSignature({type:'dictionary',kind,from:entry.value,to,defaultComment:`Исправление справочника: «${entry.value}» → «${to}»`});return}
 replaceCurrentDictionaryValue(kind,entry.value,to);syncForm();render();updateSavedState();await refreshAutocomplete();await loadDictionary();message('ok','Наименование заменено в текущем проекте.')
}
function openDictionary(){setAuditView('dictionary')}

let savedSnapshot=null;
let versionWarning=null;
function syncVersionNotice(dirty){
  const box=$('projectVersionNotice');
  if(!versionWarning || state.databaseId!==versionWarning.id || state.baseRevision!==versionWarning.base){
    versionWarning=null;box.hidden=true;return;
  }
  $('projectVersionText').textContent=(versionWarning.removed?'Проект удалён на сервере.':'На сервере сохранена новая версия проекта.')+
    (dirty?' Ваши правки остались в этом окне. Перед переходом зафиксируйте их, чтобы повторить в актуальной версии.':
     versionWarning.removed?' Запись в удалённый проект недоступна.':' Откройте её перед редактированием.');
  $('refreshProjectVersion').hidden=versionWarning.removed;
  box.hidden=false;
}
$('refreshProjectVersion').onclick=async()=>{
  const current=versionWarning;
  if(!current || current.removed || current.id!==state.databaseId || current.base!==state.baseRevision)return;
  const before=J.fingerprint(state),epoch=networkEpoch;
  if(before!==savedSnapshot && !confirm('Открыть актуальную версию с сервера? Несохранённые правки в этом окне будут заменены.'))return;
  try{
    const latest=await B.loadById(current.id);
    if(epoch!==networkEpoch || current.id!==state.databaseId || current.base!==state.baseRevision)return;
    if(before!==J.fingerprint(state) || topOpenModal()){message('warn','Появились правки или открыта форма. Обновление отложено.');return}
    if(!latest){versionWarning.removed=true;syncVersionNotice(before!==savedSnapshot);return}
    state=latest;savedSnapshot=J.fingerprint(state);versionWarning=null;
    rememberPersistedStatuses();syncForm();render();await refreshAutocomplete();
    if(epoch===networkEpoch)message('ok','Открыта актуальная версия проекта.');
  }catch(e){if(epoch===networkEpoch)message('err','Не удалось обновить проект. '+e)}
};
function updateSavedState(){if(!$('saveState'))return;const empty=!state.project.name&&!state.project.orderNo&&!state.stages.length,saved=J.fingerprint(state)===savedSnapshot;syncVersionNotice(!saved);$('saveState').className='save-state '+(empty?'new':saved?'saved':'dirty');$('saveState').textContent=empty?'Новый проект — ещё не сохранён':saved?'Проект сохранён':'Есть несохранённые изменения'}
async function saveProject(){if(versionWarning){
 $('projectVersionNotice').scrollIntoView({block:'center'});message('warn','Сначала проверьте изменения проекта на сервере.');return
}const epoch=networkEpoch;try{const snapshot=J.fingerprint(state);if(B.native()){const v=await B.validate(state);if(epoch!==networkEpoch)return;if(v.errors.length){await showValidation();return}await openSignature({type:'save',defaultComment:Number.isSafeInteger(state.databaseId)?'Изменение проекта':'Первичное сохранение проекта'});return}const payload=J.stringify(state);const confirmed=await downloadText(`Производственный цикл ${fileSafe(state.project.orderNo)}.json`,payload,'application/json;charset=utf-8');if(confirmed){savedSnapshot=snapshot;updateSavedState()}else message('ok','JSON передан браузеру для сохранения. Проверьте папку загрузок.');await refreshAutocomplete()}catch(e){message('err','Не удалось сохранить: '+e)}}
function loadJsonFile(f){const epoch=networkEpoch,r=new FileReader();r.onerror=()=>message('err','Не удалось прочитать файл.');r.onload=()=>{if(epoch!==networkEpoch)return;try{const candidate=J.parse(String(r.result));if(J.fingerprint(state)!==savedSnapshot&&(state.project.name||state.stages.length)&&!confirm('Заменить текущий проект данными из файла?'))return;state=candidate;savedSnapshot=J.fingerprint(state);rememberPersistedStatuses();syncForm();render();refreshAutocomplete();message('ok','Проект загружен.')}catch(e){message('err','Не удалось открыть проект: '+e.message)}};r.readAsText(f,'utf-8')}
async function openProject(){const epoch=networkEpoch;if(!B.native()){$('jsonFile').click();return}const orderNo=clean(prompt('Введите номер ранее сохранённого заказа:',state.project.orderNo||''));if(!orderNo)return;try{const candidate=await B.load(orderNo);if(epoch!==networkEpoch)return;if(!candidate){message('err','Проект с таким номером заказа не найден.');return}if(J.fingerprint(state)!==savedSnapshot&&(state.project.name||state.stages.length)&&!confirm('Заменить текущий проект данными из локальной базы?'))return;state=candidate;savedSnapshot=J.fingerprint(state);rememberPersistedStatuses();syncForm();render();await refreshAutocomplete();message('ok','Проект загружен из локальной базы данных.')}catch(e){message('err','Не удалось открыть проект: '+e)}}

async function loadProjectById(projectId,stageUid=null,revealAll=false){const epoch=networkEpoch;try{const candidate=await B.loadById(projectId);if(epoch!==networkEpoch)return;if(!candidate){message('err','Проект не найден.');return}if(J.fingerprint(state)!==savedSnapshot&&(state.project.name||state.stages.length)&&!confirm('Заменить текущий проект данными из локальной базы?'))return;state=candidate;if(stageUid){state.collapsed.__root=false;let current=byUid(stageUid);if(current?.parentUid)setDependentStageVisibility(false);while(current&&current.parentUid){state.collapsed[current.parentUid]=false;current=byUid(current.parentUid)}completionFilter='active';$('completionFilter').value='active';$('ganttCompletionFilter').value='active'}savedSnapshot=J.fingerprint(state);rememberPersistedStatuses();syncForm();closeModal('projectsModal');setWorkspace('registry');if(revealAll)showAllStages();else render();await refreshAutocomplete();if(stageUid){requestAnimationFrame(()=>{const row=Array.from(document.querySelectorAll('[data-stage-uid]')).find(element=>element.getAttribute('data-stage-uid')===String(stageUid));if(row){row.classList.add('deadline-focus');if(document.documentMode)row.scrollIntoView(true);else row.scrollIntoView({block:'center',behavior:'smooth'})}})}message('ok',`Открыт проект «${state.project.name}», заказ № ${state.project.orderNo}.`)}catch(e){message('err','Не удалось открыть проект: '+e)}}
document.addEventListener('production-locate-stage',event=>{
  const {projectId,stageUid}=event.detail;
  if(!Number.isSafeInteger(projectId)||typeof stageUid!=='string'||networkSessionRole!=='admin')return;
  closeModal('exchangeDbModal');
  void loadProjectById(projectId,stageUid);
});
document.addEventListener('production-open-imported',event=>{
  const id=event.detail?.projectId;
  if(!Number.isSafeInteger(id)||id<1||networkSessionRole!=='admin')return;
  closeModal('exchangeDbModal');
  void loadProjectById(id,null,true);
});
document.addEventListener('production-db-imported',async event=>{
  const epoch=networkEpoch,id=state.databaseId;
  const changed=event.detail.projects.some(project=>project.target===id&&project.changed);
  try{
    if(changed&&savedSnapshot!==J.fingerprint(state)){
      message('warn','В базе сохранено обновление. На экране остался ваш черновик. Сверьте его с обновлённым проектом перед сохранением.');
    }
    if(changed&&savedSnapshot===J.fingerprint(state)){
      const candidate=await B.loadById(id);
      if(epoch!==networkEpoch)return;
      if(candidate&&state.databaseId===id&&savedSnapshot===J.fingerprint(state)){
        state=candidate;savedSnapshot=J.fingerprint(state);rememberPersistedStatuses();syncForm();render();
      }
    }
    if(epoch!==networkEpoch)return;
    if(event.detail.newProfiles?.length)await refreshAuditUsers();
    if(epoch!==networkEpoch)return;
    if(event.detail.projects.some(project=>project.changed))await refreshAutocomplete();
    if(activeView==='deadlines')await showDeadlineControl();
  }catch(e){if(epoch===networkEpoch)message('err','База обновлена. Не удалось обновить данные на экране: '+e)}
});
function canDeleteProject(){return Boolean(B.native()&&networkSessionActive&&networkSessionUserId&&networkSessionRole==='admin'&&!networkTransition)}
const projectCatalog = window.ProductionProjectCatalog.create({
  $, backend: B, renderRows: renderProjectList, newUid: uid,
  currentUser: () => networkSessionUserId, epoch: () => networkEpoch,
  canDelete: canDeleteProject,
  hasOpenDraft: id => state.databaseId===id&&J.fingerprint(state)!==savedSnapshot,
  projectDeleted: id => {
    if(state.databaseId===id){clearTimeout(networkDraftTimer);resetAfterRestore(null);}
    deadlineControlItems=deadlineControlItems.filter(item=>item.projectId!==id);
    renderDeadlineControl();
  },
  topicSaved: (source, topic, revision) => {
    if (state.databaseId !== source.databaseId || state.baseRevision !== source.baseRevision) return;
    // Update only the saved topic, keeping any other edits in the open project dirty.
    const baseline = savedSnapshot ? JSON.parse(savedSnapshot) : source;
    baseline.project.topic = topic;
    state.project.topic = topic;
    state.baseRevision = revision;
    savedSnapshot = J.fingerprint(baseline);
    updateSavedState();
  }
});
function renderProjectList(items, total){
 if(!items.length){
   $('projectsList').innerHTML='<div class="projects-empty">'+(total?'Проекты по запросу не найдены.':'Сохранённых проектов пока нет.')+'</div>';
   return;
 }
 $('projectsList').innerHTML=`<div class="project-list-head"><span>Проект</span><span>Выполнение</span><span>Предприятие</span><span>Срок</span><span>Изменён</span><span></span></div>`+items.map(p=>`<div class="project-list-row"><div class="project-list-title" data-label="Проект"><strong>${escapeHtml(p.name)}</strong><span>Заказ № ${escapeHtml(p.orderNo)} · проект в базе № ${p.projectId}</span><span>${escapeHtml(p.topic || 'Без тематики')}</span></div><div data-label="Выполнение"><b>${p.donePercent}%</b><div class="progress-track"><div class="progress-fill" style="width:${p.donePercent}%"></div></div><div class="project-list-meta">${p.doneCount} из ${p.stageCount}</div></div><div data-label="Предприятие">${escapeHtml(p.enterprise)}</div><div data-label="Срок">до ${escapeHtml(fullDate(p.deadline)||'—')}</div><div data-label="Изменён" class="project-list-meta">${escapeHtml(String(p.updatedAt||'').replace('T',' ').slice(0,16))}</div><div class="catalog-row-actions"><button class="btn primary small" data-open-project-id="${p.projectId}">${icon('folder')}Открыть</button><button class="btn small" data-copy-project-id="${p.projectId}">Копировать</button><button class="btn small" data-topic-project-id="${p.projectId}">Тематика</button>${canDeleteProject()?`<button type="button" class="btn small danger-outline" data-delete-project-id="${p.projectId}">${icon('trash')}Удалить проект</button>`:''}</div></div>`).join('');
 $('projectsList').querySelectorAll('[data-open-project-id]').forEach(b=>b.onclick=()=>loadProjectById(Number(b.dataset.openProjectId)));
}
function deadlineDaysText(item){return item.daysRemaining<0?`просрочено на ${Math.abs(item.daysRemaining)} дн.`:item.daysRemaining===0?'срок сегодня':`${item.daysRemaining} дн.`}
function renderDeadlineControl(){
 const query=clean($('deadlineSearch').value).toLocaleLowerCase('ru'),items=deadlineControlItems.filter(item=>[item.orderNo,item.projectName,item.stageRegNumber,item.stageTitle,item.executor].some(value=>String(value||'').toLocaleLowerCase('ru').includes(query))),groups=[['held_overdue','Приостановлено и просрочено'],['overdue','Просрочено'],['today','Срок сегодня'],['next_7_days','Ближайшие 7 дней']];
 $('deadlineRiskCount').textContent=deadlineControlItems.length?`(${deadlineControlItems.length})`:'';
 if(!items.length){$('deadlineControlList').innerHTML=`<div class="projects-empty">${deadlineControlItems.length?'Риски по запросу не найдены.':'Этапов с контролируемым сроком нет.'}</div>`;return}
 $('deadlineControlList').innerHTML=groups.map(([key,label])=>{const values=items.filter(item=>item.riskGroup===key);if(!values.length)return'';return `<section class="deadline-group"><h3>${label}<span>${values.length}</span></h3>${values.map(item=>`<div class="deadline-row ${escapeHtml(key)}"><div><strong>${escapeHtml(item.stageRegNumber)} · ${escapeHtml(item.stageTitle)}</strong><span>Заказ № ${escapeHtml(item.orderNo)} · ${escapeHtml(item.projectName)}</span></div><div>${escapeHtml(item.executor)}</div><div><b>${escapeHtml(fullDate(item.deadline))}</b><span>${escapeHtml(deadlineDaysText(item))}</span></div><button class="btn primary small" data-risk-project="${item.projectId}" data-risk-stage="${escapeHtml(item.stageUid)}">${icon('folder')}Открыть</button></div>`).join('')}</section>`}).join('');
 $('deadlineControlList').querySelectorAll('[data-risk-project]').forEach(button=>button.onclick=()=>loadProjectById(Number(button.dataset.riskProject),button.dataset.riskStage));
}
async function showProjects(){
 if(!B.native()){$('jsonFile').click();return}
 openModal('projectsModal');
 await projectCatalog.show($('projectsSearch').value);
}
async function showDeadlineControl(){if(!B.native()){$('deadlineControlList').innerHTML='<div class="projects-empty">Контроль сроков доступен в Windows-приложении после сохранения проектов.</div>';return}$('deadlineControlList').innerHTML='<div class="projects-empty">Загрузка…</div>';try{deadlineControlItems=await B.listDeadlineControl();renderDeadlineControl()}catch(e){$('deadlineControlList').innerHTML=`<div class="notice err">Не удалось получить контроль сроков: ${escapeHtml(e)}</div>`}}

function renderExcelImportPreview(candidate){
 const p=candidate.state.project,rows=candidate.rows.slice(0,200);
 $('importPreview').innerHTML=`<div class="import-project-summary"><b>Заказ № ${escapeHtml(p.orderNo)} · ${escapeHtml(p.name)}</b><p>Инициатор: ${escapeHtml(p.initiator)} · Исполнитель: ${escapeHtml(p.executor)} · Предприятие: ${escapeHtml(p.addressees)}</p><p>Начало: ${escapeHtml(fullDate(p.start))} · Срок исполнения: ${escapeHtml(fullDate(p.deadline))}</p></div><table class="import-preview-table"><thead><tr>${['Код','Головной этап','Наименование','Исполнитель','Адресаты','Начало','Срок исполнения','Комментарий'].map(value=>`<th>${value}</th>`).join('')}</tr></thead><tbody>${rows.map(row=>`<tr>${[row.code,row.parentCode||'Основной проект',row.title,row.executor,row.addressees,fullDate(row.start),fullDate(row.deadline),row.comment].map(value=>`<td>${escapeHtml(value)}</td>`).join('')}</tr>`).join('')}</tbody></table>${candidate.rows.length>200?`<p>В предпросмотре первые 200 из ${candidate.rows.length} этапов. При импорте будут загружены все этапы.</p>`:''}`;
}
async function updateImportPreview(){
 const epoch=networkEpoch,file=importFile,version=++importReadVersion;importCandidate=null;$('confirmImportBtn').disabled=true;$('importValidation').innerHTML='';
 if(!file){$('importPreview').textContent='Выберите файл Excel для проверки.';return}
 $('importPreview').textContent='Проверяем Excel…';
 try{const candidate=await B.importExcel(file);if(epoch!==networkEpoch||file!==importFile||version!==importReadVersion)return;importCandidate=candidate;$('confirmImportBtn').disabled=false;$('importValidation').innerHTML=`<div class="notice ok"><b>Проверка пройдена.</b> Этапов: ${candidate.rows.length}.<br>${candidate.warnings.map(escapeHtml).join('<br>')}</div>`;renderExcelImportPreview(candidate)
 }catch(error){if(epoch!==networkEpoch||version!==importReadVersion)return;$('importValidation').innerHTML=`<div class="notice err"><b>Импорт невозможен:</b> ${escapeHtml(error.message||error)}</div>`;$('importPreview').textContent='Исправьте файл и выберите его повторно.'}
}
function openImport(){if(window.ProductionServer&&networkSessionRole!=='admin'){message('err','Обмен полной базой доступен только администратору.');return}if(B.native()){openModal("exchangeDbModal");window.ProductionDbExchange.open(false,networkSessionRole);return;}importFile=null;importReadVersion++;importCandidate=null;$('importExcelFile').value='';$('importExcelName').textContent='Выберите файл .xlsx';$('confirmImportBtn').disabled=true;$('importValidation').innerHTML='';$('importPreview').textContent='Выберите файл Excel для проверки.';openModal('importModal')}

async function confirmImport(){
 if(!importCandidate)return;const candidate=importCandidate.state;
 if(J.fingerprint(state)!==savedSnapshot&&(state.project.name||state.stages.length)&&!confirm('Открыть импортируемый проект? Несохранённые изменения текущего проекта будут заменены только после подписанного сохранения.'))return;
 closeModal('importModal');await openSignature({type:'save',state:candidate,defaultComment:'Импорт проекта из Excel'});
}

function renderGantt(){
 const box=$('ganttChart'),items=D.visibleStageRows(state,{hideDependents:hideDependentStages}).filter(x=>stageMatchesFilter(x.stage));
 const visible=items.length,total=state.stages.length,filterText={active:'только невыполненные',all:'все этапы',done:'только выполненные'}[completionFilter];$('ganttFilterSummary').textContent=`Показано: ${filterText}${hideDependentStages?' · без зависимых':''} · ${visible} из ${total}`;
 if(!items.length){box.innerHTML='<div class="gantt-empty">Нет этапов для выбранного фильтра.</div>';$('ganttPeriod').textContent='';return}
 const dates=items.flatMap(x=>[x.stage.start,x.stage.deadline]).filter(D.validDate).map(Date.parse);if(!dates.length){box.innerHTML='<div class="gantt-empty">Для диаграммы нужны корректные даты.</div>';return}
 const day=86400000,rawStart=Math.min(...dates),rawEnd=Math.max(...dates),asDate=ms=>new Date(ms),utc=(y,m,d)=>Date.UTC(y,m,d),monthNames=['Январь','Февраль','Март','Апрель','Май','Июнь','Июль','Август','Сентябрь','Октябрь','Ноябрь','Декабрь'];
 let start=rawStart,end=rawEnd,tickDates=[],timelineWidth=900;
 if(ganttScale==='day'){for(let t=start;t<=end;t+=day)tickDates.push(t);timelineWidth=Math.max(900,tickDates.length*32)}
 else if(ganttScale==='week'){const d=asDate(start),shift=(d.getUTCDay()+6)%7;start-=shift*day;end+=((7-((asDate(end).getUTCDay()+6)%7)-1)%7)*day;for(let t=start;t<=end;t+=7*day)tickDates.push(t);timelineWidth=Math.max(900,tickDates.length*96)}
 else if(ganttScale==='month'){let d=asDate(start);start=utc(d.getUTCFullYear(),d.getUTCMonth(),1);d=asDate(end);end=utc(d.getUTCFullYear(),d.getUTCMonth()+1,1)-day;for(let t=start;t<=end;){tickDates.push(t);const x=asDate(t);t=utc(x.getUTCFullYear(),x.getUTCMonth()+1,1)}timelineWidth=Math.max(900,tickDates.length*120)}
 else{let d=asDate(start),quarterMonth=Math.floor(d.getUTCMonth()/3)*3;start=utc(d.getUTCFullYear(),quarterMonth,1);d=asDate(end);quarterMonth=Math.floor(d.getUTCMonth()/3)*3;end=utc(d.getUTCFullYear(),quarterMonth+3,1)-day;for(let t=start;t<=end;){tickDates.push(t);const x=asDate(t);t=utc(x.getUTCFullYear(),x.getUTCMonth()+3,1)}timelineWidth=Math.max(900,tickDates.length*180)}
 const span=Math.max(1,Math.round((end-start)/day)+1),pctMs=ms=>Math.max(0,Math.min(100,(ms-start)/day/span*100)),pct=v=>pctMs(Date.parse(v)),format=ms=>fullDate(asDate(ms).toISOString().slice(0,10));
 const tickLabel=ms=>{const d=asDate(ms),dd=String(d.getUTCDate()).padStart(2,'0'),mm=String(d.getUTCMonth()+1).padStart(2,'0');if(ganttScale==='day')return `${dd}.${mm}`;if(ganttScale==='week'){const finish=asDate(Math.min(ms+6*day,end)),fd=String(finish.getUTCDate()).padStart(2,'0'),fm=String(finish.getUTCMonth()+1).padStart(2,'0');return d.getUTCMonth()===finish.getUTCMonth()?`${dd}–${fd}.${fm}`:`${dd}.${mm}–${fd}.${fm}`};if(ganttScale==='month')return `${monthNames[d.getUTCMonth()].slice(0,3)} ${d.getUTCFullYear()}`;return `${Math.floor(d.getUTCMonth()/3)+1} кв. ${d.getUTCFullYear()}`};
 const ticks=tickDates.map(ms=>`<span class="gantt-tick" style="left:${pctMs(ms)}%">${tickLabel(ms)}</span>`).join(''),gridlines=tickDates.map(ms=>`<span class="gantt-gridline" style="left:${pctMs(ms)}%"></span>`).join('');
 const today=Date.parse(isoToday()),todayLine=today>=start&&today<=end?`<span class="gantt-today" style="left:${pctMs(today)}%"><span>Сегодня</span></span>`:'';
 $('ganttPeriod').textContent=`${format(start)} — ${format(end)}`;let html=`<div class="gantt-grid" style="--timeline-width:${timelineWidth}px"><div class="gantt-label"><b>Этап / связь</b></div><div class="gantt-axis">${ticks}${todayLine}</div>`;
 for(const {stage:s,depth} of items){const left=pct(s.start),width=Math.max(0.7,(Math.round((Date.parse(s.deadline)-Date.parse(s.start))/day)+1)/span*100),st=derivedStageVisualStatus(s),parent=s.parentUid?stageId(byUid(s.parentUid)):'Заказ № '+rootId(),fullLabel=stageId(s)+' · '+s.title;html+=`<div class="gantt-label" style="padding-left:${11+depth*14}px"><div><span class="node-title" title="${escapeHtml(fullLabel)}">${escapeHtml(fullLabel)}</span><small title="${escapeHtml(statusText(st)+' · связь → '+parent)}">${escapeHtml(statusText(st))} · связь → ${escapeHtml(parent)}</small></div></div><div class="gantt-track">${gridlines}${todayLine}<span class="gantt-bar ${st}" style="left:${left}%;width:${width}%" aria-label="${escapeHtml(s.title+', '+statusText(st)+', '+fullDate(s.start)+' — '+fullDate(s.deadline))}" title="${escapeHtml(s.title+' · '+statusText(st)+' · '+fullDate(s.start)+' — '+fullDate(s.deadline))}">${escapeHtml(s.title)}</span></div>`}box.innerHTML=html+'</div>';
}
function compactGanttForPrint(size){
 const clone=$('ganttChart').cloneNode(true),grid=clone.querySelector('.gantt-grid');if(!grid)return clone.innerHTML;
 grid.style.width='100%';if(!document.documentMode)grid.style.setProperty('--timeline-width','100%');const ticks=[...grid.querySelectorAll('.gantt-axis .gantt-tick')],limits=size==='A3'?{day:24,week:18,month:16,quarter:12}:{day:16,week:12,month:10,quarter:8},limit=limits[ganttScale],stride=Math.max(1,Math.ceil(ticks.length/limit));
 ticks.forEach((tick,i)=>{if(i%stride&&i!==ticks.length-1)tick.remove()});let visibleTicks=[...grid.querySelectorAll('.gantt-axis .gantt-tick')];if(visibleTicks.length>1){const last=visibleTicks[visibleTicks.length-1],previous=visibleTicks[visibleTicks.length-2],gap=parseFloat(last.style.left)-parseFloat(previous.style.left),safeGap=size==='A3'?9:12;if(gap<safeGap)previous.remove();visibleTicks=[...grid.querySelectorAll('.gantt-axis .gantt-tick')]}if(visibleTicks.length && parseFloat(visibleTicks[visibleTicks.length-1].style.left)>88)visibleTicks[visibleTicks.length-1].classList.add('gantt-tick-last');
 const table=document.createElement('table');table.className='gantt-paper-table';
 const header=table.createTHead(),body=table.createTBody(),cells=Array.from(grid.children);
 for(let i=0;i+1<cells.length;i+=2){
   const row=(i===0?header:body).insertRow();
   for(const item of [cells[i],cells[i+1]]){
     const cell=document.createElement(i===0?'th':'td');
     if(i===0)cell.scope='col';
     cell.appendChild(item);row.appendChild(cell);
   }
 }
 return table.outerHTML
}
let ganttPrintRestore=null;
function prepareGanttPrint(size){
 if(ganttPrintRestore)ganttPrintRestore();
 if(!state.stages.length){message('err','Добавьте этапы для печати диаграммы Ганта.');return}renderGantt();if(!$('ganttChart').querySelector('.gantt-bar')){message('err','Нет видимых этапов для печати. Проверьте фильтры диаграммы.');return}
 const scaleText={day:'по дням',week:'по неделям',month:'по месяцам',quarter:'по кварталам'}[ganttScale],oldTitle=document.title;
 $('ganttPrint').innerHTML=`<div class="gantt-print-header"><div><h1>Диаграмма Ганта</h1><div>Заказ № ${escapeHtml(state.project.orderNo||'—')} · ${escapeHtml(state.project.name||'Без названия')}</div></div><div class="gantt-print-meta">Формат ${size}, альбомная ориентация · масштаб ${scaleText}<br>${escapeHtml($('ganttPeriod').textContent)}</div></div><div class="gantt-chart">${compactGanttForPrint(size)}</div>`;
 preparePrintPage(size,size==='A3'?10:8);document.body.classList.add('print-gantt',size==='A3'?'print-gantt-a3':'print-gantt-a4');document.title=`Диаграмма Ганта Заказ ${fileSafe(state.project.orderNo)} ${size}`;
 let restored=false;const restore=()=>{if(restored)return;restored=true;ganttPrintRestore=null;document.body.classList.remove('print-gantt','print-gantt-a3','print-gantt-a4');$('ganttPrint').innerHTML='';document.title=oldTitle;clearPrintPage();window.removeEventListener('afterprint',restore)};window.addEventListener('afterprint',restore);
 ganttPrintRestore=restore;
 return restore;
}
window.addEventListener('beforeprint',()=>{
 if(activeView==='gantt' && !ganttPrintRestore && state.stages.length)prepareGanttPrint('A4');
});
function openGanttPaper(size,restore){
 const preview=window.open('','_blank');
 if(!preview){invokePrintDialog(restore);return}
 try{
   const doc=preview.document;
   doc.documentElement.lang='ru';doc.title=document.title;
   const base=doc.createElement('base');base.href=document.baseURI;doc.head.append(base);
   for(const node of document.head.querySelectorAll('style,link[rel="stylesheet"]')){
     doc.head.append(doc.importNode(node,true));
   }
   const chart=doc.importNode($('ganttPrint'),true);chart.removeAttribute('aria-hidden');
   const actions=doc.createElement('nav');actions.className='paper-actions';
   const title=doc.createElement('strong');title.textContent='Диаграмма Ганта · '+size;
   const print=doc.createElement('button');print.type='button';print.className='btn primary';print.textContent='Печать';print.id='printPaper';
   const close=doc.createElement('button');close.type='button';close.className='btn';close.textContent='Закрыть';
   actions.append(title,print,close);doc.body.className='gantt-paper-window print-gantt print-gantt-'+size.toLowerCase();
   doc.body.replaceChildren(actions,chart);
   print.addEventListener('click',()=>preview.print());close.addEventListener('click',()=>preview.close());
   preview.opener=null;preview.focus();
 }catch(error){preview.close();throw error}finally{restore()}
}
function printGantt(size){
 try{
   const restore=prepareGanttPrint(size);if(!restore)return;
   if(window.ProductionServer)openGanttPaper(size,restore);
   else schedulePrint(restore);
 }catch(error){printFailure(error,ganttPrintRestore)}
}

function desktopLocal(){return window.ProductionServer?Boolean(window.__PRODUCTION_SERVER__.offline):window.ProductionDesktop&&!window.ProductionShared}
function showSessionEnterprise(name){
 const label=$('sessionEnterprise');
 label.hidden=typeof name!=='string';
 label.textContent=label.hidden?'':name?'Моё предприятие: '+name:'Предприятие не назначено';
}
function updateNetworkState(status,text=''){
 if(status?.active&&status.userId!=null&&typeof status.enterprise==='string')showSessionEnterprise(status.enterprise);
 if(status&&typeof status.role==='string'){networkSessionRole=status.role;updateUserActions()}
 const chip=$('networkState');if(!networkMode){chip.hidden=true;return}chip.hidden=false;
 const occupied=status?.occupied??0,maximum=status?.maximum??SESSION_LIMIT;chip.className='network-state '+(status?.active?'connected':'waiting');
 if(autonomous && status?.active && !text){
  chip.textContent='На этом ПК · '+(status.displayName||'Первичная настройка');
  chip.title='Открыто сеансов на этом компьютере: '+occupied+' из '+maximum;
  return;
 }
 chip.textContent=text||(desktopLocal()?(status?.active?'Локальный сеанс · '+(status.displayName||'Первичная настройка'):'Войдите под своим профилем'):(status?.active?`Сетевые сеансы: ${occupied} из ${maximum} · ${status.displayName||'сеанс активен'}`:`Сетевые сеансы: ${occupied} из ${maximum}`));
}
function lockNetworkWorkspace(locked){
 if(locked)resetStatistics();
 document.querySelector('.shell').inert=locked;document.querySelector('.tabs').inert=locked;
 $('profilesBtn').disabled=locked;$('auditBtn').disabled=locked;
 $('networkLogoutBtn').hidden=!networkMode||!networkSessionActive;
}
function clearProjectWorkspace(){
 state=emptyProject();savedSnapshot=null;persistedStatuses=new Map();lastNetworkDraftFingerprint='';
 syncForm();render();
}
let lastInputOwner=null,sessionDeadline=0,deadlineTimer=null,deadlineWarned=false;
if(window.ProductionServer){
 for(const type of ['pointerdown','keydown','input','wheel','touchstart']){
  window.addEventListener(type,event=>{
   if(event.isTrusted && !document.hidden && networkSessionActive && networkSessionUserId)lastInputOwner=networkSessionUserId;
  },{capture:true,passive:true});
 }
 document.addEventListener('visibilitychange',()=>{
   if(!document.hidden){checkScreenDeadline();void pollNetworkSession()}
 });
}
function clearSessionWarnings(){
 clearTimeout(deadlineTimer);sessionDeadline=0;lastInputOwner=null;deadlineWarned=false;
 $('sessionTimeoutNotice').hidden=true;$('pinLimitNotice').hidden=true;
}
function checkScreenDeadline(){
 if(!sessionDeadline||!networkSessionActive||!networkSessionUserId||networkTransition)return;
 if(Date.now()<sessionDeadline)return;
 // Redact the workspace even when a pending request has lost its connection.
 interruptBrowserSession();
 $('networkLoginModal').classList.add('open');
 $('networkLoginStatus').textContent='Время сеанса истекло. Повторите вход под своим профилем.';
 void initializeNetworkMode();
}
function updateSessionWarnings(status){
 if(!window.ProductionServer||!networkSessionActive||status.userId!==networkSessionUserId||!status.userId)return;
 const limits=status.pinLimits,notice=$('pinLimitNotice');
 notice.hidden=status.role!=='admin'||!(limits?.profiles||limits?.addresses);
 notice.textContent=notice.hidden?'':('Временно ограничена проверка PIN. Профилей — '+limits.profiles+', сетевых адресов — '+limits.addresses+'. Проверьте причину повторных отказов.');
 if(!Number.isFinite(status.idleRemaining)||!Number.isFinite(status.lifetimeRemaining))return;
 const remaining=Math.min(status.idleRemaining,status.lifetimeRemaining);
 const warn=$('sessionTimeoutNotice');
 warn.hidden=remaining>60;
 if(!warn.hidden){
  warn.textContent='До завершения сеанса '+remaining+' с. '+(status.lifetimeRemaining<=60?'Сохраните проект и войдите повторно.':'Для продолжения нажмите клавишу или щёлкните в рабочей области.');
  if(!deadlineWarned)void flushNetworkDraft(true);
 }
 deadlineWarned=!warn.hidden;
 clearTimeout(deadlineTimer);sessionDeadline=Date.now()+(remaining+1)*1000;
 deadlineTimer=setTimeout(checkScreenDeadline,(remaining+1)*1000);
}
function interruptBrowserSession(){
 interruptedWorkspace={ownerId:networkSessionUserId,state,savedSnapshot,persistedStatuses};
 networkEpoch++;networkSessionActive=false;clearTimeout(networkDraftTimer);
 clearNetworkIdentity();clearProjectWorkspace();lockNetworkWorkspace(true);
}
function clearNetworkIdentity(){
 versionWarning=null;syncVersionNotice(false);
 clearSessionWarnings();
 updateAuditPresence([]);
 showSessionEnterprise(null);
 projectCatalog.clear();
 resetStatistics();
 window.ProductionDbExchange.reset();networkSessionUserId=null;networkSessionRole=null;adminSession=null;pendingSignatureAction=null;importCandidate=null;importFile=null;importReadVersion++;dictionaryEntries=[];updateUserActions();
 document.querySelectorAll('input[type="password"]').forEach(input=>input.value='');document.querySelectorAll('.modal-backdrop.open').forEach(modal=>modal.classList.remove('open'));
 setAdminPageMode(false);setWorkspace('registry');
}
function startNetworkPolling(){clearInterval(networkTimer);networkTimer=setInterval(()=>void pollNetworkSession(),2000)}
function scheduleNetworkDraft(){
 if(!networkMode||!networkSessionActive||networkTransition||networkEvictionStarted||(!state.project.name&&!state.project.orderNo&&!state.stages.length))return;
 clearTimeout(networkDraftTimer);networkDraftTimer=setTimeout(()=>void flushNetworkDraft(false),800);
}
async function flushNetworkDraft(force){
 if(networkDraftPending){await networkDraftPending.catch(()=>{});return flushNetworkDraft(force)}
 if(!networkMode||!networkSessionActive||(window.ProductionServer&&!networkSessionUserId))return true;
 const fingerprint=J.fingerprint(state);if(!force&&fingerprint===lastNetworkDraftFingerprint)return true;
 const epoch=networkEpoch;
 const pending=B.networkSaveDraft(state,networkSessionUserId);networkDraftPending=pending;
 try{const result=await pending;if(epoch!==networkEpoch)return false;lastNetworkDraftFingerprint=fingerprint;if(result.location==='localRecoveryQueue')updateNetworkState({active:true,occupied:'?',maximum:SESSION_LIMIT},'Сеть недоступна · черновик сохранён на этом компьютере');return true}
 catch(error){if(epoch===networkEpoch)updateNetworkState({active:false,occupied:'?',maximum:SESSION_LIMIT},'Нет связи · изменения остаются на этом компьютере');return false}
 finally{if(networkDraftPending===pending)networkDraftPending=null}
}
async function pollNetworkSession(){
 if(!networkMode||networkTransition||networkEvictionStarted||networkPollPending)return;
 const inputOwner=lastInputOwner;lastInputOwner=null;
 const watchedId=state.databaseId,watchedBase=state.baseRevision;
 const epoch=networkEpoch,pending=B.networkStatus(inputOwner,watchedId);networkPollPending=pending;
 try{const status=await pending;if(epoch!==networkEpoch)return;
  if(window.ProductionServer&&networkSessionActive&&networkSessionUserId!==null&&(!status.active||status.userId!==networkSessionUserId)){
   interruptBrowserSession();
   if(status.active&&status.userId){activateNetworkSession(status);return}
   await initializeNetworkMode();
   if(!networkSessionActive&&!$('networkLoginBtn').disabled)$('networkLoginStatus').textContent='Сеанс завершён. Войдите под своим профилем, чтобы продолжить работу.';
   return;
  }
  if(window.ProductionServer && status.active && Number.isSafeInteger(watchedId) && status.watchedProjectId===watchedId
      && watchedId===state.databaseId && watchedBase===state.baseRevision && typeof watchedBase==='string'
      && Object.hasOwn(status,'currentRevision')){
    versionWarning=status.currentRevision===watchedBase?null:{id:watchedId,base:watchedBase,removed:status.currentRevision===null};
    syncVersionNotice(J.fingerprint(state)!==savedSnapshot);
  }
  updateSessionWarnings(status);
  updateAuditPresence(status.active && status.role==='admin' && status.userId===networkSessionUserId && Array.isArray(status.onlineUserIds)?status.onlineUserIds:[]);
  updateNetworkState(status);
  if(networkSessionActive&&!status.active){networkEpoch++;networkSessionActive=false;clearNetworkIdentity();clearTimeout(networkDraftTimer);lockNetworkWorkspace(true);$('networkLoginPin').value='';$('networkLoginModal').classList.add('open');$('networkLoginStatus').className='network-login-status error';$('networkLoginStatus').textContent='Сеанс завершён. Войдите повторно. Несохранённый проект остаётся в этом окне.';return}
  if(status.evictionRequested){networkEvictionStarted=true;updateNetworkState(status,'Входит администратор · сохраняем черновик и закрываем сеанс…');if(!await flushNetworkDraft(true))throw Error('Не удалось сохранить черновик');await B.networkFinishEviction();}
 }
 catch(_error){updateAuditPresence(null);updateNetworkState({active:false,occupied:'?',maximum:SESSION_LIMIT},desktopLocal()?'Локальная база временно недоступна':'Общая папка временно недоступна')}
 finally{if(networkPollPending===pending)networkPollPending=null;networkEvictionStarted=false}
}
function activateNetworkSession(status,showOnboarding=true){
 clearSessionWarnings();
 if(interruptedWorkspace){
   if(interruptedWorkspace.ownerId===status.userId){
     ({state,savedSnapshot,persistedStatuses}=interruptedWorkspace);syncForm();render();
   }
   interruptedWorkspace=null;
 }
 networkEpoch++;networkSessionActive=true;networkSessionUserId=Number.isSafeInteger(status.userId)&&status.userId>0?status.userId:null;networkSessionRole=status.role||null;lockNetworkWorkspace(false);$('networkLoginModal').classList.remove('open');$('networkLoginPin').value='';updateNetworkState(status);startNetworkPolling();void pollNetworkSession();scheduleNetworkDraft();
 if(window.ProductionServer&&networkSessionUserId!==null)void refreshAutocomplete();
 if((window.ProductionServer||window.ProductionDesktop)&&networkSessionUserId!==null)setTimeout(()=>void maybeShowOnboarding(),250);else if(showOnboarding&&!onboardingSeen())setTimeout(()=>{markOnboardingSeen();openOnboarding(0)},250);
}

async function logoutNetworkSession(){
 if(!networkMode||!networkSessionActive||networkTransition)return;
 if(statisticsController&&!await statisticsController.requestLeave())return;
 if($('confirmSignedSaveBtn').disabled||$('createAuditUserBtn').disabled||$('savePersonalPinBtn').disabled){message('info','Дождитесь завершения сохранения перед выходом.');return}
 networkTransition=true;networkEpoch++;clearTimeout(networkDraftTimer);$('networkLogoutBtn').disabled=true;lockNetworkWorkspace(true);
 try{
  if(!await flushNetworkDraft(true))throw Error('Не удалось сохранить черновик. Сеанс оставлен открытым; повторите выход.');
  await B.networkLogout();networkSessionActive=false;interruptedWorkspace=null;clearNetworkIdentity();clearProjectWorkspace();
  await initializeNetworkMode();
 }catch(error){message('err',String(error))}
 finally{networkTransition=false;$('networkLogoutBtn').disabled=false;lockNetworkWorkspace(!networkSessionActive);void pollNetworkSession()}
}
async function submitNetworkLogin(){
 const button=$('networkLoginBtn'),statusBox=$('networkLoginStatus'),userId=$('networkLoginUser').value;if(button.disabled||networkTransition)return;button.disabled=true;statusBox.className='network-login-status';statusBox.textContent=desktopLocal()?'Проверяем PIN…':'Проверяем PIN и свободное место…';
 try{const result=await B.networkLogin(userId?Number(userId):null,$('networkLoginPin').value);if(result.state==='active'||result.state==='standalone'){activateNetworkSession({active:true,userId:userId?Number(userId):null,occupied:result.occupied,maximum:result.maximum,displayName:result.displayName||$('networkLoginUser').selectedOptions[0]?.textContent||'',role:result.role||null,enterprise:result.enterprise});return}statusBox.className='network-login-status error';statusBox.textContent=result.state==='full'?`Все места заняты (${result.maximum} из ${result.maximum}). Закройте программу на одном из компьютеров и повторите вход.`:'Администратор запросил освобождение места. Подождите несколько секунд и нажмите «Войти» ещё раз.'}
 catch(error){statusBox.className='network-login-status error';statusBox.textContent=String(error)}finally{button.disabled=false}
}
function setLoginDirectory(users){
 const employees=users.filter(u=>u.active&&!u.deleted);
 const group=$('networkEnterprise'),search=$('networkNameSearch'),select=$('networkLoginUser');
 const canonical=name=>(name||'').trim().toLocaleLowerCase('ru');
 const companies=new Map();
 for(const user of employees){if(user.enterprise)companies.set(canonical(user.enterprise),user.enterprise);}
 group.replaceChildren(new Option('Все предприятия','*'));
 for(const [key,label] of Array.from(companies).sort((a,b)=>a[1].localeCompare(b[1],'ru')))group.add(new Option(label,'org:'+key));
 if(employees.some(user=>!user.enterprise))group.add(new Option('Предприятие не указано',''));
 search.value='';
 function filter(){
   const previous=select.value;
   const found=employees.filter(user=>(group.value==='*'||group.value===(user.enterprise?'org:'+canonical(user.enterprise):''))&&canonical(user.displayName).includes(canonical(search.value)));
   select.replaceChildren(...found.map(user=>new Option(user.displayName+' · '+roleLabel(user.role),String(user.id))));
   if(found.some(user=>String(user.id)===previous))select.value=previous;
   if(!found.length)select.add(new Option('Сотрудники не найдены',''));
   select.disabled=!found.length;$('networkLoginBtn').disabled=!found.length;
   $('networkLoginPin').value='';
 }
 group.onchange=filter;search.oninput=filter;select.onchange=()=>{$('networkLoginPin').value='';};filter();
}
async function initializeNetworkMode(){
 const epoch=networkEpoch;
 try{$('networkLoginBtn').disabled=false;$('networkLoginStatus').textContent='';const status=await B.networkStatus();if(epoch!==networkEpoch)return;if(!status.enabled)return;networkMode=true;updateNetworkState(status);startNetworkPolling();lockNetworkWorkspace(!networkSessionActive);const users=await B.listAuditUsers();if(epoch!==networkEpoch)return;if(networkSessionActive&&status.active)return;if((window.ProductionServer||window.ProductionDesktop)&&status.active&&status.userId){activateNetworkSession(status,false);return;}if(!users.length){const result=await B.networkLogin(null,'');if(result.state!=='active')throw Error('Нет свободного места для первичной настройки. Закройте лишние окна программы и нажмите «Повторить».');activateNetworkSession({active:true,occupied:result.occupied,maximum:result.maximum,displayName:'Первичная настройка'},false);await openProfiles();$('newAuditUserName').focus();return}setLoginDirectory(users);$('networkLoginModal').classList.add('open');requestAnimationFrame(()=>$('networkLoginUser').focus())}
 catch(error){networkMode=true;lockNetworkWorkspace(true);$('networkLoginModal').classList.add('open');$('networkLoginBtn').disabled=true;$('networkLoginStatus').className='network-login-status error';$('networkLoginStatus').textContent=(desktopLocal()?'Не удалось открыть локальную базу: ':'Не удалось открыть общую рабочую папку: ')+error}
}

function newProject(){if((state.project.name||state.stages.length)&&!confirm('Очистить текущий проект и начать новый?'))return;state=emptyProject();savedSnapshot=null;persistedStatuses=new Map();syncForm();render();refreshAutocomplete();message('ok','Создан новый пустой проект.')}
function loadDemo(){if((state.project.name||state.stages.length)&&!confirm('Заменить текущий проект демонстрационным?'))return;state={databaseId:null,project:{name:'Демонстрационный заказ №924',orderNo:'924',initiator:'Производственная дирекция',executor:'Исполнитель А',addressees:'Производственная дирекция',start:'2026-06-01',deadline:'2026-11-30'},nextSeq:9,collapsed:{},stages:[
{uid:'d1',seq:1,sort:1,parentUid:null,title:'Модуль А',executor:'Исполнитель А',addressees:'Производственная дирекция',start:'2026-06-01',deadline:'2026-06-30',status:'work'},
{uid:'d2',seq:2,sort:2,parentUid:null,title:'Модуль Б',executor:'Исполнитель А',addressees:'Производственная дирекция',start:'2026-06-01',deadline:'2026-06-30',status:'work'},
{uid:'d3',seq:3,sort:3,parentUid:null,title:'Сборочное изделие',executor:'Исполнитель А',addressees:'Производственная дирекция',start:'2026-06-05',deadline:'2026-08-31',status:'work'},
{uid:'d4',seq:4,sort:1,parentUid:'d3',title:'Блок управления',executor:'Исполнитель Б',addressees:'Производственная дирекция',start:'2026-06-10',deadline:'2026-07-15',status:'work'},
{uid:'d5',seq:5,sort:2,parentUid:'d3',title:'Комплект ЗИП',executor:'Исполнитель В',addressees:'Производственная дирекция',start:'2026-06-15',deadline:'2026-08-10',status:'work'},
{uid:'d6',seq:6,sort:4,parentUid:null,title:'Блок В',executor:'Исполнитель А',addressees:'Производственная дирекция',start:'2026-06-10',deadline:'2026-09-15',status:'work'},
{uid:'d7',seq:7,sort:5,parentUid:null,title:'Узел Г',executor:'Исполнитель А',addressees:'Производственная дирекция',start:'2026-07-01',deadline:'2026-10-30',status:'new'},
{uid:'d8',seq:8,sort:6,parentUid:null,title:'Привода',executor:'Исполнитель А',addressees:'Производственная дирекция',start:'2026-07-15',deadline:'2026-11-30',status:'new'}]};savedSnapshot=null;persistedStatuses=new Map();syncForm();render();refreshAutocomplete();message('ok','Загружен демонстрационный производственный цикл.')}
function openPersonalPin(){
 if(!networkSessionUserId||networkTransition)return;
 $('personalPinForm').reset();$('personalPinError').textContent='';openModal('personalPinModal');
}
async function submitPersonalPin(event){
 event.preventDefault();const button=$('savePersonalPinBtn'),box=$('personalPinError'),epoch=networkEpoch;
 if(!networkSessionUserId||networkTransition||button.disabled)return;
 const current=$('currentPersonalPin').value,next=$('newPersonalPin').value;
 if(next!==$('repeatPersonalPin').value){box.textContent='Введённые PIN не совпадают.';$('repeatPersonalPin').focus();return;}
 box.textContent='';button.disabled=true;
 try{await B.changePersonalPin(current,next);if(epoch!==networkEpoch)return;
  $('personalPinForm').reset();closeModal('personalPinModal',true);message('ok','Личный PIN изменён. Для входа и подписи используйте новый PIN.');
 }catch(error){if(epoch===networkEpoch){box.textContent=String(error);$('currentPersonalPin').value='';$('currentPersonalPin').focus();}}
 finally{button.disabled=false;}
}
function focusable(container){return [...container.querySelectorAll('button:not([disabled]),input:not([disabled]),select:not([disabled]),textarea:not([disabled]),[tabindex]:not([tabindex="-1"])')].filter(element=>element.offsetParent!==null)}
function openModal(id){const backdrop=$(id);modalReturnFocus.set(id,document.activeElement);backdrop.classList.add('open');requestAnimationFrame(()=>{const controls=focusable(backdrop),preferred=controls.find(element=>element.matches('input:not([type="hidden"]),select,textarea'));(preferred||controls[0]||backdrop.querySelector('.modal')).focus()})}
function closeModal(id,force=false){if(id==='personalPinModal'){if(!force&&$('savePersonalPinBtn').disabled)return;$('personalPinForm').reset();$('personalPinError').textContent='';}if(id==="exchangeDbModal")window.ProductionDbExchange.reset();if(id==="stageModal")window.ProductionDbExchange.stageNotes(null,null);if(id==='networkLoginModal'&&!networkSessionActive)return;if(id==='saveConfirmationModal'&&!force&&$('confirmSignedSaveBtn').disabled)return;const backdrop=$(id);if(!backdrop?.classList.contains('open'))return;if(id==='projectsModal'){if(projectCatalog.isSaving())return;projectCatalog.clear()}if(id==='onboardingModal')markOnboardingSeen();if(id==='importModal'){importReadVersion++;importFile=null;}backdrop.classList.remove('open');if(id==='saveConfirmationModal')pendingSignatureAction=null;const target=modalReturnFocus.get(id);modalReturnFocus.delete(id);if(target?.isConnected)target.focus();resumeGuide()}
function topOpenModal(){return [...document.querySelectorAll('.modal-backdrop.open')].at(-1)||null}
function trapModalFocus(event,modal){const controls=focusable(modal);if(!controls.length)return;const first=controls[0],last=controls.at(-1);if(event.shiftKey&&document.activeElement===first){event.preventDefault();last.focus()}else if(!event.shiftKey&&document.activeElement===last){event.preventDefault();first.focus()}}
function enhanceAccessibility(){document.querySelectorAll('.modal-backdrop').forEach((backdrop,index)=>{backdrop.setAttribute('role','dialog');backdrop.setAttribute('aria-modal','true');const heading=backdrop.querySelector('h2');if(heading){if(!heading.id)heading.id=`modalTitle${index+1}`;backdrop.setAttribute('aria-labelledby',heading.id)}const close=backdrop.querySelector('[data-close]');if(close&&!close.getAttribute('aria-label'))close.setAttribute('aria-label','Закрыть окно')});document.querySelectorAll('label:not([for])').forEach((label,index)=>{const control=label.querySelector('input,select,textarea')||label.nextElementSibling;if(control?.matches?.('input,select,textarea')){if(!control.id)control.id=`field${index+1}`;label.htmlFor=control.id}})}
function clearStatisticsPrint(){document.body.classList.remove('print-statistics')}
function resetStatistics(){if(statisticsController)statisticsController.invalidate();statisticsController=null;clearStatisticsPrint()}
async function requestWorkspace(view,focusTab=false){
 if(activeView==='statistics'&&view!=='statistics'&&statisticsController&&!await statisticsController.requestLeave())return false;
 setWorkspace(view,focusTab);return true;
}
async function installStatisticsCloseGuard(){
 if(!window.ProductionDesktop||!window.__TAURI__?.window?.getCurrentWindow)return;
 try{
  const nativeWindow=window.__TAURI__.window.getCurrentWindow();let pending=false;
  await nativeWindow.onCloseRequested(async event=>{
   if(!statisticsController?.isEditing())return;
   event.preventDefault();if(pending)return;pending=true;
   try{if(await statisticsController.requestLeave())await nativeWindow.close();}
   catch(error){message('err','Не удалось закончить настройку статистики: '+error);}
   finally{pending=false;}
  });
 }catch(error){message('info','Перед закрытием завершите настройку статистики кнопкой «Сохранить настройки» или «Отмена».');}
}
async function showStatistics(){
 if(!B.native()){$('statisticsMount').textContent='Статистика сохранённых проектов доступна в Windows-приложении.';return}
 if(!statisticsController)statisticsController=ProductionStatistics.create({
  container:$('statisticsMount'),backend:B,
  sourceLabel:window.ProductionServer?(desktopLocal()?'Производственный цикл · автономная база':'Производственный цикл · сервер'):undefined,
  getSession:()=>({key:String(networkEpoch)+':'+(networkSessionUserId===null?'standalone':networkSessionUserId),ready:!networkMode||(networkSessionActive&&!networkTransition)}),
  openProject:(projectId,stageUid)=>loadProjectById(projectId,stageUid),
  download:(text,name)=>B.saveStatisticsFile(name,text),
  print:async()=>{document.body.classList.add('print-statistics');try{await B.printStatistics()}catch(error){clearStatisticsPrint();throw error}}
 });
 await statisticsController.show();
}
window.addEventListener('afterprint',clearStatisticsPrint);
function setWorkspace(view,focusTab=false){if(view!=='admin')userAdministration.close();activeView=view;document.querySelectorAll('.tab').forEach(tab=>{const selected=tab.dataset.view===view;tab.classList.toggle('active',selected);tab.setAttribute('aria-selected',String(selected));tab.tabIndex=selected?0:-1;if(selected&&focusTab)tab.focus()});['registry','deadlines','gantt','statistics','admin'].forEach(name=>{const panel=$(name+'View'),active=view===name;panel.classList.toggle('active',active);panel.setAttribute('aria-hidden',String(!active))});if(view==='gantt')renderGantt();if(view==='deadlines')showDeadlineControl();if(view==='statistics')void showStatistics();else clearStatisticsPrint();if(view==='registry')resumeGuide();else suspendGuide()}

const onboardingSteps=[
 {title:'1. Заполните основной проект',html:'<p>Начните с карточки проекта: название, номер заказа, инициатор, исполнитель, предприятие и даты. Поля со звёздочкой обязательны.</p><div class="onboarding-example"><b>Пример</b><span>Заказ № 924 · «Изготовление привода» · срок до 30.11.2026</span></div>'},
 {title:'2. Добавляйте этапы',html:'<p>Нажмите большую кнопку «Создать этап». Для зависимого этапа выберите головной этап в поле «Головной этап / основной проект». Для повторяющегося этапа нажмите «Копировать» в его строке: заполнение сохранится, а ID и статус будут новыми. Подчинённые этапы и подтверждение выполнения не копируются.</p><div class="onboarding-example"><b>Пример подчинённости</b><span>Заказ № 924 → Сборочное изделие → Блок управления</span></div>'},
 {title:'3. Контролируйте сроки и статусы',html:'<p>Вкладка «Контроль сроков» показывает риски по всем проектам. Выполненные этапы по умолчанию скрыты из рабочего реестра, но остаются в отчёте и проценте выполнения.</p><p>Структура подчинённости свёрнута при запуске; её можно развернуть или распечатать.</p>'},
 {title:'4. Подпишите изменение',html:'<p><b>Руководитель проекта, проверяющий или администратор</b> может подтвердить завершение этапа официальным документом. Возвратить выполненный этап в работу может только администратор.</p><p>Рабочие профили создаёт вошедший администратор со своим PIN. Свой PIN любой пользователь может сменить через «Сменить PIN». Административные функции открываются отдельно по PIN администратора.</p>'}
];
function renderOnboarding(){const step=onboardingSteps[onboardingStep];$('onboardingStepLabel').textContent=`Шаг ${onboardingStep+1} из ${onboardingSteps.length}`;$('onboardingTitle').textContent=step.title;$('onboardingContent').innerHTML=step.html;$('onboardingBackBtn').disabled=onboardingStep===0;$('onboardingNextBtn').innerHTML=(onboardingStep===onboardingSteps.length-1?icon('check')+'Начать работу':'Далее'+icon('chevron-right'))}
function openOnboarding(step=0){onboardingStep=Math.max(0,Math.min(onboardingSteps.length-1,step));renderOnboarding();openModal('onboardingModal')}
function onboardingSeen(){try{return localStorage.getItem(networkSessionUserId?'production-cycle-onboarding-user-'+networkSessionUserId:'production-cycle-onboarding-v1')==='done'}catch(_e){return false}}
function markOnboardingSeen(){try{localStorage.setItem(networkSessionUserId?'production-cycle-onboarding-user-'+networkSessionUserId:'production-cycle-onboarding-v1','done')}catch(_e){}}
let onboardingClaimEpoch=null, pendingGuideEpoch=null;
function guideCanOpen(){
 return activeView==='registry' && !document.querySelector('.modal-backdrop.open');
}
function suspendGuide(){
 const guide=$('onboardingModal');
 if(!guide.classList.contains('open'))return;
 guide.classList.remove('open');modalReturnFocus.delete('onboardingModal');
 if(networkSessionActive)pendingGuideEpoch=networkEpoch;
}
function resumeGuide(){
 if((window.ProductionServer||window.ProductionDesktop)&&networkSessionActive)
   queueMicrotask(()=>void maybeShowOnboarding());
}
async function maybeShowOnboarding(){
 const epoch=networkEpoch;
 if(!networkSessionActive||networkSessionUserId===null||!guideCanOpen())return;
 if(onboardingClaimEpoch!==epoch){
   onboardingClaimEpoch=epoch;
   try{
     const result=await B.claimOnboarding();
     if(epoch!==networkEpoch||!result.show)return;
     pendingGuideEpoch=epoch;
   }catch(_error){if(epoch===networkEpoch)onboardingClaimEpoch=null;return;}
 }
 if(pendingGuideEpoch===epoch && guideCanOpen()){
   pendingGuideEpoch=null;markOnboardingSeen();openOnboarding(0);
 }
}

function nextOnboarding(){if(onboardingStep<onboardingSteps.length-1){onboardingStep++;renderOnboarding();return}closeModal('onboardingModal')}
function previousOnboarding(){if(onboardingStep>0){onboardingStep--;renderOnboarding()}}
document.querySelectorAll('[data-close]').forEach(b=>b.onclick=()=>closeModal(b.dataset.close));document.querySelectorAll('.modal-backdrop').forEach(m=>m.addEventListener('mousedown',e=>{if(e.target===m&&m.id!=='networkLoginModal')closeModal(m.id)}));
$('statisticsBackBtn').onclick=()=>void requestWorkspace('registry',true);
$('createChildStageBtn').onclick=createChildFromOpenStage;
$('xdbFirstImport').onclick=()=>{openModal('exchangeDbModal');window.ProductionDbExchange.open(true)};
$('saveStageBtn').onclick=saveStage;$('deleteStageBtn').onclick=()=>editStageUid&&deleteStage(editStageUid);$('pdfReportBtn').onclick=printPdfReport;$('validateBtn').onclick=showValidation;$('exportBtn').onclick=openExport;$('saveJsonBtn').onclick=saveProject;$('loadJsonBtn').onclick=showProjects;$('profilesBtn').onclick=openProfiles;$('auditBtn').onclick=openAudit;$('confirmAdminLoginBtn').onclick=confirmAdminLogin;$('closeAdminBtn').onclick=closeAdminWorkspace;$('confirmSignedSaveBtn').onclick=confirmSignedAction;$('createAuditUserBtn').onclick=createAuditUser;$('refreshAuditBtn').onclick=loadAuditEvents;$('verifyAuditBtn').onclick=verifyAudit;$('importBtn').onclick=openImport;$('jsonFile').onchange=e=>{if(e.target.files[0])loadJsonFile(e.target.files[0]);e.target.value=''};$('newBtn').onclick=newProject;$('demoBtn').onclick=loadDemo;$('completeProjectBtn').onclick=completeRootProject;$('onboardingBackBtn').onclick=previousOnboarding;$('onboardingNextBtn').onclick=nextOnboarding;
$('personalPinBtn').onclick=openPersonalPin;$('personalPinForm').onsubmit=submitPersonalPin;
for(const id of ['hideDependentStages','ganttHideDependentStages'])$(id).onchange=event=>{setDependentStageVisibility(event.target.checked);render()};
$('networkRetryBtn').onclick=initializeNetworkMode;$('networkLoginBtn').onclick=submitNetworkLogin;$('networkLogoutBtn').onclick=logoutNetworkSession;$('networkLoginPin').addEventListener('keydown',event=>{if(event.key==='Enter')submitNetworkLogin()});
document.querySelector('.more-actions-menu').addEventListener('click',event=>{if(event.target.closest('button'))event.currentTarget.closest('details').removeAttribute('open')});
$('stageStatus').onchange=updateCompletionScope;$('completionScope').onchange=updateCompletionScope;
$('refreshBackupsBtn').onclick=loadBackups;$('createBackupBtn').onclick=createBackup;
$('dictionaryKind').onchange=loadDictionary;$('dictionarySearch').oninput=renderDictionary;
$('deadlineSearch').oninput=renderDeadlineControl;$('refreshDeadlinesBtn').onclick=showDeadlineControl;
$('completionFilter').onchange=$('ganttCompletionFilter').onchange=e=>selectStageFilter(e.target.value,e.target.value!=='active');
$('showDoneStages').onclick=()=>selectStageFilter(completionFilter==='done'?'all':'done',true);
$('revealStages').onclick=showAllStages;
$('toggleStructureBtn').onclick=toggleStructure;$('printStructureBtn').onclick=printStructure;$('ganttScale').onchange=e=>{ganttScale=e.target.value;renderGantt()};$('printGanttA4Btn').onclick=()=>printGantt('A4');$('printGanttA3Btn').onclick=()=>printGantt('A3');
$('importExcelFile').onchange=e=>{importFile=e.target.files[0]||null;$('importExcelName').textContent=importFile?importFile.name:'Выберите файл .xlsx';updateImportPreview()};$('confirmImportBtn').onclick=confirmImport;$('downloadImportTemplateBtn').onclick=downloadImportTemplate;$('hintsBtn').onclick=()=>openOnboarding(0);$('projectSearchForm').onsubmit=event=>{event.preventDefault();showProjects()};
document.querySelectorAll('[data-preview]').forEach(b=>b.onclick=()=>{previewKind=b.dataset.preview;document.querySelectorAll('.preview-tab').forEach(x=>x.classList.toggle('active',x===b));updatePreview()});
$('downloadOutBtn').onclick=async()=>{try{const d=exportCache||await exportData();await downloadText($('outFileName').textContent,d.out)}catch(e){message('err','Ошибка экспорта: '+e)}};$('downloadInBtn').onclick=async()=>{try{const d=exportCache||await exportData();await downloadText($('inFileName').textContent,d.in)}catch(e){message('err','Ошибка экспорта: '+e)}};

document.querySelectorAll('.tab').forEach(tab=>{tab.onclick=()=>void requestWorkspace(tab.dataset.view);tab.onkeydown=event=>{if(!['ArrowLeft','ArrowRight','Home','End'].includes(event.key))return;event.preventDefault();const tabs=[...document.querySelectorAll('.tab')],current=tabs.indexOf(tab);const next=event.key==='Home'?0:event.key==='End'?tabs.length-1:(current+(event.key==='ArrowRight'?1:-1)+tabs.length)%tabs.length;void requestWorkspace(tabs[next].dataset.view,true)}});document.querySelectorAll('[data-audit-view]').forEach(button=>{button.onclick=()=>setAuditView(button.dataset.auditView);button.onkeydown=event=>{if(!['ArrowLeft','ArrowRight','Home','End'].includes(event.key))return;event.preventDefault();const tabs=[...document.querySelectorAll('[data-audit-view]')],current=tabs.indexOf(button);const next=event.key==='Home'?0:event.key==='End'?tabs.length-1:(current+(event.key==='ArrowRight'?1:-1)+tabs.length)%tabs.length;setAuditView(tabs[next].dataset.auditView,true)}});
window.addEventListener('beforeunload',e=>{if(statisticsController?.isEditing()||((state.project.name||state.stages.length)&&J.fingerprint(state)!==savedSnapshot)){e.preventDefault();e.returnValue=''}});
document.addEventListener('visibilitychange',()=>{if(document.visibilityState==='hidden')void flushNetworkDraft(true);else if(networkSessionActive)void pollNetworkSession()});
window.addEventListener('pageshow',()=>{if(networkSessionActive)void pollNetworkSession()});
window.addEventListener('focus',()=>{if(networkSessionActive)void pollNetworkSession()});
document.addEventListener('keydown',e=>{if(autonomous&&$('localHelp').open)return;const modal=topOpenModal();if(!modal)return;if(e.key==='Escape'){e.preventDefault();if(modal.id!=='networkLoginModal')closeModal(modal.id)}else if(e.key==='Tab')trapModalFocus(e,modal)});
async function boot(){void installStatisticsCloseGuard();if(window.ProductionServer||window.ProductionDesktop){$('networkLoginTitle').textContent=autonomous?'Вход в базу этого ПК':window.__PRODUCTION_SERVER__?.testEdition?'Вход в тестовую базу на этом ПК':'Вход в производственный цикл';document.querySelector('.network-login-modal .onboarding-step').textContent=autonomous?'Автономная версия':window.__PRODUCTION_SERVER__?.testEdition?'Тестовая база':desktopLocal()?'Локальная рабочая база':'Общая рабочая база';}if(B.native()){document.querySelector('.network-login-modal .modal-body > p').textContent='Выберите свой профиль и введите персональный PIN.';document.querySelector('.network-limit-note').textContent=window.ProductionServer?'Для смены пользователя нажмите «Выйти из сеанса».':window.ProductionShared?'Общие данные хранятся в серверной папке. Окно программы работает на этом компьютере. Для смены пользователя нажмите «Выйти из сеанса».':'Данные хранятся в локальной папке программы. Для смены пользователя нажмите «Выйти из сеанса».';}enhanceAccessibility();setWorkspace('registry');setAuditView('journal');syncForm();render();if(window.ProductionServer)lockNetworkWorkspace(true);else refreshAutocomplete();await initializeNetworkMode();if(window.__TAURI__?.core?.invoke)await window.__TAURI__.core.invoke("frontend_ready");if(!networkMode&&!onboardingSeen())setTimeout(()=>{markOnboardingSeen();openOnboarding(0)},250)}
void boot();
})();
