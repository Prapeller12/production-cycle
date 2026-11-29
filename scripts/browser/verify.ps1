param([ValidateSet('prepare','desktop','tls','edge','chrome','firefox','yandex','roundtrip','pdf','start-timer','check-timer')][string]$Phase='prepare')
$ErrorActionPreference='Stop'
$work=Join-Path $env:RUNNER_TEMP 'production-cycle-browser-tests'
$evidence=Join-Path $env:GITHUB_WORKSPACE 'dist/browser-evidence'
$zip=Join-Path $env:GITHUB_WORKSPACE 'dist/browser/ProductionCycle_Browser_Windows_x64.zip'
$kit=Join-Path $work 'unpacked'
$native=Join-Path $work 'native'
if($Phase -eq 'prepare'){
  New-Item -ItemType Directory -Path $work,$evidence -Force|Out-Null
  npm ci --ignore-scripts --no-audit --no-fund
  if($LASTEXITCODE){throw 'Browser test dependencies failed'}
  npm test
  if($LASTEXITCODE){throw 'UI and domain tests failed'}
  & ./scripts/browser/package.ps1 -Binary server/target/release/production-cycle-server.exe -Stage "$work/distribution" -Archive $zip
  [IO.Compression.ZipFile]::ExtractToDirectory($zip,$kit)
  $nativeZip=Get-ChildItem "$env:RUNNER_TEMP/native-reference" -Recurse -File -Filter '*.zip'|Select-Object -First 1
  if(!$nativeZip -or (Get-FileHash -LiteralPath $nativeZip.FullName).Hash -ne '6A9D46BE6C5C9E4ABE7AD4BE89340E5284BCA73BAAEF679F18A44642E2FDE84A'){throw 'Reference EXE release ZIP checksum mismatch'}
  [IO.Compression.ZipFile]::ExtractToDirectory($nativeZip.FullName,$native)
  return
}
if($Phase -eq 'start-timer'){
  $arguments='tests/browser-parity/automatic-backup.cjs "'+$work+'" "'+$evidence+'"'
  Start-Process -FilePath (Get-Command node).Source -ArgumentList $arguments -WindowStyle Hidden -WorkingDirectory $env:GITHUB_WORKSPACE -RedirectStandardOutput "$work/timer-output.txt" -RedirectStandardError "$work/timer-errors.txt"
  return
}
if($Phase -eq 'check-timer'){
  $end=(Get-Date).AddMinutes(12)
  while(!(Test-Path "$work/timed-backup-finished") -and (Get-Date) -lt $end){Start-Sleep -Seconds 3}
  Get-Content "$work/timer-output.txt","$work/timer-errors.txt"
  if(!(Test-Path "$work/timed-backup-finished") -or (Get-Content "$work/timed-backup-finished") -ne '0' -or !(Test-Path "$evidence/timed-backup.json")){throw 'Timed backup acceptance failed'}
  return
}
if($Phase -eq 'desktop'){
  $env:PC_COMPARE_DIR=$evidence
  node tests/db-exchange-window.cjs $native offline $work
  if($LASTEXITCODE){throw 'Native reference UI and database preparation failed'}
  Move-Item "$native/data" "$work/native-data-before"
  return
}
if($Phase -eq 'tls'){
  $serverRoot=Join-Path $work 'Сервер проверки'
  [IO.Compression.ZipFile]::ExtractToDirectory($zip,$serverRoot)
  if(!(Test-Path -LiteralPath (Join-Path $serverRoot 'scripts/server/Configure-Server.ps1'))){throw 'Configuration script missing after ZIP extraction'}
  node tests/browser-parity/https.cjs $serverRoot
  if($LASTEXITCODE){throw 'Trusted HTTPS, second client or persisted vault check failed'}
  . ./scripts/browser/browsers.ps1
  return
}
if($Phase -eq 'roundtrip'){
  Copy-Item "$work/chrome.pcdb" "$work/roundtrip.pcdb" -Force
  node tests/db-exchange-window.cjs $native seed $work
  if($LASTEXITCODE){throw 'Native EXE failed to restore the file exported by the browser'}
  return
}
if($Phase -ne 'pdf'){
  if($Phase -eq 'yandex'){. ./scripts/browser/browsers.ps1 -InstallYandex}
  node tests/browser-parity/accept.cjs $kit $work $evidence $Phase
  if($LASTEXITCODE){throw "$Phase acceptance failed"}
  return
}
python -m pip install --disable-pip-version-check pymupdf==1.26.7
if($LASTEXITCODE){throw 'PDF verification tools failed'}
python tests/browser-parity/pdf.py $evidence
if($LASTEXITCODE){throw 'Printed PDFs failed verification'}
