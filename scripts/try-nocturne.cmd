@echo off
title BetterDiscord - Nocturne frame
"%~dp0BetterDiscord.exe" --frame-theme "%~dp0nocturne.theme.css"
if errorlevel 1 pause
