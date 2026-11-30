param([Parameter(Mandatory)][ValidateSet('chrome116','chrome131','firefox140')][string]$Browser)
$ErrorActionPreference='Stop'
$work=Join-Path $env:RUNNER_TEMP "startup-$Browser"
New-Item $work -ItemType Directory -Force | Out-Null
function Download($url,$file){
  curl.exe --fail --silent --show-error --location --retry 3 --max-time 150 $url -o $file
  if($LASTEXITCODE){throw "Could not download $url"}
}
if($Browser -like 'chrome*'){
 $version=if($Browser -eq 'chrome116'){'116.0.5845.96'}else{'131.0.6778.85'}
 $base="https://storage.googleapis.com/chrome-for-testing-public/$version/win64"
 foreach($name in 'chrome','chromedriver'){
  Download "$base/$name-win64.zip" "$work/$name.zip"
  Expand-Archive "$work/$name.zip" -DestinationPath $work
 }
 $binary="$work/chrome-win64/chrome.exe";$driver="$work/chromedriver-win64/chromedriver.exe"
}else{
 Download 'https://archive.mozilla.org/pub/firefox/releases/140.0esr/win64/en-US/Firefox%20Setup%20140.0esr.exe' "$work/firefox.exe"
 & 7z x -y "-o$work/firefox" "$work/firefox.exe" | Out-Null
 if($LASTEXITCODE){throw 'Could not extract Firefox ESR'}
 Download 'https://github.com/mozilla/geckodriver/releases/download/v0.36.0/geckodriver-v0.36.0-win64.zip' "$work/driver.zip"
 Expand-Archive "$work/driver.zip" -DestinationPath $work
 $binary="$work/firefox/core/firefox.exe";$driver="$work/geckodriver.exe"
}
python -m pip install --disable-pip-version-check selenium==4.29.0
if($LASTEXITCODE){throw 'WebDriver tools unavailable'}
python tests/browser-parity/vault-startup.py $Browser $binary $driver "$work/kit" "$work/startup.json"
if($LASTEXITCODE){throw 'Browser startup check failed'}
