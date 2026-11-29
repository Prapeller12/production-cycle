const fs=require('node:fs'), path=require('node:path'), assert=require('node:assert/strict');
const screens=[[800,600],[1024,768],[1366,768],[1920,1080]];
const elements={dialog:'#exchangeDbModal .modal',heading:'#xdbTitle',tabs:'#exchangeDbModal .preview-tabs',phrase:'#xdbPass',pin:'#xdbPin',download:'#xdbGo',footer:'#exchangeDbModal .modal-foot'};
async function layout(page,engine,directory){
  const reference=engine==='native'?null:JSON.parse(fs.readFileSync(path.join(directory,'native-layout.json'),'utf8'));
  const fontList=s=>s.split(',').map(f=>f.trim().replace(/^["']|["']$/g,'').toLowerCase());
  const records=[];
  for(const [width,height] of screens){
    if(typeof page.setViewportSize==='function')await page.setViewportSize({width,height});
    else await page.setViewport({width,height,deviceScaleFactor:1});
    await page.evaluate(async()=>{await document.fonts.ready;await new Promise(r=>{const fallback=setTimeout(r,180);requestAnimationFrame(()=>requestAnimationFrame(()=>{clearTimeout(fallback);r()}))});});
    const result=await page.evaluate(selectors=>{
      const rect=el=>{const b=el.getBoundingClientRect();return [b.x,b.y,b.width,b.height].map(Math.round)};
      const items=Object.fromEntries(Object.entries(selectors).map(([key,selector])=>{
        const el=document.querySelector(selector),style=getComputedStyle(el);
        return [key,{rect:rect(el),font:style.fontFamily,size:style.fontSize,color:style.color,visible:el.getClientRects().length>0}];
      }));
      const loadedFont=Array.from(document.fonts).some(f=>f.family.replace(/["']/g,'')==='Golos Text'&&f.status==='loaded');
      const body=document.querySelector('#exchangeDbModal .modal-body'),style=getComputedStyle(body);
      const usable=body.clientWidth-parseFloat(style.paddingLeft)-parseFloat(style.paddingRight);
      return {usable,viewportContent:document.documentElement.clientWidth,loadedFont,width:innerWidth,height:innerHeight,body:document.documentElement.scrollWidth,items,title:document.querySelector('#xdbTitle').textContent,action:document.querySelector('#xdbGo').innerText,choices:document.querySelectorAll('#xdbExportPane input,#xdbExportPane select').length};
    },elements);
    assert.ok(result.loadedFont,engine+' bundled Golos Text webfont');assert.equal(result.width,width);assert.equal(result.height,height);assert.ok(result.body<=width+2,engine+' document overflow at '+width+': '+result.body);
    assert.equal(result.title,'Экспорт/импорт базы');assert.equal(result.action,'Скачать базу');assert.equal(result.choices,0);
    const [x,y,w,h]=result.items.dialog.rect;
    assert.ok(x>=-1&&y>=-1&&x+w<=width+1&&y+h<=height+1,engine+' dialog outside viewport '+JSON.stringify(result.items.dialog.rect));
    for(const [key,item] of Object.entries(result.items)){
      assert.ok(item.visible&&item.rect[2]>0&&item.rect[3]>0,key);
      assert.ok(item.rect[0]>=x-1 && item.rect[0]+item.rect[2]<=x+w+1,key+' outside dialog');
      if(reference){
        const baseline=reference.find(r=>r.width===width),expected=baseline.items[key];
        assert.deepEqual(fontList(item.font),fontList(expected.font),engine+' '+key+' font');assert.equal(item.size,expected.size);
        assert.equal(item.color,expected.color);
        const actual=item.rect.slice(),ref=expected.rect.slice();
        // Widths of the form rows follow the available inner width. Compare the
        // actual insets, keeping raw coordinates and scrollbar widths in evidence.
        if(['tabs','phrase','pin'].includes(key)){actual[2]-=result.usable;ref[2]-=baseline.usable}
        if(key==='footer'){actual[2]-=w;ref[2]-=baseline.items.dialog.rect[2]}
        for(let i=0;i<4;i++)assert.ok(Math.abs(actual[i]-ref[i])<=16,engine+' '+width+' '+key+' '+JSON.stringify({actual:item.rect,reference:expected.rect}));
      }
    }
    await page.screenshot({path:path.join(directory,engine+'-'+width+'.png')});
    records.push(result);
  }
  fs.writeFileSync(path.join(directory,engine+'-layout.json'),JSON.stringify(records,null,2));
}
module.exports={layout,screens};
