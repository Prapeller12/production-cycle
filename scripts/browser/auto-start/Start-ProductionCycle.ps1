#requires -Version 5.1
[CmdletBinding()]
param(
    [string]$Address,
    [ValidateRange(1,65535)][int]$Port = 8443,
    [switch]$OpenFirewall,
    [switch]$NoBrowser
)
$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$configPath = Join-Path $root 'config\server.json'
$configure = Join-Path $root 'scripts\server\Configure-Server.ps1'
$common = Join-Path $root 'scripts\server\Common.ps1'
$releaseExe = Join-Path $root 'production-cycle-server.exe'
$portSpecified = $PSBoundParameters.ContainsKey('Port')
$mutex = $null
$ownsMutex = $false
$stage = 'Проверка комплекта'

function Select-ServerAddress {
    $interfaces = @(Get-NetIPInterface -AddressFamily IPv4 -ConnectionState Connected -ErrorAction SilentlyContinue |
        Select-Object -ExpandProperty InterfaceIndex)
    $choices = @(Get-NetIPAddress -AddressFamily IPv4 -AddressState Preferred -ErrorAction SilentlyContinue |
        Where-Object { $interfaces -contains $_.InterfaceIndex -and !$_.SkipAsSource -and
            $_.IPAddress -notmatch '^(127\.|169\.254\.|0\.)' } |
        Sort-Object IPAddress -Unique)
    if ($choices.Count -eq 0) {
        throw 'На подключённых сетевых адаптерах нет рабочего IPv4. Проверьте сеть или укажите выданное ИТ-службой имя сервера через -Address.'
    }
    if ($choices.Count -eq 1) {
        Write-Host ('Сеть: {0}, адрес {1}' -f $choices[0].InterfaceAlias, $choices[0].IPAddress)
        return $choices[0].IPAddress
    }
    Write-Host 'У сервера несколько адресов. Выберите сеть, из которой будут подключаться сотрудники.'
    for ($i = 0; $i -lt $choices.Count; $i++) {
        Write-Host ('  {0}. {1}  ({2})' -f ($i + 1), $choices[$i].IPAddress, $choices[$i].InterfaceAlias)
    }
    do {
        $prompt = 'Введите номер строки или 0 для выхода'
        if ([Console]::IsInputRedirected) {
            Write-Host $prompt
            $answer = [Console]::ReadLine()
        } else { $answer = Read-Host $prompt }
        if ($null -eq $answer) { throw 'Для запуска без ввода выберите сеть параметром -Address.' }
        if ($answer -eq '0') { throw 'Выбор сети отменён. Конфигурация сохранена в прежнем виде.' }
        $number = 0
        if ([int]::TryParse($answer, [ref]$number) -and $number -ge 1 -and $number -le $choices.Count) {
            return $choices[$number - 1].IPAddress
        }
        Write-Host ('Введите число от 1 до {0}.' -f $choices.Count)
    } while ($true)
}

function Test-PortInUse([int]$Number) {
    $listeners = [Net.NetworkInformation.IPGlobalProperties]::GetIPGlobalProperties().GetActiveTcpListeners()
    return $Number -in $listeners.Port
}

function Test-ThisServer {
    return (Invoke-ProductionExe -Root $root -Arguments @('--check') -Quiet) -eq 0
}

function Get-OwnService {
    $service = Get-Service -Name 'ProductionCycleServer' -ErrorAction SilentlyContinue
    if (!$service) { return }
    $info = Get-CimInstance -ClassName Win32_Service -Filter "Name='ProductionCycleServer'"
    $quotedPath = [regex]::Escape($releaseExe)
    if ($info.PathName -match ('^\s*(?:"{0}"|{0})\s+--service(?:\s|$)' -f $quotedPath)) { return $service }
}

function Start-ServerHost {
    if ($service) { Start-Service -Name $service.Name; return }
    # Pass literal Windows paths, including brackets, directly to CreateProcess.
    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.FileName = $releaseExe
    $start.WorkingDirectory = $root
    $start.Arguments = '--serve'
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    return [Diagnostics.Process]::Start($start)
}

function Wait-ServerReady([Diagnostics.Process]$Process) {
    $until = [DateTime]::UtcNow.AddSeconds(30)
    do {
        if (Test-ThisServer) { return $true }
        if ($Process -and $Process.HasExited) { return $false }
        Start-Sleep -Milliseconds 350
    } while ([DateTime]::UtcNow -lt $until)
    return $false
}

function Enable-OfficeAccess([int]$Number, [string]$InstanceId) {
    $name = "ProductionCycle-Office-$InstanceId-$Number"
    $existing = Get-NetFirewallRule -Name $name -PolicyStore PersistentStore -ErrorAction SilentlyContinue
    if ($existing) {
        if ([string]$existing.Enabled -ne 'True' -or $existing.Direction -ne 'Inbound' -or $existing.Action -ne 'Allow') {
            throw "Правило $name уже изменено администратором. Проверьте его в брандмауэре Windows."
        }
        Write-Host "Правило брандмауэра уже существует: $name"
        return
    }
    New-NetFirewallRule -Name $name -DisplayName "Производственный цикл — HTTPS $Number" -Direction Inbound -Action Allow -Protocol TCP -LocalPort $Number -Program $releaseExe -RemoteAddress LocalSubnet -Profile Domain,Private -PolicyStore PersistentStore | Out-Null
    Write-Host "Добавлено правило для локальной подсети, порт $Number, профили Domain и Private."
}

try {
    foreach ($file in @($releaseExe, $configure, $common, $configPath, (Join-Path $root 'frontend\browser.html'))) {
        if (!(Test-Path -LiteralPath $file -PathType Leaf)) {
            throw "Файл комплекта отсутствует: $file. Поместите сценарий рядом с production-cycle-server.exe в полностью распакованной папке браузерной версии."
        }
    }
    $drive = [IO.DriveInfo]::new([IO.Path]::GetPathRoot($root))
    if ($drive.DriveType -ne [IO.DriveType]::Fixed) { throw 'Откройте папку программы на локальном диске самого сервера.' }
    if ($OpenFirewall) {
        $identity = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
        if (!$identity.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
            throw 'Для параметра -OpenFirewall откройте PowerShell от имени администратора Windows. Для обычного запуска этот параметр не требуется.'
        }
    }
    . $common
    # Two RDP sessions may open the launcher at the same time.
    $hash = [Security.Cryptography.SHA256]::Create()
    try {
        $instanceId = [BitConverter]::ToString($hash.ComputeHash([Text.Encoding]::UTF8.GetBytes($root.ToUpperInvariant()))).Replace('-','').Substring(0,24)
    } finally { $hash.Dispose() }
    $mutex = [Threading.Mutex]::new($false, "Global\ProductionCycleSetup-$instanceId")
    try { $ownsMutex = $mutex.WaitOne(0) } catch [Threading.AbandonedMutexException] { $ownsMutex = $true }
    if (!$ownsMutex) { throw 'Для этой папки уже открыт другой сценарий запуска. Дождитесь его завершения.' }

    $stage = 'Чтение настроек и проверка этой копии'
    $oldBytes = [IO.File]::ReadAllBytes($configPath)
    $config = [IO.File]::ReadAllText($configPath) | ConvertFrom-Json
    $public = [uri]$config.publicUrl
    if (!$public.IsAbsoluteUri -or $null -eq $config.tls -or !$config.listen) { throw 'Проверьте publicUrl, listen и tls в config\server.json.' }
    if ($config.offlineWorkstation) { throw 'Этот комплект настроен на автономный режим. Для общей базы выберите серверную папку Product.' }
    $service = Get-OwnService
    $running = Test-ThisServer
    if ($service -and $service.Status -ne 'Stopped' -and !$running) {
        throw 'Служба этой копии уже запускается или не отвечает на штатную проверку. Проверьте её состояние в «Службах» Windows.'
    }
    if ($config.tls) {
        if ($public.Scheme -ne 'https' -or $public.IsLoopback -or $config.listen -match '^(127\.|\[::1\])') {
            throw 'В файле настроен локальный HTTPS. Для публикации рабочей базы согласуйте адрес с администратором и выполните CONFIGURE-SERVER.cmd.'
        }
        if (($Address -and $Address.Trim() -ne $public.DnsSafeHost) -or ($portSpecified -and $Port -ne $public.Port)) {
            throw "У этой базы уже есть адрес $($public.AbsoluteUri). Для намеренной смены адреса используйте CONFIGURE-SERVER.cmd."
        }
        $Port = $public.Port
        Write-Host "Использую сохранённые настройки: $($public.AbsoluteUri)"
        if (!$running) {
            foreach ($relative in @($config.certificate, $config.privateKey)) {
                if (!(Test-Path -LiteralPath (Join-Path $root $relative) -PathType Leaf)) {
                    throw 'В действующей HTTPS-конфигурации отсутствует файл сертификата или ключа. Восстановите комплект TLS этой копии.'
                }
            }
            if ((Invoke-ProductionExe -Root $root -Arguments @('--init')) -ne 0) { throw 'Сервер отклонил сохранённые настройки HTTPS.' }
        }
    } else {
        if (!$public.IsLoopback -or $public.Scheme -ne 'http') { throw 'Проверьте текущую конфигурацию сервера перед настройкой HTTPS.' }
        $stage = 'Выбор сети'
        if (!$Address) { $Address = Select-ServerAddress } else { $Address = $Address.Trim() }
        $kind = [uri]::CheckHostName($Address)
        if ($kind -notin @('Dns','IPv4') -or $Address -notmatch '^[A-Za-z0-9.-]+$' -or
            $Address -match '^(localhost\.?$|127\.|0\.|169\.254\.)') {
            throw 'Введите рабочий IPv4 или DNS-имя сервера. Протокол, порт и путь задаются отдельно.'
        }
        if ((Test-PortInUse $Port) -and !($running -and $public.Port -eq $Port)) {
            throw "Порт $Port уже занят. Для первого запуска выберите согласованный свободный порт параметром -Port."
        }
        # The supplied configuration tool writes JSON before validating TLS. Restore
        # the old settings on failure, including an existing public certificate.
        $publicCert = Join-Path $root 'server.cer'
        $certBytes = $null
        if (Test-Path -LiteralPath $publicCert) { $certBytes = [IO.File]::ReadAllBytes($publicCert) }
        $stoppedForSetup = $false
        if ($running) {
            $stage = 'Переход с локального сервера на HTTPS'
            Write-Host "Сейчас работает локальная копия $($public.AbsoluteUri). Переход на HTTPS требует её перезапуска."
            $answer = Read-Host 'После сохранения работы сотрудниками введите ДА для перезапуска. Enter оставит сервер в работе'
            if ($answer -notin @('ДА','YES')) { Write-Host 'Сервер продолжает работать с прежними настройками.'; return }
            if ($service -and $service.Status -eq 'Running') {
                Stop-Service -Name $service.Name
                $service.WaitForStatus('Stopped', [TimeSpan]::FromSeconds(30))
            } elseif ((Invoke-ProductionExe -Root $root -Arguments @('--stop')) -ne 0) {
                throw 'Штатная остановка не завершилась. Дождитесь освобождения базы и повторите запуск.'
            }
            $stoppedForSetup = $true
            $running = $false
        }
        $stage = 'Настройка HTTPS и сертификата'
        try {
            & $configure -Address $Address -Port $Port
            $config = [IO.File]::ReadAllText($configPath) | ConvertFrom-Json
            $public = [uri]$config.publicUrl
            if (!$config.tls -or $public.Scheme -ne 'https' -or $public.Port -ne $Port) { throw 'Проверьте запись настроек HTTPS.' }
        } catch {
            $reason = $_.Exception.Message
            if ([Convert]::ToBase64String([IO.File]::ReadAllBytes($configPath)) -ne [Convert]::ToBase64String($oldBytes)) {
                [IO.File]::WriteAllBytes($configPath, $oldBytes)
            }
            if ($null -ne $certBytes) { [IO.File]::WriteAllBytes($publicCert, $certBytes) }
            if ($stoppedForSetup) {
                $previousProcess = Start-ServerHost
                if (!(Wait-ServerReady $previousProcess)) { throw "Настройка восстановлена, но прежний сервер не подтвердил запуск. $reason" }
                Write-Host 'Прежний локальный сервер снова работает. Откройте программу по её прежнему адресу.'
            }
            throw "Настройка HTTPS не завершена. Возвращена прежняя конфигурация. $reason"
        }
    }

    if (!$running) {
        if (Test-PortInUse $Port) { throw "Порт $Port уже занят, а штатная проверка этой папки не прошла. Проверьте запущенные процессы сервера." }
        $stage = 'Запуск EXE и проверка готовности'
        $process = Start-ServerHost
        $running = Wait-ServerReady $process
        if (!$running) {
            $null = Invoke-ProductionExe -Root $root -Arguments @('--check')
            throw "Сервер из папки $root не подтвердил запуск. Проверьте доступ к каталогу данных и порт $Port."
        }
    }
    $operatorUrl = if ($config.listen -match '^(0\.0\.0\.0|\[::\]):') { "https://localhost:$Port/" } else { $public.AbsoluteUri }
    Write-Host ''
    Write-Host 'Сервер из этой папки подтвердил готовность.' -ForegroundColor Green
    Write-Host "На самом сервере: $operatorUrl"
    Write-Host "Ссылка для сотрудников: $($public.AbsoluteUri)"
    Write-Host 'Войдите под своим профилем с личным ПИН. При обновлении старой зашифрованной установки прежняя фраза потребуется один раз.'
    $stage = 'Настройка доступа из локальной подсети'
    if ($OpenFirewall) { Enable-OfficeAccess $Port $instanceId }
    if (!$NoBrowser) {
        try { Start-Process -FilePath $operatorUrl }
        catch { Write-Warning "Откройте вручную в браузере: $operatorUrl" }
    }
} catch {
    Write-Host ('Ошибка на этапе «{0}» (строка {1}): {2}' -f $stage, $_.InvocationInfo.ScriptLineNumber, $_.Exception.Message) -ForegroundColor Red
    exit 1
} finally {
    if ($ownsMutex) { $mutex.ReleaseMutex() }
    if ($mutex) { $mutex.Dispose() }
}
