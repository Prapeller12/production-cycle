'use strict';
(() => {
  const $ = id => document.getElementById('xdb' + id);
  const invoke = (name,args={})=>window.ProductionServer?window.ProductionServer.invoke(name,args):window.__TAURI__.core.invoke(name,args);
  const plannedLabels={applied:'Будет применено',already_accounted:'Уже учтено',needs_review:'На согласование',rejected:'Без изменения'};
  const labels={applied:'Применено',already_accounted:'Уже учтено',needs_review:'Требуется решение',rejected:'Отклонено'};
  const fields={title:'Название',executor:'Исполнитель',start:'Начало',deadline:'Срок',comment:'Комментарий',addressees:'Адресаты',status:'Статус',parentUid:'Вышестоящий этап',sort:'Порядок','$create':'Новый этап','$delete':'Удаление','$note':'Отдельное примечание',name:'Проект',orderNo:'Заказ',topic:'Тематика'};
  let mode='export', catalog=[], encoded='', plan=null, session=0, busy=false, firstRun=false;
  let planVersion=0, sourceVersion=0, single=false, projectId=0, tabVersion=0;
  const selectedFields=()=>Array.from($('Mapping').querySelectorAll('[data-field-id]:checked'),e=>e.dataset.fieldId);
  function el(tag,text){const n=document.createElement(tag);if(text!=null)n.textContent=text;return n}
  function status(t){$('Status').textContent=t}
  const confirmedDone=()=>Array.from($('Mapping').querySelectorAll('input[data-review-id]:checked'),e=>e.dataset.reviewId);
  function signingVisibility(){
    const hide=single&&mode==='import'&&!plan?.canApply;
    $('Pin').closest('label').hidden=hide;
    $('CommentLabel').hidden=hide||firstRun||(mode!=='import'&&!$('ReviewPane').open);
    $('Go').hidden=hide;
  }
  function updateSignature(){
    signingVisibility();
    if(mode!=='import'||firstRun)return;
    const trust=$('Mapping').querySelector('[data-trust]');
    const selected=confirmedDone();
    if(single){
      const manual=plan?.singleProject?.manual, count=selectedFields().length;
      $('Go').textContent=plan?.singleProject?.createAfterDeletion?'Подписать и создать карточку':manual?'Подписать и применить ('+count+')':'Подписать и добавить проект';
      $('Go').disabled=!plan?.canApply||!trust?.checked||!$('Pin').value.trim()||!$('Comment').value.trim()||(manual&&!count);
      return
    }
    if(plan?.summary && $('Mapping').querySelector('[data-done-result]')){
      $('Mapping').querySelector('[data-done-result]').textContent='Будет перенесено выполненных этапов — '+(plan.summary.importedDone+selected.length)+'.';
    }
    $('Go').disabled=!plan||(!plan.canApply && window.ProductionServer && !selected.length)||!$('Pin').value.trim()||!$('Comment').value.trim()||Boolean(trust&&!trust.checked);
  }
  function invalidate(){planVersion++;plan=null;signingVisibility();$('PlanRows').replaceChildren();$('Go').disabled=mode==='import'||(single&&!projectId);if(mode==='import')status('')}
  function forgetSource(){sourceVersion++;if(mode==='import'&&!firstRun){$('Pin').value='';$('Comment').value=''}encoded='';$('ImportPicker').replaceChildren();if(mode==='import')projectId=0;$('Mapping').replaceChildren();$('Plan').hidden=true;invalidate()}
  function positionActions(){
    const editing=mode==='import'&&!firstRun;
    $('Footer').classList.toggle('exchange-update-footer',editing);
    if(editing){$('Footer').insertBefore($('Status'),$('Plan'));$('Footer').insertBefore($('Go'),$('Close'))}
    else{$('GoHome').append($('Go'));$('StatusHome').append($('Status'))}
  }
  function reset(){session++;tabVersion++;single=false;projectId=0;$('ImportPicker').replaceChildren();$('ExportPicker').replaceChildren();busy=false;firstRun=false;catalog=[];encoded='';plan=null;
    for(const id of ['Pin','Pass','Comment','File']) $(id).value='';
    for(const id of ['Mapping','PlanRows','Reviews','Status']) $(id).replaceChildren();
    $('ReviewPane').open=false;$('ReviewPane').hidden=false;$('ExportTab').disabled=false;$('PinLabel').textContent='Ваш персональный ПИН';
  }
  function showFileProtection(){
    const isExport=mode==='export';
    $('PassLabel').hidden=!isExport;
    if(isExport)return;
    const file=$('File').files[0];
    if(!file)return;
    const reader=new FileReader();
    const isCurrent=()=>mode==='import' && $('File').files[0]===file;
    reader.onload=()=>{
      if(!isCurrent())return;
      const header=String.fromCharCode(...new Uint8Array(reader.result));
      $('PassLabel').hidden=header==='SQLite format 3\0';
      if($('PassLabel').hidden)$('Pass').value='';
    };
    reader.onerror=()=>{if(isCurrent())$('PassLabel').hidden=false};
    reader.readAsArrayBuffer(file.slice(0,16));
  }
  function tab(next,one=false){
    const version=++tabVersion;single=one;mode=next;projectId=0;
    if(!firstRun){$('Pin').value='';$('Comment').value='';$('Pass').value='';$('File').value=''}
    $('ExportPicker').replaceChildren();
    $('SinglePane').hidden=!one;
    $('SingleHint').textContent=next==='export'?'В защищённый файл .pcproj войдёт сохранённая версия одного проекта с этапами и историей. Учётные записи и другие проекты останутся в базе.':
      'Выберите .pcproj, полную .pcdb или .db старой программы. При совпадении проекта вы сами отметите статусы и даты. Другие проекты и пользователи останутся без изменений.';
    $('SingleExport').classList.toggle('active',one&&next==='export');
    $('SingleImport').classList.toggle('active',one&&next==='import');
    $('File').accept=one?'.pcproj,.pcdb,.db,.sqlite,.sqlite3':'.pcdb,.db,.sqlite,.sqlite3';
    $('Inspect').textContent=one?'Показать проекты в файле':window.ProductionServer&&!firstRun?'Проверить изменения':'Распознать файл';
    $('ExportPane').hidden=one||next!=='export';
    if(one&&next==='export'){
      invoke('exchange_single_list').then(res=>{
        if(version!==tabVersion)return;
        ProjectExchangeView.picker($('ExportPicker'),res.projects,id=>{projectId=id;$('Go').disabled=!id;status('')});
        if(!res.projects.length)status('Сначала сохраните проект.');
      }).catch(e=>{if(version===tabVersion)status(String(e?.message||e))});
    }
    showFileProtection();positionActions();$('ImportPane').hidden=next!=='import';$('ImportActions').hidden=next!=='import';$('CommentLabel').hidden=next!=='import'&&!$('ReviewPane').open;
    $('ExportTab').classList.toggle('active',!one&&next==='export');$('ImportTab').classList.toggle('active',!one&&next==='import');
    $('PassHint').textContent=next==='export'?'От 12 символов. Передайте фразу получателю отдельно.':'Введите фразу переданного файла. Для старой открытой базы оставьте поле пустым.';
    $('Go').textContent=next==='export'?'Скачать базу':'Подписать и применить';forgetSource();status('');
    if(one&&next==='export'){$('Go').textContent='Скачать проект';$('Go').disabled=true;status('Загрузка списка проектов…')}
    if(one&&next==='import')updateSignature();
    $('SinglePane').closest('.modal-body').scrollTop=0;
  }
  function guarded(fn){return async()=>{if(busy)return;const generation=session;busy=true;try{await fn(()=>generation===session)}catch(e){if(generation===session)status(String(e?.message||e))}finally{if(generation===session)busy=false}}}
  function open(first=false,role=null){
    reset();firstRun=first;
    const server=Boolean(window.ProductionServer);
    $('SingleExport').hidden=$('SingleImport').hidden=!server||first||role!=='admin';
    $('ImportTab').hidden=server && !first && role!=='admin';
    $('ImportTab').textContent=server && !first?'Обновить проекты из базы':'Импортировать базу';
    if(server && !first)$('ReviewPane').hidden=true;
    $('Inspect').textContent=server && !first?'Проверить изменения':'Распознать файл';
    tab(first?'import':'export');
    if(first){
      $('ExportTab').disabled=true;$('ReviewPane').hidden=true;$('CommentLabel').hidden=true;
      $('Go').textContent='Перенести базу';$('PinLabel').textContent='ПИН администратора из переносимой базы';
      $('PassHint').textContent='Для обычного файла .db оставьте поле пустым. Для защищённого .pcdb введите фразу файла.';
    }
  }
  function checkbox(label,key,box){
    const line=el('label');line.className='checkline';
    const input=el('input');input.type='checkbox';input.dataset[key]='1';
    line.append(input,document.createTextNode(label));box.append(line);return input;
  }
  const addProfiles=()=>Boolean($('Mapping').querySelector('[data-profiles]')?.checked);
  function profileReport(list,box){for(const line of list||[])box.append(el('p',line));}
  function bootPreview(res){
    const box=$('Mapping');
    box.replaceChildren(el('p','Профилей: '+res.profiles+' · Проектов: '+res.projects+' · Этапов: '+res.stages+' · Записей журнала: '+res.events),
      el('pre',(res.desktop?'База настольной программы · SHA-256 файла':res.sender+' · SHA-256 открытого ключа')+'\n'+res.fingerprint));
    if(Number.isInteger(res.completedStages))box.append(el('p','Выполненных этапов в действующих проектах — '+res.completedStages+'. После входа нажмите «Выполнено» в реестре.'));
    checkbox(res.desktop?'Я проверил источник и состав базы.':'Я сверил отпечаток ключа с отправителем.','trust',box);
    const label=el('label','Администратор переносимой базы'),select=el('select');select.dataset.admin='1';
    for(const user of res.admins)select.append(new Option(user.name+' · '+user.fingerprint,user.id));
    label.append(select);box.append(label);plan=res;$('Go').disabled=!res.admins.length;
    status('Для переноса подтвердите личность администратора его прежним ПИН.');
  }
  function choices(){return Array.from($('Mapping').querySelectorAll('select[data-guid]'),n=>{
    const links=Object.create(null);
    for(const stage of n.parentElement.nextElementSibling?.querySelectorAll('select[data-stage]')||[]){
      if(stage.value==='')throw Error('Укажите назначение каждого этапа старой базы.');
      links[stage.dataset.stage]=stage.value==='new'?null:stage.value.slice(2);
    }
    if(n.value==='')throw Error('Выберите назначение для проекта «'+n.dataset.name+'».');
    return {guid:n.dataset.guid,target:Number(n.value),confirmIndependent:n.dataset.collision==="1" && n.value==="0",stageLinks:links};
  })}
  async function legacyStages(project,select,box){
    const target=Number(select.value);box.replaceChildren();invalidate();
    if(target<=0 || project.target!=null)return;
    const label=el('p','Для каждого этапа из файла выберите соответствующий этап проекта или создайте новый.');box.append(label);
    const local=await invoke('production_load_snapshot_by_id',{projectId:target});
    if(!box.isConnected || Number(select.value)!==target)return;
    for(const st of project.stageRefs){
      const row=el('label','Из файла · № '+st.seq+' · '+st.title), input=el('select');
      input.dataset.stage=st.uid;input.append(new Option('Выберите назначение',''),new Option('Создать новый этап','new'));
      for(const v of local.stages)input.append(new Option('№ '+v.seq+' · '+v.title,'e:'+v.uid));
      input.onchange=invalidate;row.append(input);box.append(row);
    }
  }
  const args=()=>({data:encoded,passphrase:$('Pass').value});
  const fmt=v=>v==null?'—':typeof v==='string'?v:JSON.stringify(v);
  function details(list,container,preview=false){const states=preview?plannedLabels:labels;container.replaceChildren();for(const p of list){const h=el('h3',p.project);container.append(h);
    if(preview)container.append(el('p',p.changed?(p.priorRevision?'Обновить существующий проект':'Создать проект'):'Сверить существующий проект'));
    if(p.recoveredStages)container.append(el('p','Этапов к восстановлению: '+p.recoveredStages));
    if(p.historyAdded)container.append(el('p','Записей исходного журнала: '+p.historyAdded));
    if(!p.rows.length&&!p.receipt?.length)container.append(el('p','Карточка проекта сверена.'));
    for(const r of p.rows){const d=el('details');d.append(el('summary',(r.repeat?'Повтор · ':'')+states[r.state]+' · '+(fields[r.field]||r.field)),el('p',r.reason));
      if(!r.repeat)d.append(el('pre','Этап: '+fmt(r.stage)+'\nБыло: '+fmt(r.before)+'\nНа принимающем компьютере: '+fmt(r.server)+'\nПрислано: '+fmt(r.incoming)));container.append(d)}
    for(const r of p.receipt||[])container.append(el('p',(labels[r.state]||r.state)+' · '+r.reason));
  }}
  function showCompleted(box,s,localTime){
    if(!Number.isInteger(s.sourceDone))return;
    const group=el('section');group.className='completion-transfer';
    group.append(el('strong','Выполненные этапы'),el('p','В файле — '+s.sourceDone+' · Уже выполнено — '+s.alreadyDone+' · Пропущено — '+s.skippedDone));
    if(s.reviewDone?.length){
      const labels={new:'Не начато',work:'В работе',hold:'Приостановлено'};
      const details=el('details');details.open=true;
      details.append(el('summary','Подтвердите отдельно ('+s.reviewDone.length+')'),
        el('p','Дата этапа на сервере совпадает с датой в файле или новее. Отметьте только фактически выполненные этапы. Изменится статус, сроки и комментарии сохранятся.'));
      const list=el('div');list.className='completion-review';
      for(const row of s.reviewDone){
        const item=el('label'),choice=el('input'),text=el('span',row.label);
        choice.type='checkbox';choice.dataset.reviewId=row.id;
        text.append(el('small','На сервере «'+(labels[row.localStatus]||row.localStatus)+'» · '+localTime(row.localTime)+' · В файле «Выполнено» · '+localTime(row.sourceTime)));
        item.className='checkline';item.append(choice,text);list.append(item);
        choice.onchange=()=>{
          const trust=$('Mapping').querySelector('[data-trust]');if(trust)trust.checked=false;
          updateSignature();
        };
      }
      details.append(list);group.append(details);
    }
    if(s.blockedDone?.length){
      const issues=el('details');issues.append(el('summary','Почему пропущены этапы ('+s.blockedDone.length+')'));
      for(const item of s.blockedDone)issues.append(el('p',item));group.append(issues);
    }
    const total=el('strong','Будет перенесено выполненных этапов — '+s.importedDone+'.');
    total.dataset.doneResult='1';total.setAttribute('aria-live','polite');group.append(total);
    box.append(group);
  }
  $('ExportTab').onclick=()=>{if(!busy)tab('export')};$('ImportTab').onclick=()=>{if(!busy&&!firstRun)tab('import')};
  $('SingleExport').onclick=()=>{if(!busy&&!firstRun)tab('export',true)};
  $('SingleImport').onclick=()=>{if(!busy&&!firstRun)tab('import',true)};
  function fieldChanged(){
    const check=$('Mapping').querySelector('[data-trust]');if(check)check.checked=false;
    updateSignature();
  }
  async function compareProject(live,targetProjectId=null){
    if(!projectId)throw Error('Сначала выберите проект из файла.');
    invalidate();$('Mapping').replaceChildren();$('Pin').value='';$('Comment').value='';
    const v=planVersion;
    status('Сопоставление проекта и этапов…');
    const result=await invoke('exchange_single_preview',{...args(),projectId,targetProjectId});
    if(!live()||v!==planVersion)return;
    const box=$('Mapping');
    const choose=id=>guarded(valid=>compareProject(valid,id));
    if(result.singleProject.needsTarget){
      ProjectExchangeView.destinations(box,result,choose);
      updateSignature();
      status('Выберите карточку для сравнения. Данные ещё не изменены.');
      box.scrollIntoView({block:'start'});
      return;
    }
    plan=result;
    ProjectExchangeView.review(box,result,fieldChanged,choose);
    if(result.canApply){
      const recreate=result.singleProject.createAfterDeletion;
      const confirm=checkbox(recreate?'Создать новую карточку из файла. Источник и этапы проверены.':
        result.singleProject.manual?'Подтверждаю источник и каждое отмеченное изменение.':'Подтверждаю источник и создание одного проекта.','trust',box);
      if(recreate){confirm.id='xdbCreateAfterDeletion';confirm.dataset.fieldId='createAfterDeletion'}
      confirm.onchange=updateSignature;
    }
    updateSignature();
    status(result.singleProject.createAfterDeletion?'Проверьте этапы и подтвердите создание новой карточки.':!result.canApply?'Нет доступных изменений для записи.':result.singleProject.manual?'Отметьте поля, проверьте выбор и подтвердите его.':'Для добавления проверьте проект и подпишите перенос.');
    box.scrollIntoView({block:'start'});
  }
  async function showCatalog(current,initialId=0){
    status('Чтение проектов из файла…');
    const result=await invoke('exchange_single_catalog',args());
    if(!current())return;
    ProjectExchangeView.picker($('ImportPicker'),result.projects,id=>{
      projectId=id;invalidate();$('Mapping').replaceChildren();$('Pin').value='';$('Comment').value='';
      status(id?'Нажмите «Сравнить проект».':'Выберите один проект из списка.');
      updateSignature();
    },guarded(compareProject),initialId);
    if(!result.projects.length){status('В файле нет действующих проектов.');return}
    if(result.projects.length===1 || (initialId && projectId===initialId))await compareProject(current);
  }
  function pickFromDatabase(initialId=0){
    return guarded(async live=>{
      const file=$('File').files[0],phrase=$('Pass').value,data=encoded;
      if(!file||!data)return;
      const files=new DataTransfer();files.items.add(file);
      tab('import',true);$('File').files=files.files;$('Pass').value=phrase;encoded=data;showFileProtection();
      const version=sourceVersion;await showCatalog(()=>live()&&version===sourceVersion,initialId);
    });
  }
  function showAmbiguous(box,s){
    if(!s.ambiguous?.length)return;
    const group=el('section');group.className='completion-transfer';
    group.append(el('strong','Для этих проектов нужно выбрать рабочую карточку'),
        el('p','При общем обновлении они будут пропущены. Кнопка откроет сравнение одного проекта без записи остальных изменений.'));
    for(const source of s.ambiguous){
      const btn=el('button','Выбрать карточку · '+source.label+' · Выполнено '+source.done);
      btn.type='button';btn.className='btn project-select-one';btn.dataset.resolveProject=String(source.id);
      btn.onclick=pickFromDatabase(source.id);group.append(btn);
    }
    box.append(group);
  }
  $('File').onchange=()=>{$('Pass').value='';forgetSource();showFileProtection()};
  $('Pass').oninput=forgetSource;
  $('Comment').oninput=updateSignature;$('Pin').oninput=updateSignature;
  $('Inspect').onclick=guarded(async live=>{
    forgetSource();const version=sourceVersion;const current=()=>live()&&version===sourceVersion;const f=$('File').files[0];if(!f||f.size>256*1024*1024)throw Error('Выберите файл до 256 МиБ.');
    const url=await new Promise((resolve,reject)=>{
      const reader=new FileReader();reader.onload=()=>resolve(reader.result);
      reader.onerror=()=>reject(Error('Не удалось прочитать выбранный файл.'));reader.readAsDataURL(f);
    });
    if(!current()||$('File').files[0]!==f)return;
    encoded=url.slice(url.indexOf(',')+1);
    if(single){await showCatalog(current);return}
    if(firstRun){const res=await invoke('exchange_bootstrap_preview',args());if(current())bootPreview(res);return}
    if(window.ProductionServer){
      const result=await invoke('exchange_sync_preview',{...args(),compareIfStale:true});
      if(!current())return;
      const box=$('Mapping'), s=result.summary;
      showAmbiguous(box,s);
      const localTime=value=>value?new Date(value).toLocaleString('ru-RU'):'нет сохранённых проектов';
      if(result.readOnly){
        const info=el('section');info.className='completion-transfer';info.dataset.compareOnly='1';
        info.append(el('strong','Сверка выполненных этапов без записи'),
          el('p','В файле — '+s.sourceDone+' · Совпало — '+s.alreadyDone+' · Требуют проверки — '+s.skippedDone),
          el('p','Файл — '+localTime(result.sourceTime)+'. Сервер — '+localTime(result.targetTime)+'.'));
        for(const issue of [...s.skipped,...s.blockedDone])info.append(el('p',issue));
        for(const row of s.differences||[]){
          const item=el('p',row.label+' '),open=el('button','Найти в реестре');
          open.type='button';open.className='btn small';open.dataset.locateStage='1';
          open.onclick=()=>document.dispatchEvent(new CustomEvent('production-locate-stage',{detail:row}));
          item.append(open);info.append(item);
        }
        if(s.skippedDone)info.append(el('p','Для обновления выберите более свежую базу или проверьте указанные этапы в реестре и подтвердите выполнение по документам.'));
        const choose=el('button','Выбрать один проект из этого файла','btn');
        choose.type='button';choose.id='xdbChooseFromOld';
        choose.onclick=pickFromDatabase();
        box.prepend(choose);box.append(info);status('Файл не новее рабочей базы. Сверка завершена. Запись отключена.');
        $('Go').disabled=true;return;
      }
      box.append(el('p','Последние изменения в файле — '+localTime(result.sourceTime)+'. В системе — '+localTime(result.targetTime)+'.'),
        el('p','Новых проектов: '+s.newProjects+' · Обновляемых: '+s.updatedProjects+' · Новых этапов: '+s.addedStages+' · Обновляемых этапов: '+s.updatedStages));
      showCompleted(box,s,localTime);
      if(s.retainedDone)box.append(el('p','Сохранён статус «Выполнено» у этапов: '+s.retainedDone));
      if(s.skipped.length){const group=el('details');group.append(el('summary','Пропущено проектов: '+s.skipped.length));for(const item of s.skipped)group.append(el('p',item));box.append(group)}
      if(!result.canApply&&!s.reviewDone?.length){status(s.ambiguous?.length?'Выберите карточку, чтобы сверить один проект.':'Изменений для записи нет.');return}
      plan=result;checkbox('Источник базы и состав изменений проверены.','trust',box).onchange=updateSignature;
      updateSignature();status(s.reviewDone?.length?'Проверьте спорные статусы до подписания. Повторно применить тот же файл нельзя.':'Введите личный ПИН и комментарий, чтобы подтвердить обновление.');return
    }
    const res=await invoke('exchange_preview',{...args(),choices:null});if(!current())return;
    catalog=res.complete?[]:await invoke('production_list_projects');if(!current())return;
    status('Нажмите «Обновить», чтобы увидеть изменения до подписи.');
    const box=$('Mapping');box.replaceChildren(el('p','Источник: '+res.sender));
    if(res.legacy && res.projects.some(p=>p.partialLegacy)){
      box.append(el('p','Этот файл ранее принимался, но в связанном проекте сейчас меньше этапов, чем в исходной базе. Нажмите «Обновить». Предпросмотр покажет этапы, которые остались на рассмотрении при первом переносе. Проверьте список и подпишите восстановление.'));
    }
    if(res.legacy||res.keys.length){for(const k of res.keys)box.append(el('pre',k.name+' · SHA-256 открытого ключа\n'+k.fingerprint));
      const l=el('label');l.className='checkline';const ck=el('input');ck.type='checkbox';ck.dataset.trust='1';ck.onchange=updateSignature;l.append(ck,document.createTextNode(res.legacy?'Происхождение старой базы проверено.':'Я сверил отпечатки новых ключей с отправителем.'));box.append(l)}
    if(res.profiles!=null&&res.isAdmin)checkbox('Добавить отсутствующие профили из этой базы с прежними ПИН и ролями.','profiles',box).onchange=invalidate;
    for(const p of res.projects){const l=el('label',p.name+' · заказ '+p.order+' · этапов '+p.stages);const s=el('select');s.dataset.guid=p.guid;s.dataset.name=p.name;
      s.append(new Option('Пропустить',-1));
      if(p.removed){s.disabled=true;s.value='-1';l.append(el('span',p.skipReason||'Связанный проект удалён в принимающей базе.'),s);box.append(l);continue}
      if(p.collision){
        s.dataset.collision='1';s.append(new Option('Создать отдельный проект с таким же названием и заказом',0));
        s.value='-1';s.onchange=invalidate;
        l.append(el('span','Совпадают название и заказ. Связь по идентификатору или подписи отсутствует.'),s);
        box.append(l);continue;
      }
      if(res.complete){s.append(new Option(p.target==null?'Будет создан':'Будет обновлён',p.target??0));s.value=String(p.target??0);s.hidden=true;l.append(el('span',s.selectedOptions[0].text),s);box.append(l);continue}
      if(p.target==null){
        const norm=value=>String(value||'').trim().toLocaleLowerCase('ru');
        const possible=catalog.filter(a=>norm(a.name)===norm(p.name)||norm(a.orderNo)===norm(p.order));
        s.add(new Option('Выберите назначение проекта',''),0);
        s.append(new Option('Создать самостоятельный проект',0));
        for(const a of [...possible,...catalog.filter(a=>!possible.includes(a))]){
          s.append(new Option('Обновить «'+a.name+'» · заказ '+a.orderNo+' · № '+a.projectId,a.projectId));
        }
        s.value=possible.length?'':'0';
      }
      else{s.append(new Option('Обновить связанный проект № '+p.target,p.target));s.value=String(p.target)}
      const stages=el('div');s.onchange=()=>{invalidate();if(res.legacy)legacyStages(p,s,stages).catch(e=>status(String(e)))};l.append(s);box.append(l,stages)}
    $('Plan').hidden=false;
  });
  $('Plan').onclick=guarded(async live=>{
    invalidate();const version=planVersion;
    const selected=choices();status('Проверяются изменения…');
    const res=await invoke('exchange_preview',{...args(),addProfiles:addProfiles(),choices:selected});
    if(!live()||version!==planVersion)return;
    plan=res;details(res.plan.projects,$('PlanRows'),true);profileReport(res.plan.newProfiles,$('PlanRows'));
    updateSignature();status('Предпросмотр готов. База ещё не изменена. Для записи укажите ПИН и комментарий и нажмите «Подписать и применить».');
    $('PlanRows').scrollIntoView({block:'nearest'});
  });
  $('Go').onclick=guarded(async live=>{
    if(mode==='export'&&single){
      if(!projectId)throw Error('Выберите сохранённый проект.');
      status('Подготовка зашифрованного проекта…');
      const path=await invoke('exchange_single_export',{projectId,pin:$('Pin').value,passphrase:$('Pass').value});
      if(live()){$('Pin').value='';$('Pass').value='';status('Файл проекта передан браузеру для скачивания. '+path)}
      return;
    }
    if(mode==='export'){const path=await invoke('exchange_export',{pin:$('Pin').value,passphrase:$('Pass').value});if(live()){status((window.ProductionServer?'Файл передан браузеру для скачивания:\n':'Зашифрованный файл сохранён:\n')+path);$('Pin').value='';$('Pass').value=''}return}
    if(!plan)throw Error('Сначала проверьте изменения.');
    if(firstRun){
      await invoke('exchange_bootstrap_commit',{...args(),token:plan.token,trust:Boolean($('Mapping').querySelector('[data-trust]')?.checked),adminId:Number($('Mapping').querySelector('[data-admin]').value),pin:$('Pin').value});
      if(live()){status('База перенесена. Открывается вход под прежними профилями.');await invoke(window.ProductionServer?'network_logout':'local_logout');location.reload()}return
    }
    if($('Go').disabled)throw Error('Для подписания введите личный ПИН и комментарий и подтвердите источник, если требуется.');
    if(single){
      const manual=plan.singleProject.manual,name=manual?plan.singleProject.targetName:plan.singleProject.name;
      const payload={...args(),projectId,targetProjectId:plan.singleProject.chosenTarget??null,token:plan.token,selectedFields:selectedFields(),trust:Boolean($('Mapping').querySelector('[data-trust]')?.checked),pin:$('Pin').value,comment:$('Comment').value};
      $('Go').disabled=true;status('Создание резервной копии и запись изменений…');
      let result;
      try{result=await invoke('exchange_single_commit',payload)}
      catch(error){
        if(live()){$('Pin').value='';if(/повторите проверку|состав базы|удалён|изменился/i.test(String(error))){invalidate();$('Mapping').replaceChildren()}updateSignature()}
        throw error
      }
      document.dispatchEvent(new CustomEvent('production-db-imported',{detail:result}));
      if(live()){
        forgetSource();$('File').value='';$('Pass').value='';$('Pin').value='';$('Comment').value='';showFileProtection();
        const receipt=el('section',undefined);receipt.className='completion-transfer';receipt.id='xdbProjectReceipt';
        const id=result.projects[0].target;
        receipt.append(el('strong',(manual?'Обновлён проект «':'Создан проект «')+name+'» · ID '+id),
            el('p','Выполнено после записи — '+result.savedDone+' из '+result.savedStages+'. В файле выполнено — '+result.summary.sourceDone+'.'),
            el('p',(manual?'Выбрано изменений — '+result.appliedFields+'. ':'')+'Этапов добавлено — '+result.summary.addedStages+', обновлено — '+result.summary.updatedStages+'.'));
        if(result.singleProject.createAfterDeletion){
          receipt.append(el('p','Удалённые карточки остались в архиве. В реестре доступна новая карточка с ID '+id+'.'));
        }
        if(manual){
          const summary=result.summary;
          receipt.append(el('p','Совпало ранее — '+summary.alreadyDone+' · Перенесено выполненных — '+summary.importedDone+
            ' · Не выбрано — '+(result.singleProject.availableDone-summary.importedDone)+' · Не сопоставлено — '+summary.skippedDone+'.'));
        }
        const open=el('button','Открыть проект ID '+id+' со всеми этапами');open.type='button';open.id='xdbOpenSaved';open.className='btn';
        open.onclick=()=>document.dispatchEvent(new CustomEvent('production-open-imported',{detail:{projectId:id}}));
        receipt.append(el('p','Другие проекты и профили пользователей не менялись.'),open);
        $('Mapping').append(receipt);status('Перенос одного проекта завершён.');receipt.scrollIntoView({block:'nearest'});
      }
      return
    }
    if(window.ProductionServer){
      let result;
      try{result=await invoke('exchange_sync_commit',{...args(),confirmedDone:confirmedDone(),token:plan.token,trust:Boolean($('Mapping').querySelector('[data-trust]')?.checked),pin:$('Pin').value,comment:$('Comment').value})}
      catch(error){if(!/ПИН|PIN|комментар/i.test(String(error)) && live())forgetSource();throw error}
      document.dispatchEvent(new CustomEvent('production-db-imported',{detail:result}));
      if(live()){
        const s=result.summary;forgetSource();$('Pin').value='';
        status('Обновление сохранено. Новых этапов — '+s.addedStages+', обновлено — '+s.updatedStages+'.');
        if(Number.isInteger(s.sourceDone)){
          const receipt=el('section');receipt.className='completion-transfer';
          receipt.append(el('strong','Выполненных этапов в файле — '+s.sourceDone),
            el('p','Перенесено — '+s.importedDone+' · Уже выполнено — '+s.alreadyDone+' · Пропущено — '+s.skippedDone+' · Не подтверждено — '+s.unconfirmedDone),
            el('p','Откройте проект и нажмите «Выполнено», чтобы увидеть все завершённые этапы, включая зависимые.'));
          for(const issue of [...s.skipped,...s.blockedDone])receipt.append(el('p',issue));
          $('Mapping').append(receipt);
        }
      }
      return
    }
    let result;try{result=await invoke('exchange_commit',{...args(),addProfiles:addProfiles(),choices:choices(),token:plan.token,trust:Boolean($('Mapping').querySelector('[data-trust]')?.checked),pin:$('Pin').value,comment:$('Comment').value})}catch(error){if(/предпросмотр|сопоставление|проект измен/i.test(String(error))&&live())invalidate();throw error}
    document.dispatchEvent(new CustomEvent('production-db-imported',{detail:result}));
    if(!live())return;
    details(result.projects,$('PlanRows'));profileReport(result.newProfiles,$('PlanRows'));plan=null;$('Go').disabled=true;$('Plan').hidden=true;$('Pin').value='';status('Приём записан.'+(result.backupWarning?' Резервная копия: '+result.backupWarning:''));
  });
  $('ReviewPane').ontoggle=signingVisibility;
  $('Refresh').onclick=guarded(async live=>{const list=await invoke('exchange_reviews');if(!live())return;const box=$('Reviews');box.replaceChildren();
    if(!list.length)box.append(el('p','Изменений на согласовании нет.'));
    for(const r of list){const d=el('details');d.append(el('summary',r.project+' · '+(fields[r.op.field]||r.op.field)),el('p',r.reason),el('pre','Было: '+fmt(r.op.before)+'\nСейчас: '+fmt(r.server)+'\nПрислано: '+fmt(r.op.after)));
      for(const [accept,t] of [[true,'Принять предложенное'],[false,'Оставить действующее']]){const b=el('button',t);b.className='btn';b.onclick=guarded(async valid=>{await invoke('exchange_resolve',{op:r.op.id,revision:r.revision,accept,pin:$('Pin').value,comment:$('Comment').value});if(valid()){d.remove();$('Pin').value='';status('Решение записано.')}});d.append(b)}box.append(d)}
  });
  let noteEpoch=0, noteProject=null,noteStage=null;
  function stageNotes(project,stage){noteEpoch++;noteProject=project;noteStage=stage;$('StageNotes').hidden=!(window.ProductionDesktop||window.ProductionServer)||!project||!stage;$('StageNotes').open=false;$('NoteText').value='';$('NotePin').value='';$('NoteResult').textContent='';$('NoteList').replaceChildren();}
  async function showNotes(){const epoch=noteEpoch;const notes=await invoke('exchange_notes',{project:noteProject,stage:noteStage});if(epoch!==noteEpoch)return;
    $('NoteList').replaceChildren(...notes.map(n=>el('p',n.author+' · '+n.at.slice(0,10)+' — '+n.after)));}
  $('StageNotes').ontoggle=()=>{if($('StageNotes').open)showNotes().catch(e=>{$('NoteResult').textContent=String(e)})};
  $('NoteSave').onclick=async()=>{const epoch=noteEpoch;$('NoteSave').disabled=true;try{await invoke('exchange_add_note',{project:noteProject,stage:noteStage,text:$('NoteText').value,pin:$('NotePin').value});if(epoch!==noteEpoch)return;$('NotePin').value='';$('NoteText').value='';$('NoteResult').textContent='Примечание подписано.';await showNotes()}catch(e){if(epoch===noteEpoch)$('NoteResult').textContent=String(e)}finally{$('NoteSave').disabled=false}};
  window.ProductionDbExchange={open,reset,stageNotes};
})();
