'use strict';
const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');
const pause=ms=>new Promise(resolve=>setTimeout(resolve,ms));
async function verifyEdgePrint({page,proof,projects,click,fill}){
  const project=projects.find(p=>p.name==='Стенд 1');
  await click(page,'#registryTab');await click(page,'#loadJsonBtn');
  await click(page,'[data-open-project-id="'+project.projectId+'"]');
  await page.waitForFunction(()=>document.querySelector('#projectName').value==='Стенд 1');
  await click(page,'#ganttTab');
  if(await page.$eval('#ganttHideDependentStages',i=>i.checked))await click(page,'#ganttHideDependentStages');
  await fill(page,'#ganttCompletionFilter','all');
  await page.waitForFunction(()=>document.querySelectorAll('#ganttChart .gantt-bar').length===51);
  for(const size of ['A4','A3']){
    const existing=new Set(fs.readdirSync(proof));
    await page.evaluate(()=>{window.paperReceipt=null;window.addEventListener('beforeprint',()=>{
      const table=document.querySelector('#ganttPrint table');
      window.paperReceipt={bars:table.querySelectorAll('tbody .gantt-bar').length,ticks:table.querySelectorAll('thead .gantt-tick').length};
    },{once:true})});
    // Actual trusted click, Edge's print UI and its built-in PDF destination.
    await page.click('#printGantt'+size+'Btn');
    const end=Date.now()+65000;let found;
    while(Date.now()<end && !found){
      for(const n of fs.readdirSync(proof).filter(n=>!existing.has(n)&&/\.pdf$/i.test(n))){
        const file=path.join(proof,n);
        try{if(fs.readFileSync(file).subarray(-40).includes(Buffer.from('%%EOF'))){found=file;break}}catch{}
      }
      if(!found)await pause(300);
    }
    assert.ok(found,'No PDF saved by Microsoft Edge for '+size);
    fs.renameSync(found,path.join(proof,'edge-gantt-'+size+'.pdf'));
    const receipt=await page.evaluate(()=>window.paperReceipt);
    assert.equal(receipt.bars,51);assert.ok(receipt.ticks>0);
    await page.waitForFunction(()=>!document.body.classList.contains('print-gantt'));
  }
}
module.exports={verifyEdgePrint};
