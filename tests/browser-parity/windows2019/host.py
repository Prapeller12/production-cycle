"""Stage a real Microsoft evaluation guest and collect its bounded test receipt."""
import base64
import concurrent.futures
import hashlib
import json
import os
import secrets
import shutil
import socket
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from zipfile import ZipFile

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
WORK = Path(os.environ['CYCLE_VM_WORK'])
PROOF = Path(os.environ['RUNNER_TEMP']) / 'windows2019-proof'
ISO = WORK / 'server-2019.iso'
CD = WORK / 'payload'
MICROSOFT = 'https://go.microsoft.com/fwlink/p/?LinkID=2195167&clcid=0x409&country=US&culture=en-us'
CHROME = 'https://storage.googleapis.com/chrome-for-testing-public/131.0.6778.204/win64/'
PYTHON = 'https://www.python.org/ftp/python/3.12.8/python-3.12.8-embed-amd64.zip'
RELEASE_SHA = 'c5db398603c40a6401ef2b7417e1f1b8a202ed468761546ee591dd0356bcf7ad'


def call(*cmd, **kwargs):
    return subprocess.run([str(arg) for arg in cmd], check=True, **kwargs)


def download(url, name):
    dest = WORK / name
    call('curl', '--fail', '--silent', '--show-error', '--location', '--proto', '=https',
         '--retry', '4', '--retry-all-errors', '--output', dest, url)
    print(f'{name}: {dest.stat().st_size} bytes', flush=True)
    return dest


def prepare():
    CD.mkdir()
    PROOF.mkdir(exist_ok=True)
    media = [(MICROSOFT, ISO.name), (PYTHON, 'python.zip'), (CHROME+'chrome-win64.zip','chrome.zip'),
             (CHROME+'chromedriver-win64.zip','driver.zip')]
    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        list(pool.map(lambda m: download(*m), media))
    if ISO.stat().st_size < 4_000_000_000:
        raise RuntimeError('Microsoft install medium is incomplete')
    mount = WORK / 'media-info'
    mount.mkdir()
    call('sudo','mount','-o','loop,ro',ISO,mount)
    try:
        info = call('wimlib-imagex','info',mount/'sources/install.wim','2',capture_output=True,text=True).stdout
        print(info)
        if 'Server 2019' not in info or 'Desktop Experience' not in info:
            raise RuntimeError('Unexpected Windows edition at image index 2')
        (PROOF/'microsoft-media.txt').write_text(info)
    finally:
        call('sudo','umount',mount)
    for archive, target in [('python.zip',CD/'python'),('chrome.zip',CD),('driver.zip',CD)]:
        with ZipFile(WORK/archive) as pack:
            pack.extractall(target)
    pth = CD/'python/python312._pth'
    with pth.open('a',encoding='ascii') as stream:
        stream.write('\nLib/site-packages\n')
    # Cross-platform pip resolves OS markers on Linux. Trio needs CFFI in the guest.
    call(sys.executable,'-m','pip','install','--disable-pip-version-check','--only-binary=:all:',
         '--platform','win_amd64','--python-version','3.12','--implementation','cp',
         '--target',CD/'python/Lib/site-packages','selenium==4.27.1','cffi>=1.14')
    release, = (Path(os.environ['RUNNER_TEMP'])/'verified-browser').rglob('*.zip')
    if os.environ.get('CYCLE_QA_CURRENT'):
        with ZipFile(release) as pack:
            assert ('Browser source '+os.environ['GITHUB_SHA']) in pack.read('BUILD.txt').decode()
        shutil.copyfile(Path(os.environ['RUNNER_TEMP'])/'fixture/desktop.db', CD/'desktop.db')
        (CD/'current-release.sha256').write_text(hashlib.sha256(release.read_bytes()).hexdigest())
    else:
        assert hashlib.sha256(release.read_bytes()).hexdigest() == RELEASE_SHA
    shutil.copyfile(release,CD/'release.zip')
    shutil.copytree(REPO/'scripts/browser/auto-start',CD/'scripts/browser/auto-start')
    for name in ('auto-start.py','vault-startup.py'):
        target=CD/'tests/browser-parity'/name
        target.parent.mkdir(parents=True,exist_ok=True)
        shutil.copyfile(HERE.parent/name,target)
    shutil.copyfile(HERE/'guest.py',CD/'guest.py')
    (CD/'cycle-test.cmd').write_bytes((HERE/'cycle-test.cmd').read_text().replace('\n','\r\n').encode('ascii'))
    secret='Qw!9'+secrets.token_hex(18)
    answer=(HERE/'answer.xml').read_text().replace('__TEMP_PASSWORD__',secret)
    (CD/'Autounattend.xml').write_text(answer)
    floppy=WORK/'answer.img'
    with floppy.open('wb') as fp: fp.truncate(1440*1024)
    call('mkfs.fat','-F','12',floppy)
    call('mcopy','-i',floppy,CD/'Autounattend.xml','::Autounattend.xml')
    call('genisoimage','-quiet','-J','-joliet-long','-r','-iso-level','3','-V','CYCLEQA',
         '-o',WORK/'payload.iso',CD)
    call('qemu-img','create','-f','qcow2',WORK/'windows.qcow2','48G')
    print('Disk available for Windows:',shutil.disk_usage(WORK).free,flush=True)


def monitor(command):
    with socket.socket(socket.AF_UNIX,socket.SOCK_STREAM) as sock:
        sock.settimeout(2)
        sock.connect(str(WORK/'monitor.sock'))
        sock.recv(4096)
        sock.sendall((command+'\n').encode('ascii'))
        time.sleep(.15)
        sock.recv(16384)


def display_status():
    try:
        ppm = WORK/'screen.ppm'
        monitor('screendump '+str(ppm))
        ocr = subprocess.run(['tesseract',str(ppm),'stdout'],capture_output=True,text=True,timeout=10)
        brief = ' '.join(ocr.stdout.split())[:550]
        print('Guest display:', brief or '(graphical boot screen)', flush=True)
    except (OSError, subprocess.SubprocessError):
        pass


def boot():
    PROOF.mkdir(exist_ok=True)
    seen=set()
    lock=threading.Lock()
    done=threading.Event()
    receipt={}
    last_event=[None]

    def receive(data):
        entry=json.loads(data)
        key=entry['event']
        if key not in ('windows','phase','check','receipt'): return
        with lock:
            line=json.dumps(entry,ensure_ascii=False)
            if line in seen: return
            seen.add(line)
            last_event[0]=time.monotonic()
            print('WINDOWS',line,flush=True)
            with (PROOF/'events.jsonl').open('a',encoding='utf-8') as output:
                output.write(line+'\n')
            if key=='receipt':
                receipt.update(entry['value'])
                (PROOF/'receipt.json').write_text(json.dumps(receipt,ensure_ascii=False,indent=2))
                done.set()

    class Handler(BaseHTTPRequestHandler):
        def do_POST(self):
            length=int(self.headers.get('Content-Length','0'))
            if self.path!='/receipt' or not 0 < length <= 32768:
                self.send_error(400)
                return
            try:
                receive(self.rfile.read(length))
            except (ValueError, KeyError, TypeError):
                self.send_error(400)
                return
            self.send_response(204)
            self.end_headers()

        def log_message(self,*args):
            pass

    api=ThreadingHTTPServer(('127.0.0.1',18475),Handler)
    threading.Thread(target=api.serve_forever,daemon=True).start()
    kvm=os.access('/dev/kvm',os.R_OK|os.W_OK)
    accel,cpu=('kvm','host') if kvm else ('tcg,thread=multi','max')
    print('Virtual CPU acceleration:',accel,flush=True)
    log=WORK/'com2.log'
    log.touch()
    qemu=subprocess.Popen([
        'qemu-system-x86_64','-machine','pc','-accel',accel,'-cpu',cpu,'-smp','2','-m','4608',
        '-boot','order=c,once=d,menu=off',
        '-drive',f'file={WORK}/windows.qcow2,format=qcow2,if=ide,index=0',
        '-drive',f'file={ISO},media=cdrom,if=ide,index=2,readonly=on',
        '-drive',f'file={WORK}/payload.iso,media=cdrom,if=ide,index=3,readonly=on',
        '-drive',f'file={WORK}/answer.img,format=raw,if=floppy,readonly=on',
        '-netdev','user,id=qa','-device','e1000,netdev=qa',
        '-display','none','-serial','null','-serial',f'file:{log}',
        '-monitor',f'unix:{WORK}/monitor.sock,server=on,wait=off'])
    start=time.monotonic()
    try:
        with log.open('rb') as serial:
            early_keys=0
            next_status=30
            while time.monotonic()-start < 48*60:
                elapsed=time.monotonic()-start
                if early_keys<3 and elapsed>2+early_keys*2:
                    try: monitor('sendkey spc')
                    except OSError: pass
                    early_keys+=1
                for raw in serial.readlines():
                    if raw.startswith(b'CYCLEQA '):
                        try: receive(base64.b64decode(raw[8:].strip(),validate=True))
                        except (ValueError,KeyError,TypeError): pass
                    elif raw.strip():
                        print('Guest serial:',raw[:110],flush=True)
                if done.is_set(): break
                if last_event[0] is not None and time.monotonic()-last_event[0]>11*60:
                    display_status()
                    raise RuntimeError('The guest stopped reporting progress for eleven minutes')
                if qemu.poll() is not None:
                    raise RuntimeError(f'Guest stopped before completing the tests (QEMU {qemu.returncode})')
                if elapsed>=next_status:
                    print(f'Stand elapsed {elapsed:.0f}s, disk free {shutil.disk_usage(WORK).free//2**30} GiB',flush=True)
                    display_status()
                    next_status+=90
                time.sleep(1)
            if not done.is_set():
                display_status()
                raise RuntimeError('No completed guest receipt before deadline')
            if receipt.get('status')!='passed':
                raise RuntimeError('A Windows guest check failed; see receipt.json')
            print('Verified Windows guest, released binaries and live browser:',receipt['windows'],receipt['browser'],flush=True)
    finally:
        qemu.terminate()
        try: qemu.wait(timeout=10)
        except subprocess.TimeoutExpired:
            qemu.kill()
            qemu.wait()
        api.shutdown()
        api.server_close()


if __name__=='__main__':
    {'prepare':prepare,'boot':boot}[sys.argv[1]]()
