'use strict';
const retry=document.querySelector('#reload');
if(retry)retry.onclick=()=>location.reload();
const form=document.querySelector('form'),input=document.querySelector('#phrase');
if(input){
  input.focus();
  form.onsubmit=async event=>{
    event.preventDefault();
    const button=form.querySelector('button'),message=form.querySelector('output');
    button.disabled=true;message.textContent='Открывается хранилище…';
    try {
      const response=await fetch('/api/vault',{method:'POST',credentials:'same-origin',headers:{'Content-Type':'application/json','X-Production-Request':'1'},body:JSON.stringify({phrase:input.value,confirm:document.querySelector('#confirm')?.value})});
      const result=await response.json();
      if(!response.ok||!result.ok)throw Error(result.error||'Не удалось открыть хранилище.');
      form.reset();location.replace('/');
    }catch(error){message.textContent=error.message;button.disabled=false;input.select()}
  };
}
