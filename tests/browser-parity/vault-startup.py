"""Exercise the packaged Windows host with an actual older browser and its WebDriver."""
import json, os, subprocess, sys, time
from pathlib import Path
from urllib.request import urlopen
from selenium import webdriver
from selenium.webdriver.common.by import By
from selenium.webdriver.common.keys import Keys
from selenium.webdriver.support.ui import WebDriverWait
from selenium.webdriver.support import expected_conditions as EC
from selenium.webdriver.chrome.service import Service as ChromeService
from selenium.webdriver.firefox.service import Service as FirefoxService

family, binary, driver, folder, report = sys.argv[1:]
kit = Path(folder)
url = os.environ.get('CYCLE_VAULT_TEST_URL', 'http://127.0.0.1:8080/')
exe = str(kit / 'production-cycle-server.exe')
def start():
    host = subprocess.Popen([exe, '--root', str(kit), '--serve'])
    for _ in range(100):
        if host.poll() is not None:
            raise RuntimeError('Test server stopped')
        try:
            with urlopen(url+'health',timeout=1) as res:
                if res.status == 200: return host
        except OSError: pass
        time.sleep(.15)
    host.terminate()
    raise RuntimeError('Server readiness timeout')
def stop(host):
    if host.poll() is None:
        subprocess.run([exe,'--root',str(kit),'--stop'],check=True,timeout=15)
        host.wait(timeout=15)

host=start()
browser=None
try:
    if family=='chrome131':
        options=webdriver.ChromeOptions()
        options.binary_location=binary
        options.add_argument('--headless=new')
        browser=webdriver.Chrome(service=ChromeService(driver),options=options)
    else:
        options=webdriver.FirefoxOptions()
        options.binary_location=binary
        options.add_argument('-headless')
        browser=webdriver.Firefox(service=FirefoxService(driver),options=options)
    print('BROWSER: WebDriver opened a browser session', flush=True)
    version=browser.capabilities['browserVersion']
    assert version.startswith('131.' if family=='chrome131' else '140.'), version
    wait=WebDriverWait(browser,25)
    def field(selector):
        return wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR,selector)))
    phrase='Стенд & база + 12345'
    browser.get(url)
    if os.environ.get('CYCLE_QA_CURRENT'):
        assert not browser.find_elements(By.ID,'phrase')
    else:
        assert field('form').get_attribute('method')=='post'
        field('#phrase').send_keys(phrase)
        field('#confirm').send_keys(phrase+'x',Keys.ENTER)
        assert 'совпадать' in field('output').text
        field('#phrase').send_keys(phrase)
        field('#confirm').send_keys(phrase,Keys.ENTER)
    field('#xdbFirstImport')
    for _ in range(2):
        browser.refresh()
        field('#xdbFirstImport')
    print('BROWSER: vault created and survived two page reloads', flush=True)
    field('#newAuditUserName').send_keys('Оператор стенда')
    field('#newAuditUserPin').send_keys('794125')
    field('#newAuditUserPinConfirm').send_keys('794125')
    field('#createAuditUserBtn').click()
    field('#auditUserError .notice.ok')
    print('BROWSER: profile created before restarting the EXE', flush=True)
    stop(host)
    host=start()
    browser.get(url)
    assert not browser.find_elements(By.ID,'confirm')
    if os.environ.get('CYCLE_QA_CURRENT'):
        assert not browser.find_elements(By.ID,'phrase')
    else:
        field('#phrase').send_keys('Ошибка теста 123456',Keys.ENTER)
        assert field('output').text
        assert not browser.find_elements(By.ID,'confirm')
        field('#phrase').send_keys(phrase,Keys.ENTER)
    assert 'Оператор стенда' in field('#networkLoginUser').text
    field('#networkLoginPin').send_keys('794125',Keys.ENTER)
    field('#personalPinBtn')
    print('BROWSER: the original profile opened after restarting the EXE', flush=True)
    result=dict(browser=family,version=version,create=True,reloads=2,wrongPhraseRejected=not bool(os.environ.get("CYCLE_QA_CURRENT")),automaticOpen=bool(os.environ.get("CYCLE_QA_CURRENT")),reopened=True,profilePreserved=True)
    Path(report).write_text(json.dumps(result),encoding='utf8')
    print('STARTUP PASS',json.dumps(result))
finally:
    try:
        if browser: browser.quit()
    finally:
        stop(host)
