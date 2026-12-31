@echo off
setlocal
chcp 65001 >nul
cd /d "%~dp0"

set "VFOX_RUST_STD=%USERPROFILE%\.vfox\sdks\rust\rust-std-x86_64-pc-windows-msvc"
if exist "%VFOX_RUST_STD%\lib\rustlib\x86_64-pc-windows-msvc\lib" (
    if not defined RUSTFLAGS (
        set "RUSTFLAGS=--sysroot %VFOX_RUST_STD%"
    )
    if not defined RUSTDOCFLAGS (
        set "RUSTDOCFLAGS=--sysroot %VFOX_RUST_STD%"
    )
)

set "MODE=%~1"
if "%MODE%"=="" set "MODE=dev"

if /i "%MODE%"=="test" (
    echo [DbCat] Running Rust tests...
    cargo test --manifest-path src-tauri/Cargo.toml
    set "EXIT_CODE=%ERRORLEVEL%"
    goto :done
)

if not exist "node_modules" (
    echo [DbCat] Installing frontend dependencies...
    call pnpm install
    if errorlevel 1 (
        set "EXIT_CODE=%ERRORLEVEL%"
        goto :done
    )
)

if /i "%MODE%"=="build" (
    echo [DbCat] Building portable release...
    call pnpm tauri build
    set "EXIT_CODE=%ERRORLEVEL%"
) else (
    echo [DbCat] Starting DbCat dev workbench...
    call pnpm tauri dev
    set "EXIT_CODE=%ERRORLEVEL%"
)

:done
if not "%EXIT_CODE%"=="0" (
    echo.
    echo [DbCat] Exited with error code %EXIT_CODE%.
    pause
)
endlocal & exit /b %EXIT_CODE%
