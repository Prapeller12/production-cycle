"""Exercise the add-on on a disposable Windows machine using the released binary."""
import hashlib
import http.cookiejar
import json
import os
import secrets
import shutil
import socket
import ssl
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from urllib.parse import urlparse
from urllib.request import build_opener, HTTPCookieProcessor, HTTPSHandler, Request
from zipfile import ZipFile

archive = Path(sys.argv[1]).resolve()
source = Path(__file__).resolve().parents[2] / 'scripts/browser/auto-start'
assert hashlib.sha256(archive.read_bytes()).hexdigest() == 'c5db398603c40a6401ef2b7417e1f1b8a202ed468761546ee591dd0356bcf7ad'
powershell = str(Path(os.environ['SystemRoot']) / 'System32/WindowsPowerShell/v1.0/powershell.exe')

def fresh(parent, name):
    folder = parent / name
    with ZipFile(archive) as pack:
        pack.extractall(folder)
    for item in ['Start-ProductionCycle.ps1', 'START-SERVER.cmd']:
        shutil.copyfile(source / item, folder / item)
    return folder

def run(folder, args=(), entry='cmd', text='', success=True):
    if entry == 'output':
        cmd = [powershell, '-NoProfile', '-Command', args]
    elif entry == 'ps1':
        cmd = [powershell, '-NoProfile', '-File', str(folder / 'Start-ProductionCycle.ps1'), '-NoBrowser', *args]
    elif entry == 'click':
        cmd = ['cmd.exe', '/d', '/c', 'START-SERVER.cmd']
    else:
        cmd = ['cmd.exe', '/d', '/c', 'START-SERVER.cmd', '-NoBrowser', *args]
    # A detached server must never extend a pipe's lifetime in the test harness.
    with tempfile.TemporaryFile() as out:
        result = subprocess.run(cmd, cwd=folder, input=text.encode('ascii'), stdout=out, stderr=subprocess.STDOUT, timeout=75)
        out.seek(0)
        report = out.read().decode('utf-8', errors='replace')
    if (result.returncode == 0) != success:
        raise RuntimeError(f'Unexpected exit {result.returncode} for {entry}: {report}')
    return report

def native(folder, option, ok=True):
    r = subprocess.run([str(folder/'production-cycle-server.exe'),option],cwd=folder,capture_output=True,timeout=45)
    if ok and r.returncode: raise RuntimeError(r.stderr.decode('utf-8',errors='replace'))
    return r.returncode

def config(folder):
    return json.loads((folder/'config/server.json').read_text(encoding='utf-8-sig'))

def stamp(folder):
    c = config(folder)
    return {f:(folder/f).read_bytes() for f in ['config/server.json',c['certificate'],c['privateKey'],'server.cer']}

def pid(folder):
    return json.loads((folder/config(folder)['dataDirectory']/'running.json').read_text())['pid']

def local_client(folder):
    p=urlparse(config(folder)['publicUrl']).port or 443
    cert=ssl.DER_cert_to_PEM_cert((folder/'server.cer').read_bytes())
    ctx=ssl.create_default_context(cadata=cert)
    # rcgen issues a self-signed TLS endpoint; this exact DER is the only trust anchor.
    if hasattr(ssl,'VERIFY_X509_STRICT'): ctx.verify_flags &= ~ssl.VERIFY_X509_STRICT
    opener=build_opener(HTTPCookieProcessor(http.cookiejar.CookieJar()),HTTPSHandler(context=ctx))
    def post(route, payload):
        req=Request(f'https://localhost:{p}'+route,data=json.dumps(payload).encode(),headers={'Content-Type':'application/json','X-Production-Request':'1'})
        with opener.open(req,timeout=25) as response: answer=json.load(response)
        assert answer['ok'],route
        return answer.get('result')
    return post

def free_port():
    with socket.socket() as s:
        s.bind(('127.0.0.1',0))
        return str(s.getsockname()[1])

with tempfile.TemporaryDirectory(prefix='Production cycle scenario ') as tmp:
    base=Path(tmp)
    kit=fresh(base,'Проверка отдела [А]')
    port='8443'
    phrase=secrets.token_urlsafe(26)
    try:
        report=run(kit, entry='click',text='1\r\n\r\n')
        assert 'WARNING:' not in report and 'ПРЕДУПРЕЖДЕНИЕ:' not in report, 'Default browser request failed'
        assert native(kit,'--check')==0 and config(kit)['tls'] and config(kit)['listen']==f'0.0.0.0:{port}'
        print('PASS: double-click entry, real adapter selection, new HTTPS configuration, native instance health',flush=True)
        material=stamp(kit);old_pid=pid(kit)
        client=local_client(kit)
        client('/api/vault',{'phrase':phrase,'confirm':phrase})
        client('/api/invoke',{'command':'network_login','args':{'userId':None,'pin':''}})
        client('/api/invoke',{'command':'audit_create_user','args':{'input':{'displayName':'Проверка запуска','role':'admin','pin':'823167'}}})
        run(kit,entry='ps1')
        assert old_pid==pid(kit) and material==stamp(kit)
        run(kit,['-Port',str(int(port)-1)],success=False)
        assert old_pid==pid(kit) and material==stamp(kit)
        native(kit,'--stop')
        db=kit/config(kit)['dataDirectory']/'production-cycle.db'
        assert db.exists()
        saved=hashlib.sha256(db.read_bytes()).digest()
        run(kit)
        assert material==stamp(kit) and saved==hashlib.sha256(db.read_bytes()).digest()
        client=local_client(kit)
        client('/api/vault',{'phrase':phrase})
        users=client('/api/invoke',{'command':'audit_list_users','args':{}})
        assert any(u['displayName']=='Проверка запуска' for u in users)
        print('PASS: same PID on repeat, saved HTTPS settings and keys, reopened encrypted DB and original profile',flush=True)
        before=set(run(kit,entry='output',args="(Get-NetFirewallRule -PolicyStore PersistentStore).Name").splitlines())
        run(kit,['-OpenFirewall'])
        run(kit,['-OpenFirewall'])
        after=set(run(kit,entry='output',args="(Get-NetFirewallRule -PolicyStore PersistentStore).Name").splitlines())
        names=[n for n in after-before if n.startswith('ProductionCycle-Office-')]
        assert len(names)==1,names
        rule=names[0]
        scope=json.loads(run(kit,entry='output',args=(
            f"$r=Get-NetFirewallRule -Name '{rule}'; "
            "[pscustomobject]@{scope=@(($r | Get-NetFirewallAddressFilter).RemoteAddress);"
            "port=($r | Get-NetFirewallPortFilter).LocalPort;profile=$r.Profile.ToString();"
            "path=($r | Get-NetFirewallApplicationFilter).Program} | ConvertTo-Json -Compress")).strip())
        assert scope['scope']==['LocalSubnet'] and scope['port']==port
        assert 'Private' in scope['profile'] and 'Domain' in scope['profile'] and 'Public' not in scope['profile']
        assert scope['path'].lower().endswith('production-cycle-server.exe')
        run(kit,entry='output',args=f"Remove-NetFirewallRule -Name '{rule}'")
        print('PASS: opt-in firewall rule has a local-subnet, program, port and private/domain scope; repeat is idempotent',flush=True)
    finally:
        native(kit,'--stop',ok=False)

    other=fresh(base,'Port and settings')
    cfgfile=other/'config/server.json'; original=cfgfile.read_bytes()
    with socket.socket() as busy:
        busy.bind(('127.0.0.1',0));busy.listen(1)
        run(other,['-Address','office-server','-Port',str(busy.getsockname()[1])],success=False)
    assert cfgfile.read_bytes()==original and not (other/'server.cer').exists()
    (other/'tls').write_text('deliberately not a directory')
    run(other,['-Address','office-server','-Port',free_port()],success=False)
    assert cfgfile.read_bytes()==original
    print('PASS: foreign port and unsuccessful TLS initialization kept original configuration',flush=True)

    multi=fresh(base,'Multiple networks')
    try:
        alias="function Get-NetIPInterface { [pscustomobject]@{InterfaceIndex=4} }; "
        values="function Get-NetIPAddress { foreach($n in 1,2) { [pscustomobject]@{InterfaceIndex=4;IPAddress=('192.0.2.'+$n);InterfaceAlias=('LAN'+$n);SkipAsSource=$false} } }; "
        initial_bytes=(multi/'config/server.json').read_bytes()
        run(multi,entry='output',args=alias+values+"& .\\Start-ProductionCycle.ps1 -NoBrowser; exit $LASTEXITCODE",success=False)
        assert (multi/'config/server.json').read_bytes()==initial_bytes
        only_one=values.replace('in 1,2','in 1')
        run(multi,entry='output',args=alias+only_one+f"& .\\Start-ProductionCycle.ps1 -Port {free_port()} -NoBrowser; exit $LASTEXITCODE")
        assert urlparse(config(multi)['publicUrl']).hostname=='192.0.2.1'
        native(multi,'--stop')
        multi=fresh(base,'Second interface')
        run(multi,entry='output',args=alias+values+f"& .\\Start-ProductionCycle.ps1 -Port {free_port()} -NoBrowser; exit $LASTEXITCODE",text='\n2\n')
        assert urlparse(config(multi)['publicUrl']).hostname=='192.0.2.2'
        print('PASS: one simulated NIC selected automatically, multiple NICs with EOF fail without changing config, blank input retried, second adapter selected',flush=True)
    finally: native(multi,'--stop',ok=False)

    live=fresh(base,'Existing HTTP')
    oldport=free_port();newport=free_port()
    cf=live/'config/server.json';settings=config(live)
    settings.update(listen='127.0.0.1:'+oldport,publicUrl='http://127.0.0.1:'+oldport,dataDirectory='custom-data')
    cf.write_text(json.dumps(settings),encoding='utf-8'); prior=cf.read_bytes()
    proc=subprocess.Popen([str(live/'production-cycle-server.exe'),'--serve'],cwd=live,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    try:
        for i in range(45):
            if native(live,'--check',ok=False)==0:break
            time.sleep(.15)
        assert native(live,'--check')==0
        run(live,['-Address','office-server','-Port',newport],text='\n')
        assert proc.poll() is None and cf.read_bytes()==prior and pid(live)==proc.pid
        (live/'tls').write_text('simulate an unwritable TLS directory')
        run(live,['-Address','office-server','-Port',newport],text='YES\n',success=False)
        assert cf.read_bytes()==prior and native(live,'--check')==0
        (live/'tls').unlink()
        run(live,['-Address','office-server','-Port',newport],text='YES\n')
        assert proc.wait(10)==0 and config(live)['dataDirectory']=='custom-data' and native(live,'--check')==0
        print('PASS: existing local HTTP uses consent, failed reconfiguration restarts previous HTTP server, final migration retains the custom data folder',flush=True)
    finally:
        native(live,'--stop',ok=False)
        if proc.poll() is None:proc.terminate();proc.wait(10)
