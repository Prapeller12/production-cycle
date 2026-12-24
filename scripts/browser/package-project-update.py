"""Export only the files of the verified Windows web overlay. Never copy a running installation."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import re
from zipfile import ZipFile, ZIP_DEFLATED

FILES = json.loads(Path(__file__).with_name('project-exchange-files.json').read_text(encoding="utf-8"))
APP = 'production-cycle-server.exe'
EXPECTED = {
    APP,'frontend/services/browser-transport.js','frontend/ui/project-exchange.js', 'frontend/styles/report-print.css', 'frontend/styles/app.css', 'frontend/ui/db-exchange.js', 'BUILD.txt', 'frontend/browser-app.js', 'frontend/browser.html', 'frontend/index.html',
    'frontend/styles/user-administration.css', 'frontend/ui/app.js', 'frontend/services/backend.js'
}
def package(kit, out, commit):
    if not re.fullmatch('[a-f0-9]{40}', commit):
        raise ValueError('Specify a full Git commit')
    if set(FILES)!=EXPECTED or len(FILES)!=len(EXPECTED):
        raise ValueError('Unexpected update file list')
    with ZipFile(kit) as source:
        for name in FILES:
            if source.namelist().count(name)!=1:
                raise ValueError('Missing or duplicated file '+name)
        body={name:source.read(name) for name in FILES}
    if ('Browser source '+commit) not in body['BUILD.txt'].decode('utf-8-sig').splitlines():
        raise ValueError('This package does not match the reviewed commit')
    if not body[APP].startswith(b'MZ') or not all(body.values()):
        raise ValueError('Invalid binary or empty file')
    for marker in (b'sessionTimeoutNotice', b'pinLimitNotice', b'projectVersionNotice', b'testEditionNotice'):
        if any(marker not in body[n] for n in ('frontend/browser-app.js','frontend/browser.html')):
            raise ValueError('Stale browser assets')
    for name in ('frontend/browser-app.js','frontend/browser.html','frontend/index.html','frontend/ui/app.js'):
        if b'showDoneStages' not in body[name]:
            raise ValueError('Missing completion filter in '+name)
    if not all(marker in body['frontend/ui/db-exchange.js'] for marker in (b'confirmedDone',b'compareIfStale')):
        raise ValueError('Missing review controls')
    for item in ('frontend/browser-app.js','frontend/ui/db-exchange.js'):
        if b'exchange_single_commit' not in body[item] or b'xdbProjectReceipt' not in body[item]:
            raise ValueError('Missing individual project exchange')
    for mark in (b'xdbTargets',b'xdbChangeTarget',b'targetProjectId',b'xdbOpenSaved',b'xdbCreateAfterDeletion',b'createAfterDeletion',b'xdbRecovery'):
        if mark not in body['frontend/browser-app.js']:
            raise ValueError('Missing destination choice')
    if b'xdbSingleImport' not in body['frontend/browser.html']:
        raise ValueError('Missing import control')
    out.mkdir(exist_ok=True,parents=True)
    name=out/'ProductionCycle_Recovery_Server_Update_2026-12-24_x64.zip'
    with ZipFile(name,'x',compression=ZIP_DEFLATED,compresslevel=9) as target:
        for rel,data in body.items():
            target.writestr(rel,data)
    with ZipFile(name) as check:
        if check.testzip() or check.namelist()!=FILES or any(check.read(n)!=body[n] for n in FILES):
            raise ValueError('ZIP round trip failed')
    digest=sha256(name.read_bytes()).hexdigest()
    (out/'SHA256SUMS.txt').write_text(''.join(f'{sha256(data).hexdigest()}  {n}\n' for n,data in body.items()),encoding='ascii')
    print(json.dumps({'package':name.name,'bytes':name.stat().st_size,'sha256':digest,'exeSha256':sha256(body[APP]).hexdigest(),'files':FILES},indent=2))

if __name__=='__main__':
    args=argparse.ArgumentParser(description=__doc__)
    args.add_argument('kit',type=Path)
    args.add_argument('out',type=Path)
    args.add_argument('commit')
    package(**vars(args.parse_args()))
