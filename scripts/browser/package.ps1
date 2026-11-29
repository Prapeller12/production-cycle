param([Parameter(Mandatory)][string]$Binary,[Parameter(Mandatory)][string]$Stage,[Parameter(Mandatory)][string]$Archive)
$ErrorActionPreference='Stop'
if(Test-Path -LiteralPath $Stage){throw "Package staging directory already exists: $Stage"}
New-Item -ItemType Directory -Path "$Stage/config","$Stage/scripts/server" -Force|Out-Null
Copy-Item -LiteralPath $Binary -Destination "$Stage/production-cycle-server.exe"
Copy-Item -LiteralPath frontend -Destination $Stage -Recurse
Copy-Item config/server.json "$Stage/config/server.json"
foreach($name in 'Common.ps1','Configure-Server.ps1','Install-Service.ps1','Remove-Service.ps1','Stop-Server.ps1'){Copy-Item "scripts/server/$name" "$Stage/scripts/server/$name"}
Copy-Item docs/browser-start.txt "$Stage/КАК ЗАПУСТИТЬ.txt"
[IO.File]::WriteAllText("$Stage/OFFLINE.cmd", "@echo off`r`nstart `"`" `"%~dp0production-cycle-server.exe`" --offline-workstation`r`n",[Text.Encoding]::ASCII)
[IO.File]::WriteAllText("$Stage/BUILD.txt", "$env:GITHUB_SHA`nNative reference a091d229729330f8624ae7fc54ef765e39af871d`n",[Text.Encoding]::ASCII)
$parent=Split-Path $Archive -Parent
New-Item -ItemType Directory -Path $parent -Force|Out-Null
Compress-Archive -Path "$Stage/*" -DestinationPath $Archive -CompressionLevel Optimal
(Get-FileHash -LiteralPath $Archive).Hash
