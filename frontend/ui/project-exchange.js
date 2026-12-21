'use strict';
// Render only data returned by the host. The user selects a source record, never
// an arbitrary target, and the client cannot supply replacement field values.
window.ProjectExchangeView=(()=>{
  const el=(tag,text,cls)=>{const e=document.createElement(tag);if(text!==undefined)e.textContent=text;if(cls)e.className=cls;return e};
  const time=v=>v?new Date(v).toLocaleString('ru-RU'):'—';
  const date=v=>v?v.split('-').reverse().join('.'):'—';
  const statuses={new:'Не начато',work:'В работе',done:'Выполнено',hold:'Приостановлено'};
  function picker(root,list,onchange,compare){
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
  }
  function review(root,result,changed){
    const p=result.singleProject;
    const head=el('section',undefined,'project-compare-head');
    head.append(el('strong','№ '+p.order+' · '+p.name),
      el('p','В файле '+p.stages+' эт. · Выполнено '+result.summary.sourceDone+' · '+time(result.sourceTime)));
    if(!p.manual){
      head.append(el('p','Будет создан один новый проект. Проверьте название и номер заказа.'));
      if(p.notes)head.append(el('p','Подписанных примечаний — '+p.notes));
    }else{
      head.append(el('p','В системе № '+p.targetOrder+' · '+p.targetName+' · ID '+p.target+' · '+time(result.targetTime)));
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
    if(p.fields.some(f=>f.field==='status'&&f.after==='done')){
      head.append(el('p','При переносе статуса «Выполнено» сохраняется подписанная история этого проекта.'));
    }
    if(p.blocked.length){
      const issues=el('details');issues.append(el('summary','Не удалось сопоставить этапы ('+p.blocked.length+')'));
      for(const row of p.blocked)issues.append(el('p',row));root.append(issues);
    }
    if(!p.fields.length){root.append(el('p','Доступных различий в статусах и сроках нет.'));return}
    const hint=el('p',undefined,'project-compare-hint');
    hint.textContent=(Date.parse(result.sourceTime)<=Date.parse(result.targetTime)?'Проект в файле не новее. ':'')+
      'Отметьте только нужные изменения. Они будут записаны текущей датой. Поля без отметки останутся без изменений.';
    const bar=el('div',undefined,'project-field-tools'),type=el('select'),counter=el('strong');
    for(const [value,name] of [['all','Все различия'],['status','Статусы'],['dates','Начало и срок'],['add','Новые этапы'],['picked','Выбранные поля']])type.append(new Option(name,value));
    type.setAttribute('aria-label','Показать различия');type.id='xdbFieldFilter';counter.id='xdbFieldCount';counter.setAttribute('aria-live','polite');bar.append(type,counter);
    const grid=el('div',undefined,'project-field-list');grid.id='xdbFieldList';
    const labels={status:'Статус',start:'Начало',deadline:'Срок',add:'Новый этап'};
    const rows=[];
    function render(){
      let shown=0,selected=0;
      for(const [item,input,field] of rows){
        if(input.checked)selected++;
        item.hidden=!(type.value==='all'||type.value===field||(type.value==='dates'&&['start','deadline'].includes(field))||(type.value==='picked'&&input.checked));
        if(!item.hidden)shown++;
      }
      counter.textContent='Выбрано '+selected+' из '+rows.length+' · Видно '+shown;
    }
    for(const field of p.fields){
      const item=el('label',undefined,'checkline project-field-row'),input=el('input');
      input.type='checkbox';input.dataset.fieldId=field.id;
      const title=el('span',field.seq?'№ '+field.seq+' · '+field.title:'Карточка проекта');
      const name=el('small',labels[field.field]+(field.older?' · Файл не новее':''));
      title.append(name);
      const show=v=>field.field==='add'?(v?statuses[v]+' · '+date(field.start)+' – '+date(field.deadline):'Нет этапа'):field.field==='status'?statuses[v]:date(v);
      const before=el('span'),after=el('span');
      before.append(el('small','В системе'),document.createTextNode(show(field.before)));
      after.append(el('small','Из файла'),document.createTextNode(show(field.after)));
      if(field.field==='status'&&field.before==='done'){after.append(el('small','Снимет отметку выполнения','project-reopen-warning'))}
      input.onchange=()=>{render();changed()};item.append(input,title,before,after);grid.append(item);
      rows.push([item,input,field.field]);
    }
    type.onchange=render;render();root.append(hint,bar,grid);
  }
  return Object.freeze({picker,review});
})();
