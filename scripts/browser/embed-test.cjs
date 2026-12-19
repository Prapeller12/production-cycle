'use strict';
// Run only during compilation. No installer, extraction or download at runtime.
const fs=require('node:fs'),path=require('node:path');
const {prepareAssets}=require('./prepare-assets.cjs');
const out=path.resolve(process.argv[2]);
const folder=path.join(out,'test-frontend');
fs.mkdirSync(out,{recursive:true});
fs.rmSync(folder,{recursive:true,force:true});
fs.cpSync(path.resolve(__dirname,'../../frontend'),folder,{recursive:true});
prepareAssets(folder);
const lines=['pub fn asset(name:&str) -> Option<&\'static [u8]> {','    match name {'];
function list(dir){
  for(const item of fs.readdirSync(dir,{withFileTypes:true}).sort((a,b)=>a.name.localeCompare(b.name,'en'))){
    const file=path.join(dir,item.name);
    if(item.isDirectory()){list(file);continue}
    const rel=path.relative(folder,file).split(path.sep).join('/');
    if(!item.isFile()||!/^[0-9a-z_.\/-]+$/i.test(rel))throw Error('Invalid asset name '+rel);
    if(!/\.(?:html|js|css|json|woff2?|svg|png)$/.test(rel))continue;
    lines.push('        '+JSON.stringify(rel)+' => Some(include_bytes!('+JSON.stringify('test-frontend/'+rel)+')),');
  }
}
list(folder);
lines.push('        _ => None,','    }','}');
fs.writeFileSync(path.join(out,'test_assets.rs'),lines.join('\n')+'\n');
