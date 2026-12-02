@echo off
setlocal
rem ForceCraft Windows installer wrapper. Right-click Run as administrator,
rem or invoke from an elevated Command Prompt.
powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "%~dp0install-server-windows.ps1" %*
exit /b %ERRORLEVEL%
