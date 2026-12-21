@echo off
rem Builds tidal-phone.asi with MSVC (x64). Output: plugin\out\tidal-phone.asi
setlocal
set "HERE=%~dp0"
if defined VCINSTALLDIR goto build
set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
for /f "usebackq delims=" %%i in (`"%VSWHERE%" -latest -products * -property installationPath`) do set "VS=%%i"
call "%VS%\VC\Auxiliary\Build\vcvars64.bat" >nul || exit /b 1
:build
if not exist "%HERE%out" mkdir "%HERE%out"
rc /nologo /fo "%HERE%out\tidal-phone.res" "%HERE%tidal-phone.rc" || exit /b 1
cl /nologo /O2 /W4 /WX /std:c11 /MT /LD /D_CRT_SECURE_NO_WARNINGS ^
  /I "%HERE%third_party\vise-sdk\include" ^
  "%HERE%tidal_phone.c" ^
  /Fo"%HERE%out\\" /Fe"%HERE%out\tidal-phone.asi" ^
  /link /DLL kernel32.lib user32.lib "%HERE%out\tidal-phone.res" || exit /b 1
del "%HERE%out\tidal-phone.exp" "%HERE%out\tidal-phone.lib" "%HERE%out\tidal_phone.obj" "%HERE%out\tidal-phone.res" 2>nul
echo built %HERE%out\tidal-phone.asi
