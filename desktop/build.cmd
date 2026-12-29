@echo off
setlocal
cd /d "%~dp0"
for /f "usebackq tokens=*" %%i in (`"%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do set "VSROOT=%%i"
call "%VSROOT%\Common7\Tools\VsDevCmd.bat" -arch=x64 -host_arch=x64 >nul || exit /b 1
if defined JUCE_DIR set JUCE_ARG=-DJUCE_DIR="%JUCE_DIR%"
cmake %JUCE_ARG% -S . -B build -G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_TRY_COMPILE_CONFIGURATION=Release || exit /b 1
if "%1"=="updates" goto updates
if "%1"=="ui" goto modules
if "%1"=="preview" goto preview
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0engine-build.ps1" || exit /b 1
cmake --build build --parallel 3
exit /b %errorlevel%
:modules
cmake --build build --target SonaUI --parallel 3
exit /b %errorlevel%
:preview
cmake --build build --target SonataPreview --parallel 3
exit /b %errorlevel%
:updates
cmake --build build --target SonataUpdateTests --parallel 3
