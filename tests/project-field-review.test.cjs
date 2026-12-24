'use strict';
const test=require('node:test');
const assert=require('node:assert/strict');
const fs=require('node:fs'),vm=require('node:vm');

test('individual project review counts only selected status changes, including filtered rows',()=>{
  const nodes=[];
  class Node {
    constructor(tag){this.tag=tag;this.dataset={};this.children=[];this.checked=false;this.value='';nodes.push(this)}
    setAttribute(){}
    append(...children){this.children.push(...children);if(this.tag==='select'&&!this.value)this.value=children[0].value}
  }
  const scope={window:{},document:{createElement:tag=>new Node(tag),createTextNode:text=>text},
    Option:class {constructor(title,value){this.value=value;this.title=title}}};
  vm.runInNewContext(fs.readFileSync(require.resolve('../frontend/ui/project-exchange.js'),'utf8'),scope);
  const fields=[['status','work','done'],['deadline','2026-06-01','2026-06-02'],['status','done','work'],['add','','done']]
    .map(([field,before,after],i)=>({id:String(i),seq:i+1,title:'Действие',field,before,after}));
  const singleProject={id:1,manual:true,target:2,targetDone:14,targetStages:41,fields,blocked:[]};
  scope.window.ProjectExchangeView.review(new Node('section'),{singleProject,summary:{sourceDone:21}},()=>{},()=>{});
  const summary=nodes.find(v=>v.id==='xdbFieldCount'),mode=nodes.find(v=>v.id==='xdbFieldFilter');
  function select(index){const box=nodes.find(n=>n.dataset.fieldId===String(index));box.checked=!box.checked;box.onchange()}
  const check=(selected,visible,done)=>assert.equal(summary.textContent,'Выбрано '+selected+' из 4 · Видно '+visible+' · Будет выполнено '+done+' из '+(41+Number(nodes.find(n=>n.dataset.fieldId==='3').checked)));
  check(0,4,14);select(0);check(1,4,15);
  mode.value='dates';mode.onchange();select(1);check(2,1,15);
  mode.value='status';mode.onchange();select(2);check(3,2,14);
  mode.value='completed';mode.onchange();check(3,2,14);
  mode.value='all';mode.onchange();select(3);check(4,4,15);
  mode.value='picked';mode.onchange();select(0);check(3,3,14);
});
