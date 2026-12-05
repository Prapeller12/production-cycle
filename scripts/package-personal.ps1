param([Parameter(Mandatory)][string]$Runtime,[Parameter(Mandatory)][string]$Output)
$ErrorActionPreference='Stop'
$root=Join-Path $Output 'stage'
if(Test-Path $root){throw 'Choose an empty staging directory'}
if(!(Test-Path (Join-Path $Runtime 'msedgewebview2.exe'))){throw 'Fixed WebView2 runtime missing'}
New-Item -ItemType Directory -Force -Path "$root/config","$root/runtime" | Out-Null
Copy-Item 'src-tauri/target/release/production-cycle.exe' $root
Copy-Item 'frontend' $root -Recurse
Copy-Item 'config/portable.json' "$root/config"
Copy-Item -LiteralPath $Runtime -Destination "$root/runtime/webview2" -Recurse
[IO.File]::WriteAllText("$root/КАК ЗАПУСТИТЬ.txt",[IO.File]::ReadAllText((Resolve-Path 'docs/personal-workstation.txt')),[Text.UTF8Encoding]::new($true))
[IO.File]::WriteAllText("$root/BUILD.txt","Local Windows x64 / personal-workstation`nSource: $env:GITHUB_SHA`nRun: $env:GITHUB_RUN_ID`n",[Text.Encoding]::ASCII)
$zip=Join-Path $Output 'ProductionCycle_Personal_Windows_x64.zip'
[IO.Compression.ZipFile]::CreateFromDirectory($root,$zip,[IO.Compression.CompressionLevel]::Optimal,$false)
Get-FileHash $zip -Algorithm SHA256
