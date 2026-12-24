'use strict';
// Render only data returned by the host. Only the server can offer eligible destinations or
// supply field values. A choice triggers a new preview before any signature.
window.ProjectExchangeView=(()=>{
  const el=(tag,text,cls)=>{const e=document.createElement(tag);if(text!==undefined)e.textContent=text;if(cls)e.className=cls;return e};
  const time=v=>v?new Date(v).toLocaleString('ru-RU'):'—';
  const date=v=>v?v.split('-').reverse().join('.'):'—';
  const statuses={new:'Не начато',work:'В работе',done:'Выполнено',hold:'Приостановлено'};
  function picker(root,list,onchange,compare,initialId=0){
    root.replaceChildren();
    if(!list.length){root.append(el('p','Нет сохранённых проектов для выбора.'));return}
    const search=el('input'),select=el('select'),label=el('label','Поиск проекта'),choice=el('label','Проект'),info=el('p',undefined,'project-file-summary');
    search.id='xdbSearch';search.type='search';search.placeholder='Номер заказа или название';
    select.id='xdbChoice';label.append(search);choice.append(select);
    const row=el('div',undefined,'project-file-picker');row.append(label,choice);root.append(row,info);
    const button=el('button','Сравнить проект','btn primary');
    if(compare){button.id='xdbCompare';button.type='button';button.onclick=compare;root.append(button)}
    const describe=p=>'№ '+p.order+' · '+p.name+' · '+p.stages+' эт. · '+p.done+' вып. · '+time(p.updated)+' · ID '+p.id;
    function changed(){
      const item=list.find(p=>String(p.id)===select.value);
      info.hidden=!item;
      info.textContent=item?item.name+' · Заказ № '+item.order+' · Этапов '+item.stages+' · Выполнено '+item.done+' · '+time(item.updated):'';
      button.disabled=!item;onchange(item?.id||0);
    }
    function filter(){
      const q=search.value.trim().toLocaleLowerCase('ru').replace(/^№\s*/,'');
      const found=list.filter(p=>(p.order+' '+p.name).toLocaleLowerCase('ru').includes(q));
      select.replaceChildren(new Option(found.length?'Выберите проект ('+found.length+')':'Совпадений нет',''));
      for(const p of found)select.append(new Option(describe(p),String(p.id)));
      if(found.length===1)select.value=String(found[0].id);
      select.disabled=found.length===0;changed();
    }
    search.oninput=filter;select.onchange=changed;filter();
    if(initialId && list.some(item=>item.id===initialId)){
      select.value=String(initialId);changed();
    }
  }
  function destinations(root,result,choose){
    const p=result.singleProject, list=el('section',undefined,'project-targets');
    list.id='xdbTargets';
    list.append(el('h3','Выберите рабочую карточку'),
      el('p','Сверьте предприятие, даты и этапы. Кнопка «Сравнить» только покажет различия.'),
      el('div','В файле · № '+p.order+' · '+p.name+' · '+p.sourceEnterprise+
        ' · Срок '+date(p.sourceDeadline)+' · Выполнено '+result.summary.sourceDone+' из '+p.stages,'project-file-summary'));
    if(p.removedMatches)list.append(el('p','Удалённые карточки исключены из выбора. Их количество — '+p.removedMatches+'.'));
    const rows=el('div',undefined,'project-target-list');
    for(const target of p.candidates){
      const row=el('article',undefined,'project-target'), meta=el('div'), button=el('button','Сравнить с ID '+target.id,'btn');
      button.type='button';button.dataset.targetId=String(target.id);button.onclick=choose(target.id);
      meta.append(el('strong','ID '+target.id+' · № '+target.order+' · '+target.name+' · '+target.enterprise),
        el('p','Начало '+date(target.start)+' · Срок '+date(target.deadline)+' · Изменено '+time(target.updated)),
        el('p','Выполнено '+target.done+' из '+target.stages+' · Сопоставлено этапов '+target.matched+' из '+p.stages));
      if(target.historySeparate)meta.append(el('p','Подписи связаны с другой карточкой и останутся в её журнале.','project-caution'));
      row.append(meta,button);rows.append(row);
    }
    list.append(rows);root.append(list);
  }
  function review(root,result,changed,choose){
    const p=result.singleProject;
    const head=el('section',undefined,'project-compare-head');
    head.append(el('strong','№ '+p.order+' · '+p.name),
      el('p','В файле '+p.stages+' эт. · Выполнено '+result.summary.sourceDone+' · '+time(result.sourceTime)));
    if(!p.manual){
      if(p.createAfterDeletion){
        head.id='xdbRecovery';
        head.append(el('p','Действующей карточки нет. Совпадений среди удалённых — '+p.removedMatches+'.','project-caution'),
          el('p',p.sourceEnterprise+' · Начало '+date(p.sourceStart)+' · Срок '+date(p.sourceDeadline)),
          el('p','Можно создать новую карточку из этого файла. Дата файла этому не мешает. Удалённые карточки и их журналы сохранятся без изменений.'),
          el('strong','В новой карточке будет '+p.stages+' эт. · Выполнено '+result.summary.sourceDone+' из '+p.stages));
        if(p.historySeparate)head.append(el('p','Подписи из файла связаны с прежней карточкой. Журнал останется у неё. В новой карточке будет запись о переносе с вашей подписью.','project-caution'));
        if(p.notesAlreadyStored)head.append(el('p','Примечания, уже связанные с прежними записями, останутся у них. Количество — '+p.notesAlreadyStored+'.'));
      }else head.append(el('p','Будет создан один новый проект. Проверьте название и номер заказа.'));
      if(p.notes)head.append(el('p','Подписанных примечаний — '+p.notes));
    }else{
      head.append(el('p','В системе · ID '+p.target+' · № '+p.targetOrder+' · '+p.targetName+' · '+p.enterprise+' · '+time(result.targetTime)),
        el('p','Сейчас выполнено '+p.targetDone+' из '+p.targetStages+'. Из завершённых в файле уже совпало '+result.summary.alreadyDone+
          ', можно перенести '+p.availableDone+', не сопоставлено '+result.summary.skippedDone+'.'));
      if(p.chosenTarget){
        const back=el('button','Выбрать другую карточку','btn small');back.type='button';
        back.id='xdbChangeTarget';back.onclick=choose(null);head.append(back);
      }
    }
    const details=el('details');
    details.append(el('summary','Проверка источника'),el('p',p.sender),el('small',(p.legacy?'SHA-256 файла · ':'SHA-256 открытого ключа · ')+p.fingerprint));
    head.append(details);root.append(head);
    if(!p.manual){
      const list=el('details');
      list.append(el('summary','Посмотреть этапы ('+p.stages+')'));
      for(const s of p.changes.stages)list.append(el('p','№ '+s.seq+' · '+s.title+' · '+statuses[s.status]+' · '+date(s.start)+' – '+date(s.deadline)));
      root.append(list);return;
    }
    if(p.historySeparate){
      head.append(el('p','Исходная история связана с другой карточкой. Она останется там. Выбранные поля будут записаны как новое исправление с вашей подписью и ссылкой на файл.','project-caution'));
    }else if(p.fields.some(f=>f.field==='status'&&f.after==='done')){
      head.append(el('p','При переносе статуса «Выполнено» сохраняется подписанная история этого проекта.'));
    }
    if(p.blocked.length){
      const issues=el('details');issues.append(el('summary','Не удалось сопоставить этапы ('+p.blocked.length+')'));
      for(const row of p.blocked)issues.append(el('p',row));root.append(issues);
    }
    if(!p.fields.length){root.append(el('p','Доступных различий в статусах и сроках нет.'));return}
    const additions=p.fields.filter(f=>f.field==='add');
    if(additions.length)head.append(el('p','Недостающих этапов — '+additions.length+'. Фильтр «Новые этапы» покажет их для поштучного добавления. Для зависимого этапа нужен и головной.'));
    const hint=el('p',undefined,'project-compare-hint');
    hint.textContent=(Date.parse(result.sourceTime)<=Date.parse(result.targetTime)?'Файл не новее. Вручную принять изменения можно. ':'')+
      'Отметьте только нужные изменения. Они будут записаны текущей датой. Поля без отметки останутся без изменений.';
    const bar=el('div',undefined,'project-field-tools'),type=el('select'),counter=el('strong');
    for(const [value,name] of [['all','Все различия'],['status','Статусы'],['completed','Выполненные из файла'],['dates','Начало и срок'],['add','Новые этапы'],['picked','Выбранные поля']])type.append(new Option(name,value));
    type.setAttribute('aria-label','Показать различия');type.id='xdbFieldFilter';counter.id='xdbFieldCount';counter.setAttribute('aria-live','polite');bar.append(type,counter);
    const grid=el('div',undefined,'project-field-list');grid.id='xdbFieldList';
    const labels={status:'Статус',start:'Начало',deadline:'Срок',add:'Новый этап'};
    const rows=[];
    function render(){
      let shown=0,selected=0,done=p.targetDone,added=0;
      for(const {item,input,field} of rows){
        if(input.checked){
          selected++;if(field.field==='add')added++;
          if(field.field==='status'||field.field==='add'){
            if(field.after==='done')done++;
            if(field.before==='done')done--;
          }
        }
        item.hidden=!(type.value==='all'||type.value===field.field||(type.value==='completed'&&['status','add'].includes(field.field)&&field.after==='done')||(type.value==='dates'&&['start','deadline'].includes(field.field))||(type.value==='picked'&&input.checked));
        if(!item.hidden)shown++;
      }
      counter.textContent='Выбрано '+selected+' из '+rows.length+' · Видно '+shown+' · Будет выполнено '+done+(additions.length?' из '+(p.targetStages+added):'');
    }
    for(const field of p.fields){
      const item=el('label',undefined,'checkline project-field-row'),input=el('input');
      input.type='checkbox';input.dataset.fieldId=field.id;
      const title=el('span',field.seq?'№ '+field.seq+' · '+field.title:'Карточка проекта');
      const name=el('small',labels[field.field]+(field.parentSeq?' · Головной № '+field.parentSeq:'')+(field.older?' · Из ранней версии':''));
      title.append(name);
      const show=v=>field.field==='add'?(v?statuses[v]+' · '+date(field.start)+' – '+date(field.deadline):'Нет этапа'):field.field==='status'?statuses[v]:date(v);
      const before=el('span'),after=el('span');
      before.append(el('small','В системе'),document.createTextNode(show(field.before)));
      after.append(el('small','Из файла'),document.createTextNode(show(field.after)));
      if(field.field==='status'&&field.before==='done'){after.append(el('small','Снимет отметку выполнения','project-reopen-warning'))}
      input.onchange=()=>{render();changed()};item.append(input,title,before,after);grid.append(item);
      rows.push({item,input,field});
    }
    type.onchange=render;render();root.append(hint,bar,grid);
  }
  return Object.freeze({picker,destinations,review});
})();
