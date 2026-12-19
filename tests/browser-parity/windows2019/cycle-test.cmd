@echo off
setlocal
chcp 65001 >nul
set "QA=C:\CycleQA"
mkdir "%QA%"
echo QA-BOOTSTRAP >COM2
robocopy "%~dp0." "%QA%" /E /R:1 /W:1 /NFL /NDL /NJH /NJS /XF Autounattend.xml
if errorlevel 8 goto failed
cd /d "%QA%"
set "PYTHONIOENCODING=utf-8"
python\python.exe -X utf8 -u guest.py
if errorlevel 1 goto failed
shutdown /s /t 4
exit /b 0
:failed
echo QA-FAILED >COM2
shutdown /s /t 15
exit /b 1
