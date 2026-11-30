param([Parameter(Mandatory)][string]$Binary,[Parameter(Mandatory)][string]$Stage,[Parameter(Mandatory)][string]$Archive)
$ErrorActionPreference='Stop'
if(Test-Path -LiteralPath $Stage){throw "Package staging directory already exists: $Stage"}
New-Item -ItemType Directory -Path "$Stage/config","$Stage/scripts/server" -Force|Out-Null
Copy-Item -LiteralPath $Binary -Destination "$Stage/production-cycle-server.exe"
Copy-Item -LiteralPath frontend -Destination $Stage -Recurse
node scripts/browser/prepare-assets.cjs "$Stage/frontend"
if($LASTEXITCODE){throw 'Could not assemble the browser frontend from desktop assets'}
Copy-Item config/server.json "$Stage/config/server.json"
# Windows PowerShell 5.1 reads unmarked UTF-8 scripts using the system code page.
$utf8WithBom=[Text.UTF8Encoding]::new($true)
foreach($name in 'Common.ps1','Configure-Server.ps1','Install-Service.ps1','Remove-Service.ps1','Stop-Server.ps1'){
  $scriptText=[IO.File]::ReadAllText((Resolve-Path "scripts/server/$name"))
  [IO.File]::WriteAllText("$Stage/scripts/server/$name",$scriptText,$utf8WithBom)
}
[IO.File]::WriteAllText("$Stage/КАК ЗАПУСТИТЬ.txt",[IO.File]::ReadAllText((Resolve-Path docs/browser-start.txt)),$utf8WithBom)
[IO.File]::WriteAllText("$Stage/OFFLINE.cmd", "@echo off`r`nstart `"`" `"%~dp0production-cycle-server.exe`" --offline-workstation`r`n",[Text.Encoding]::ASCII)
Copy-Item 'scripts/browser/auto-start/START-SERVER.cmd' "$Stage/START-SERVER.cmd"
[IO.File]::WriteAllText("$Stage/Start-ProductionCycle.ps1",[IO.File]::ReadAllText((Resolve-Path 'scripts/browser/auto-start/Start-ProductionCycle.ps1')),$utf8WithBom)
Copy-Item 'scripts/browser/CONFIGURE-SERVER.cmd' "$Stage/CONFIGURE-SERVER.cmd"
$source=$env:GITHUB_SHA
if($env:GITHUB_EVENT_NAME -eq 'pull_request'){
 $event=Get-Content $env:GITHUB_EVENT_PATH -Raw | ConvertFrom-Json
 $source=$event.pull_request.head.sha
}
if(!$source){$source=git rev-parse HEAD}
[IO.File]::WriteAllText("$Stage/BUILD.txt","Browser source $source`nBuild checkout $env:GITHUB_SHA`nNative reference a091d229729330f8624ae7fc54ef765e39af871d`nWorkflow run $env:GITHUB_RUN_ID`n",[Text.Encoding]::ASCII)
$parent=Split-Path $Archive -Parent
New-Item -ItemType Directory -Path $parent -Force|Out-Null
Compress-Archive -Path "$Stage/*" -DestinationPath $Archive -CompressionLevel Optimal
(Get-FileHash -LiteralPath $Archive).Hash
