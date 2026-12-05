param([Parameter(Mandatory)][string]$Root)
$ErrorActionPreference='Stop'
$exe=Join-Path $Root 'production-cycle.exe'
$process=Start-Process -FilePath $exe -WorkingDirectory $env:TEMP -PassThru
try{
    ./tests/unlock-test-window.ps1
    if($LASTEXITCODE){throw 'Could not unlock the existing store'}
    $limit=(Get-Date).AddSeconds(120)
    do{
        Start-Sleep -Milliseconds 400
        $process.Refresh()
        if($process.HasExited){throw 'Desktop closed before displaying its main window'}
    }while(($process.MainWindowTitle -ne 'Производственный цикл' -or !$process.MainWindowHandle) -and (Get-Date) -lt $limit)
    if($process.MainWindowTitle -ne 'Производственный цикл'){throw 'Visible native window missing on restart'}
    if(Get-NetTCPConnection -OwningProcess $process.Id -State Listen -ErrorAction SilentlyContinue){throw 'Production EXE opened a listening socket'}
    if(!$process.CloseMainWindow() -or !$process.WaitForExit(20000) -or $process.ExitCode -ne 0){throw 'Closing the desktop window did not exit normally'}
}finally{if(!$process.HasExited){$process.Kill()}}
