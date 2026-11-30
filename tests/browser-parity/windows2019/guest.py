"""Runs after interactive logon inside the disposable Windows guest."""
import base64
import hashlib
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import time
import traceback
import winreg
from datetime import datetime, timezone
from pathlib import Path
from urllib.request import ProxyHandler, Request, build_opener
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parent
RELEASE = ROOT / 'release.zip'
SCRIPTS = ROOT / 'scripts/browser/auto-start'
TESTS = ROOT / 'tests/browser-parity'
POWERSHELL = Path(os.environ['SystemRoot']) / 'System32/WindowsPowerShell/v1.0/powershell.exe'
checks = []
report = {'status': 'running', 'checks': checks}
direct = build_opener(ProxyHandler({}))


def emit(event, value):
    entry = {'event': event, 'value': value}
    data = json.dumps(entry, ensure_ascii=True).encode('ascii')
    try:
        with open(r'\\.\COM2', 'wb', buffering=0) as port:
            port.write(b'CYCLEQA ' + base64.b64encode(data) + b'\r\n')
    except OSError:
        pass
    try:
        req = Request('http://10.0.2.2:18475/receipt', data=data, method='POST')
        with direct.open(req, timeout=3):
            pass
    except OSError:
        pass


def execute(args, cwd=ROOT, timeout=90):
    result = subprocess.run(args, cwd=cwd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, encoding='utf-8', errors='replace', timeout=timeout)
    if result.returncode:
        raise RuntimeError(f'{Path(args[0]).name} returned {result.returncode}: {result.stdout[-2500:]}')
    return result.stdout.strip()


def run_tests(script, *args):
    proc = subprocess.Popen([sys.executable, '-X', 'utf8', '-u', str(TESTS / script), *map(str, args)],
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, encoding='utf-8', errors='replace')
    tail = []
    for line in proc.stdout:
        line = line.strip()
        tail.append(line)
        tail = tail[-12:]
        if line.startswith('PASS:'):
            checks.append(line.removeprefix('PASS: ').strip())
            emit('check', checks[-1])
    if proc.wait():
        raise RuntimeError(f'{script}: ' + '\n'.join(tail)[-3500:])


def power(command):
    return execute([str(POWERSHELL), '-NoProfile', '-NonInteractive', '-Command', command])


def windows():
    with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, r'SOFTWARE\Microsoft\Windows NT\CurrentVersion') as key:
        vals = {n: winreg.QueryValueEx(key, n)[0] for n in ('ProductName','EditionID','InstallationType','UBR')}
    version = sys.getwindowsversion()
    vals.update(build=version.build, productType=version.product_type, architecture=platform.machine(),
                powershell=power('$PSVersionTable.PSVersion.ToString()'))
    assert 'Server 2019' in vals['ProductName'] and vals['InstallationType'] == 'Server', vals
    assert vals['build'] == 17763 and vals['productType'] == 3 and vals['powershell'].startswith('5.1.'), vals
    return vals


def browser():
    kit = ROOT / 'browser-kit'
    with ZipFile(RELEASE) as pack:
        pack.extractall(kit)
    for script in SCRIPTS.iterdir():
        shutil.copyfile(script, kit / script.name)
    cmd = ['cmd.exe', '/d', '/c', 'START-SERVER.cmd', '-NoBrowser']
    exe = str(kit / 'production-cycle-server.exe')
    try:
        # The real virtual NIC is selected by the launcher with a single adapter.
        execute(cmd, cwd=kit)
        cfg = json.loads((kit / 'config/server.json').read_text(encoding='utf-8-sig'))
        assert cfg['tls'] and cfg['listen'].endswith(':8443'), cfg['listen']
        execute(['certutil.exe', '-user', '-f', '-addstore', 'Root', str(kit / 'server.cer')])
        execute([exe, '--stop'], cwd=kit)
        os.environ['CYCLE_VAULT_TEST_URL'] = 'https://localhost:8443/'
        receipt = ROOT / 'browser-result.json'
        run_tests('vault-startup.py', 'chrome131', ROOT/'chrome-win64/chrome.exe',
                  ROOT/'chromedriver-win64/chromedriver.exe', kit, receipt)
        result = json.loads(receipt.read_text())
        assert all(result[key] for key in ('create','wrongPhraseRejected','reopened','profilePreserved'))
        assert result['reloads'] == 2 and result['version'].startswith('131.')
        return result
    finally:
        subprocess.run([exe, '--stop'], cwd=kit, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                       timeout=40)


try:
    report['windows'] = windows()
    emit('windows', report['windows'])
    report['sha256'] = {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in
                        (RELEASE, SCRIPTS/'START-SERVER.cmd', SCRIPTS/'Start-ProductionCycle.ps1')}
    assert report['sha256']['release.zip'] == 'c5db398603c40a6401ef2b7417e1f1b8a202ed468761546ee591dd0356bcf7ad'
    assert report['sha256']['START-SERVER.cmd'] == '3b9f0b6d4792b94ae2fd34499527e50a281d8eba07c36a614552eaf1c464eefc'
    assert report['sha256']['Start-ProductionCycle.ps1'] == '23aebbd45cde4876dfa44d1d7d69d24aa4991fdf47d664e66b869d7e61c1d9ca'
    run_tests('auto-start.py', RELEASE)
    assert len(checks) == 6, checks
    emit('phase', 'Starting an actual Chrome session over HTTPS')
    report['browser'] = browser()
    report['status'] = 'passed'
except Exception:
    report['status'] = 'failed'
    report['error'] = traceback.format_exc()[-4500:]
finally:
    report['timeUtc'] = datetime.now(timezone.utc).isoformat()
    (ROOT / 'receipt.json').write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding='utf-8')
    emit('receipt', report)
sys.exit(0 if report['status'] == 'passed' else 1)
