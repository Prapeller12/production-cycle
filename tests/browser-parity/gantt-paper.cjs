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
    const locations=[proof,path.join(path.dirname(path.resolve(proof)),'downloads-edge'),path.join(require('node:os').homedir(),'Downloads'),path.join(require('node:os').homedir(),'Documents'),path.join(process.env.RUNNER_TEMP||proof,'downloads-edge')];
    const pdfs=()=>locations.filter(d=>fs.existsSync(d)).flatMap(d=>fs.readdirSync(d).filter(n=>/\.pdf$/i.test(n)).map(n=>path.resolve(d,n)));
    const existing=new Set(pdfs());
    const opened=new Promise(resolve=>page.once('popup',resolve));
    await page.click('#printGantt'+size+'Btn');
    const sheet=await opened;
    await sheet.waitForSelector('#printPaper',{visible:true});
    await sheet.bringToFront();
    const receipt=await sheet.$eval('#ganttPrint table',table=>({bars:table.querySelectorAll('tbody .gantt-bar').length,ticks:table.querySelectorAll('thead .gantt-tick').length}));
    assert.equal(receipt.bars,51);assert.ok(receipt.ticks>0);
    await sheet.evaluate(()=>document.fonts.ready.then(()=>true));
    await sheet.evaluate(()=>{
      window.paperEvents=[];
      for(const name of ['beforeprint','afterprint'])window.addEventListener(name,()=>window.paperEvents.push(name));
    });
    await sheet.click('#printPaper');
    const end=Date.now()+65000;let found;
    while(Date.now()<end && !found){
      for(const file of pdfs().filter(n=>!existing.has(n))){
        try{if(fs.readFileSync(file).subarray(-40).includes(Buffer.from('%%EOF'))){found=file;break}}catch{}
      }
      if(!found)await pause(300);
    }
    if(!found)throw Error('No PDF saved by Microsoft Edge for '+size+'; print events '+JSON.stringify(await sheet.evaluate(()=>window.paperEvents))+'; filenames '+pdfs().map(f=>path.basename(f)).join(','));

    fs.renameSync(found,path.join(proof,'edge-gantt-'+size+'.pdf'));
    const saved=fs.statSync(path.join(proof,'edge-gantt-'+size+'.pdf'));
    assert.ok(saved.size>5000);
    await sheet.close();await page.bringToFront();
    await page.waitForFunction(()=>!document.body.classList.contains('print-gantt'));
  }
}
module.exports={verifyEdgePrint};
