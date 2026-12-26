@echo off
setlocal
title VectraSeco - Series X (Keyboard + Mouse)
set "VSECO_ROOT=%~dp0"
if "%VSECO_ROOT:~-1%"=="\" set "VSECO_ROOT=%VSECO_ROOT:~0,-1%"

if not exist "%VSECO_ROOT%\game-dir.txt" (
    echo ERROR: game-dir.txt not found!
    echo Please run 1-Select-Game-Folder.bat first to choose your game folder.
    pause
    exit /b 1
)

rem game-dir.txt is UTF-8 (written by 1-Select-Game-Folder.bat): read it with code page 65001, then restore.
set "VSECO_OLD_CP="
for /f "tokens=2 delims=:." %%c in ('chcp') do set /a "VSECO_OLD_CP=%%c"
chcp 65001 >nul
set /p "VSECO_GAME_DIR="<"%VSECO_ROOT%\game-dir.txt"
if defined VSECO_OLD_CP chcp %VSECO_OLD_CP% >nul
set "VSECO_GAME_DIR=%VSECO_GAME_DIR:"=%"
if "%VSECO_GAME_DIR:~-1%"=="\" set "VSECO_GAME_DIR=%VSECO_GAME_DIR:~0,-1%"
set "VSECO_GAME_EXE=%VSECO_GAME_DIR%\game_scarlett_master.exe"

if not exist "%VSECO_GAME_EXE%" (
    echo ERROR: game_scarlett_master.exe not found at:
    echo   %VSECO_GAME_EXE%
    echo Please re-run 1-Select-Game-Folder.bat and pick the correct folder.
    pause
    exit /b 1
)

if not exist "%VSECO_ROOT%\cache" mkdir "%VSECO_ROOT%\cache"
if not exist "%VSECO_ROOT%\data" mkdir "%VSECO_ROOT%\data"
if not exist "%VSECO_ROOT%\logs" mkdir "%VSECO_ROOT%\logs"
if not exist "%VSECO_ROOT%\mods" mkdir "%VSECO_ROOT%\mods"

set "VSECO_CACHE_DIR=%VSECO_ROOT%\cache"
set "VSECO_DATA_DIR=%VSECO_ROOT%\data"
set "VSECO_DLSS_PATH=%VSECO_ROOT%\bin\dlss"
set "VSECO_FSR_PATH=%VSECO_ROOT%\bin\fsr"
set "VSECO_SHADER_REPLACE=%VSECO_ROOT%\bin\shader-replace"
set "VSECO_CONTROLS=mnk"
set "VSECO_CONTROLS_INI=%VSECO_ROOT%\controls.ini"
set "VSECO_PROMPTS=keys"
set "VSECO_MOUSE_CAMERA=direct"
set "VSECO_KEYBOARD_DRIVING=1"
set "VSECO_VEHICLE_AUTO_CENTER=0"
set "VSECO_DISPLAY_MODE=borderless"
set "VSECO_PRELOAD_THREADS=high"

echo Starting VectraSeco (Series X, Keyboard + Mouse)...
echo Game:     %VSECO_GAME_DIR%
echo Mode:     Keyboard + Mouse (PC key prompts, direct 1:1 mouse, keyboard driving)
echo Data:     %VSECO_DATA_DIR%
echo Cache:    %VSECO_CACHE_DIR%
echo In-game:  ESC then Vectra = Settings, F9 = Overlay, F7 = 1st-Person, Alt+Enter = Fullscreen
echo.

pushd "%VSECO_ROOT%"
powershell.exe -NoProfile -ExecutionPolicy Bypass -Command "$log = Join-Path (Join-Path $env:VSECO_ROOT 'logs') ('vectraseco-seriesx-kbm-{0:yyyyMMdd-HHmmss}.log' -f (Get-Date)); Write-Host ('Log: ' + $log); & (Join-Path $env:VSECO_ROOT 'bin\vectraseco.exe') run $env:VSECO_GAME_EXE --console series-x --execute 2>&1 | Tee-Object -LiteralPath $log; exit $LASTEXITCODE"
set "RC=%ERRORLEVEL%"
popd
if not "%RC%"=="0" (
    echo.
    echo VectraSeco ended with code %RC%. Bundling the logs for a bug report:
    "%VSECO_ROOT%\bin\vectraseco.exe" zip-logs
    echo Attach the zip named above to your report. Review it for personal information first.
    pause
)
exit /b %RC%