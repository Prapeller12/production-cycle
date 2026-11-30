param([switch]$InstallYandex)
$ErrorActionPreference='Stop'
function Find-Browser($relative) {
 foreach ($base in @($env:ProgramFiles,${env:ProgramFiles(x86)},$env:LOCALAPPDATA)) {
  if ($base) {$candidate=Join-Path $base $relative; if(Test-Path -LiteralPath $candidate){return $candidate}}
 }
}
$env:PC_EDGE=Find-Browser 'Microsoft/Edge/Application/msedge.exe'
$env:PC_CHROME=Find-Browser 'Google/Chrome/Application/chrome.exe'
$env:PC_FIREFOX=Find-Browser 'Mozilla Firefox/firefox.exe'
$env:PC_YANDEX=Find-Browser 'Yandex/YandexBrowser/Application/browser.exe'
if(!$env:PC_YANDEX -and $InstallYandex){
 try {
 $setup=Join-Path $env:RUNNER_TEMP 'yandex-test-installer.exe'
 # The x64 package and its hash come from the Yandex.Browser winget manifest.
 # Keep a reproducible vendor download independent of the browser marketing page.
 $pinned='https://download.cdn.yandex.net/browser/int/26_10_3_771_120485/en/Yandex.exe'
 $downloaded=$false
 foreach($url in @($pinned,'https://browser.yandex.com/download?full=1&os=win&bitness=64','https://browser.yandex.ru/download?full=1&os=win&bitness=64')){
  curl.exe --silent --show-error --fail --location --connect-timeout 15 --max-time 120 --output $setup $url
  if($LASTEXITCODE -ne 0){continue}
  if($url -eq $pinned -and (Get-FileHash $setup).Hash -ne '047CA0283F8882F8C6318575DB25F7CC4D2B109F267C3E664AFA8B04987EE99E'){continue}
  $downloaded=$true;break
 }
 if(!$downloaded){throw 'Official Yandex Browser download failed'}
 $sig=Get-AuthenticodeSignature -FilePath $setup
 if($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch 'Yandex|YNDX|Яндекс|Direct Cursus'){throw "Yandex installer signature: $($sig.Status) $($sig.SignerCertificate.Subject)"}
 $process=Start-Process -FilePath $setup -ArgumentList '--silent --do-not-launch-browser --do-not-set-as-default' -PassThru
 $end=(Get-Date).AddMinutes(3)
 do{
  Start-Sleep -Seconds 2
  $env:PC_YANDEX=Find-Browser 'Yandex/YandexBrowser/Application/browser.exe'
 }while(!$env:PC_YANDEX -and (Get-Date) -lt $end)
 if($env:PC_YANDEX -and !$process.HasExited){[void]$process.WaitForExit(30000)}
 if(!$env:PC_YANDEX){
  # Some official full installers contain a ready-to-use signed Chromium tree.
  $outer=Join-Path $env:RUNNER_TEMP 'yandex-bundle'
  & 7z x -y "-o$outer" $setup | Out-Null
  foreach($arc in @(Get-ChildItem $outer -Recurse -File -Filter '*.7z')){ & 7z x -y "-o$outer/tree" $arc.FullName | Out-Null }
  $found=Get-ChildItem $outer -Recurse -Filter browser.exe -File | Select-Object -First 1
  if($found){$env:PC_YANDEX=$found.FullName}
 }
 }catch{Write-Warning $_.Exception.Message}
}
foreach($key in @('EDGE','CHROME','FIREFOX','YANDEX')){
 $filename=[Environment]::GetEnvironmentVariable("PC_$key")
 if(!$filename -or !(Test-Path -LiteralPath $filename)){
  if($key -ne 'YANDEX' -or $InstallYandex){Write-Warning "Missing branded browser: $key"}
  continue
 }
 $info=(Get-Item -LiteralPath $filename).VersionInfo
 Write-Host "$key $($info.ProductName) $($info.ProductVersion)"
 [Environment]::SetEnvironmentVariable("PC_${key}_VERSION",$info.ProductVersion)
 if($env:GITHUB_ENV){
  Add-Content -Path $env:GITHUB_ENV -Encoding utf8 -Value "PC_${key}=$filename"
  Add-Content -Path $env:GITHUB_ENV -Encoding utf8 -Value "PC_${key}_VERSION=$($info.ProductVersion)"
 }
}
