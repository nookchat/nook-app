@echo off
rem Clears out the release build folder, builds nook.exe again from scratch, and opens the folder.
rem Close Nook first: Windows will not delete an exe that is running.

setlocal
cd /d "%~dp0"
set "PATH=C:\ProgramData\mingw64\mingw64\bin;%PATH%"

rem Only this build's nook.exe, not the Electron app, which has the same name.
powershell -NoProfile -Command "if (Get-Process nook -ErrorAction SilentlyContinue | Where-Object { $_.Path -like '%~dp0target\release\*' }) { exit 1 }"
if errorlevel 1 (
  echo The native Nook from this folder is running. Close it, then run this again.
  pause
  exit /b 1
)

echo Clearing out target\release ...
cargo clean --release
if errorlevel 1 goto failed

echo Building nook.exe. The first build takes several minutes ...
cargo build --release -p nook-desktop
if errorlevel 1 goto failed

echo.
echo Done: %~dp0target\release\nook.exe
start "" explorer.exe "%~dp0target\release"
pause
exit /b 0

:failed
echo.
echo The build failed. The messages above say why.
pause
exit /b 1
