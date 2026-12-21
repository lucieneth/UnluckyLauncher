@echo off
rem Builds the latest code (debug) and starts Unlucky Launcher.
cd /d "%~dp0"
echo Building Unlucky Launcher...
cargo build -p unlucky_launcher
if errorlevel 1 (
    echo.
    echo Build failed, see the errors above.
    pause
    exit /b 1
)
start "" "%~dp0target\debug\unlucky_launcher.exe"
