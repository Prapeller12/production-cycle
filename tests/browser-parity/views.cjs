'use strict';
const fs = require('node:fs'), path = require('node:path'), assert = require('node:assert/strict');
const { screens } = require('./layout.cjs');
const fields = {
  registry: ['#workspaceTitle', '#newBtn', '#projectName', '#orderNo'],
  deadlines: ['.deadlines-panel .title', '#deadlineSearch', '#refreshDeadlinesBtn'],
  gantt: ['.gantt-panel .title', '#ganttScale', '#printGanttA4Btn', '#printGanttA3Btn'],
  statistics: ['.statistics-context', '#statisticsBackBtn']
};
async function compareViews(page, engine, output) {
  const reference = engine === 'native' ? null : JSON.parse(fs.readFileSync(path.join(output,'native-views.json'),'utf8'));
  const records = {};
  for (const [width,height] of screens) {
    if (typeof page.setViewportSize === 'function') await page.setViewportSize({width,height});
    else await page.setViewport({width,height,deviceScaleFactor:1});
    for (const [view,selectors] of Object.entries(fields)) {
      await page.evaluate(name=>document.getElementById(name+'Tab').click(), view);
      await page.waitForFunction(()=>document.querySelector('.tab[aria-selected="true"]')?.getAttribute('aria-controls') === document.querySelector('.workspace-view.active')?.id);
      if (view === 'statistics') await page.waitForFunction(()=>document.querySelector('#statisticsMount')?.innerText.includes('Портфель') || document.querySelector('#statisticsMount [data-widget],#statisticsMount .dashboard,#statisticsMount .dashboard-grid,#statisticsMount .panel'));
      const info=await page.evaluate(async ({view,selectors})=>{
        await document.fonts.ready;
        await new Promise(resolve=>{const fallback=setTimeout(resolve,180);requestAnimationFrame(()=>requestAnimationFrame(()=>{clearTimeout(fallback);resolve()}))});
        window.scrollTo(0,0);
        const pane=document.getElementById(view+'View'),left=pane.getBoundingClientRect().left;
        const controls=selectors.map(selector=>{
          const el=document.querySelector(selector),rect=el.getBoundingClientRect(),style=getComputedStyle(el);
          return {selector,x:Math.round(rect.left-left),width:Math.round(rect.width),height:Math.round(rect.height),fontSize:style.fontSize,color:style.color};
        });
        return {active:pane.getAttribute('aria-hidden'),width:innerWidth,overflow:document.documentElement.scrollWidth,controls,error:pane.innerText.includes('Не удалось загрузить статистику')};
      },{view,selectors});
      const key=view+'-'+width;
      assert.equal(info.active,'false',key);assert.equal(info.error,false,key);
      assert.ok(info.overflow<=width+2,engine+' '+key+' document overflow '+info.overflow);
      for (const [index,control] of info.controls.entries()) {
        assert.ok(control.width>0 && control.height>0 && control.x>=-1,JSON.stringify(control));
        if(reference){
          const expected=reference[key].controls[index];
          assert.equal(control.fontSize,expected.fontSize,key+' '+control.selector);
          assert.equal(control.color,expected.color,key+' '+control.selector);
          assert.ok(Math.abs(control.width-expected.width)<=18,key+' '+JSON.stringify({control,expected}));
        }
      }
      records[key]=info;
      if(width===1366) await page.screenshot({path:path.join(output,engine+'-'+view+'.png')});
    }
  }
  await page.evaluate(()=>document.getElementById('registryTab').click());
  fs.writeFileSync(path.join(output,engine+'-views.json'),JSON.stringify(records,null,2));
  return Object.keys(fields);
}
module.exports={compareViews};
