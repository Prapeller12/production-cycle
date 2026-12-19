param([Parameter(Mandatory)][string]$Binary,[Parameter(Mandatory)][string]$Stage,[Parameter(Mandatory)][string]$Archive)
$ErrorActionPreference='Stop'
if(Test-Path -LiteralPath $Stage){throw "Existing staging area: $Stage"}
New-Item -ItemType Directory -Path $Stage,(Split-Path $Archive -Parent) -Force|Out-Null
Copy-Item -LiteralPath $Binary -Destination "$Stage/ProductionCycle-Test.exe"
[IO.File]::WriteAllText("$Stage/Stop-Test.cmd",'@echo off'+"`r`n"+'start "" /wait "%~dp0ProductionCycle-Test.exe" --stop'+"`r`n"+'if errorlevel 1 (echo Test server is not running or cannot be stopped. & pause)'+"`r`n",[Text.Encoding]::ASCII)
[IO.File]::WriteAllText("$Stage/КАК ЗАПУСТИТЬ.txt",[IO.File]::ReadAllText((Resolve-Path docs/test-edition.txt)),[Text.UTF8Encoding]::new($true))
[IO.File]::WriteAllText("$Stage/BUILD.txt","Browser source $env:GITHUB_SHA`nEdition Personal test x64`nWorkflow run $env:GITHUB_RUN_ID`n",[Text.Encoding]::ASCII)
Compress-Archive -Path "$Stage/*" -DestinationPath $Archive -CompressionLevel Optimal
(Get-FileHash -LiteralPath $Archive).Hash
