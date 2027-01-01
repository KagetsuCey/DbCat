@echo off
setlocal
chcp 65001 >nul

set "PS_EXE="
where pwsh >nul 2>&1
if not errorlevel 1 (
    set "PS_EXE=pwsh"
) else (
    where powershell.exe >nul 2>&1
    if not errorlevel 1 (
        set "PS_EXE=powershell.exe"
    )
)

if not defined PS_EXE (
    echo [DbCat] Neither pwsh nor powershell.exe was found in PATH.
    pause
    exit /b 1
)

"%PS_EXE%" -NoProfile -ExecutionPolicy Bypass -File "%~dp0package-portable.ps1" %*
set "EXIT_CODE=%ERRORLEVEL%"

if not "%EXIT_CODE%"=="0" (
    echo.
    echo [DbCat] Packaging failed with error code %EXIT_CODE%.
    pause
)

endlocal & exit /b %EXIT_CODE%
