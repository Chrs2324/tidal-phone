@echo off
title Sign in to TIDAL (GTA VI phone)
cd /d "%~dp0"
"%~dp0tidal-phone-bridge.exe" login
echo.
pause
