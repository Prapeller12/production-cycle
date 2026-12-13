# Read-only local inventory. Does not connect to the application or another host.
[CmdletBinding()]
param([string]$Root, [switch]$SkipFirewall)
$ErrorActionPreference='Stop'
if (-not $Root) { $Root = Read-Host 'Укажите папку программы с production-cycle-server.exe' }
$Root=(Resolve-Path -LiteralPath $Root.Trim('"')).Path
$exe=Join-Path $Root 'production-cycle-server.exe'
$settings=Join-Path $Root 'config/server.json'
$cfg=Get-Content -LiteralPath $settings -Raw -Encoding UTF8 | ConvertFrom-Json
$address=[Net.IPEndPoint]::new([Net.IPAddress]::Parse(($cfg.listen -replace ':\d+$','').Trim('[',']')),[int]($cfg.listen -split ':')[-1])
$loopback=[Net.IPAddress]::IsLoopback($address.Address)
$signature=Get-AuthenticodeSignature -LiteralPath $exe
$hash=(Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash
Write-Output "Версия EXE по SHA-256 — $hash"
Write-Output "Подпись Windows — $($signature.Status)"
Write-Output "Привязка — $($cfg.listen). HTTPS — $($cfg.tls). Только локальный адрес — $loopback."
if (-not $loopback -and -not $cfg.tls) {Write-Warning 'Проверьте конфигурацию. Для сети требуется HTTPS.'}
if ($cfg.tls) {
    $cer=Join-Path $Root 'server.cer'
    if (Test-Path -LiteralPath $cer -PathType Leaf) {
        $cert=[Security.Cryptography.X509Certificates.X509Certificate2]::new($cer)
        Write-Output "Локальная копия открытого сертификата действует до $($cert.NotAfter.ToString('yyyy-MM-dd'))."
        if ($cert.NotAfter -lt (Get-Date).AddDays(30)) {Write-Warning 'Проверьте срок действия сертификата.'}
        $cert.Dispose()
    } else {Write-Warning 'Локальная копия server.cer не найдена. Сверьте сертификат с администратором.'}
}
$expected=Join-Path $PSScriptRoot 'SHA256SUMS.txt'
if(Test-Path -LiteralPath $expected){
    foreach($line in Get-Content -LiteralPath $expected -Encoding UTF8){
        if($line -notmatch '^([a-fA-F0-9]{64})  (production-cycle-server\.exe|BUILD\.txt|frontend/[a-zA-Z0-9_./-]+)$'){throw 'Недопустимый формат списка контрольных сумм'}
        $want=$Matches[1]; $name=$Matches[2]
        if($name.Contains('..')){throw 'Некорректный путь в перечне'}
        $path=Join-Path $Root $name
        if(!(Test-Path -LiteralPath $path -PathType Leaf)){Write-Warning "Файл отсутствует — $name"; continue}
        if((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $want){ Write-Warning "Отличается от выпуска — $name" }
        else { Write-Output "Совпадает — $name" }
    }
}
if (-not $SkipFirewall) {
    try {
        $rules=@(Get-NetFirewallRule -Name 'ProductionCycleServer-HTTPS' -PolicyStore ActiveStore -ErrorAction Stop)
        foreach($rule in $rules){
            $scope=($rule | Get-NetFirewallAddressFilter).RemoteAddress -join ', '
            $ports=($rule | Get-NetFirewallPortFilter).LocalPort -join ', '
            Write-Output "Правило программы. Включено — $($rule.Enabled). Действие — $($rule.Action). Профили — $($rule.Profile). Порты — $ports. Разрешённые адреса — $scope."
            if ($scope -match 'Any|0\.0\.0\.0/0|::/0' -or "$($rule.Profile)" -match 'Public|Any') {Write-Warning 'Сверьте широкую область правила с сетевым администратором.'}
        }
    } catch { Write-Warning 'Именованное правило не найдено или нет доступа. Эффективные правила сети проверьте отдельно.' }
}
Write-Output 'Это проверка файлов и одного правила. Она не доказывает отсутствие внешней публикации. Нужна сверка политик, других правил, NAT, VPN, прокси и доверия к сертификату на ПК.'
