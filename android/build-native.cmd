@echo off
rem Runs build-native.ps1 without changing the PowerShell execution policy.
chcp 65001 >nul
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0build-native.ps1"
if errorlevel 1 pause
