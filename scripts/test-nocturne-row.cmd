@echo off
title BetterDiscord - Nocturne channel row test
powershell.exe -NoLogo -NoProfile -File "%~dp0test-nocturne-row.ps1"
set "result=%ERRORLEVEL%"
pause
exit /b %result%
