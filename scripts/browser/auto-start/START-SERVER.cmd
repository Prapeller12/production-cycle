@echo off
setlocal DisableDelayedExpansion
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -File "%~dp0Start-ProductionCycle.ps1" %*
set "cycle_exit=%errorlevel%"
if "%~1"=="" pause
exit /b %cycle_exit%
