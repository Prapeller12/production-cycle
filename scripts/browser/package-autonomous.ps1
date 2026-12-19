param([Parameter(Mandatory)][string]$Binary,[Parameter(Mandatory)][string]$Stage,[Parameter(Mandatory)][string]$Archive)
$ErrorActionPreference='Stop'
if(Test-Path -LiteralPath $Stage){throw "Existing staging area: $Stage"}
New-Item -ItemType Directory -Path $Stage,(Split-Path $Archive -Parent) -Force|Out-Null
Copy-Item -LiteralPath $Binary -Destination "$Stage/ProductionCycle.exe"
$stop=@(
 '@echo off'
 'setlocal DisableDelayedExpansion'
 'start "" /wait "%~dp0ProductionCycle.exe" --stop'
 'if errorlevel 1 (echo Production Cycle is not running or cannot be stopped. & pause & exit /b 1)'
 'exit /b 0'
)
[IO.File]::WriteAllLines("$Stage/Stop.cmd",$stop,[Text.Encoding]::ASCII)
[IO.File]::WriteAllText("$Stage/КАК ЗАПУСТИТЬ.txt",[IO.File]::ReadAllText((Resolve-Path docs/autonomous-start.txt)).Replace("`r`n","`n").Replace("`n","`r`n"),[Text.UTF8Encoding]::new($true))
$exeHash=(Get-FileHash -LiteralPath "$Stage/ProductionCycle.exe").Hash.ToLowerInvariant()
[IO.File]::WriteAllText("$Stage/BUILD.txt","Production Cycle - standalone version, Windows x64`r`nSource $env:GITHUB_SHA`r`nRun $env:GITHUB_RUN_ID`r`nSHA256 $exeHash  ProductionCycle.exe`r`n",[Text.Encoding]::ASCII)
Compress-Archive -Path "$Stage/*" -DestinationPath $Archive -CompressionLevel Optimal
Write-Host "PACKAGED $((Get-FileHash -LiteralPath $Archive).Hash) $exeHash"
