@echo off
setlocal
for /f "tokens=2 delims=:" %%A in ('chcp') do set "_ORIG_CP=%%A"
if defined _ORIG_CP set "_ORIG_CP=%_ORIG_CP: =%"
if defined _ORIG_CP set "_ORIG_CP=%_ORIG_CP:.=%"
for /f "delims=0123456789" %%B in ("%_ORIG_CP%") do set "_ORIG_CP="
pushd "%~dp0" || exit /b 1
chcp 65001 >nul
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -STA -ExecutionPolicy Bypass -File "%~dp0_launcher_helper.ps1" -PresetMenu
set "_RC=%ERRORLEVEL%"
popd
pause
if defined _ORIG_CP chcp %_ORIG_CP% >nul
exit /b %_RC%
