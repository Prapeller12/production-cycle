@echo off
setlocal
pushd "%~dp0" || exit /b 1
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -File ".\scripts\server\Configure-Server.ps1" %*
set "configure_result=%errorlevel%"
popd
if "%~1"=="" pause
exit /b %configure_result%
