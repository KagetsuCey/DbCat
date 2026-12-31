@echo off
setlocal
chcp 65001 >nul
cd /d "%~dp0"

set "EXIT_CODE=0"
set "MODE=%~1"
if "%MODE%"=="" set "MODE=dev"

where rustc >nul 2>&1
if errorlevel 1 (
    echo [DbCat] rustc not found in PATH. Please install Rust via rustup or ensure rustc is available.
    set "EXIT_CODE=1"
    goto :done
)

where cargo >nul 2>&1
if errorlevel 1 (
    echo [DbCat] cargo not found in PATH. Please install Rust via rustup or ensure cargo is available.
    set "EXIT_CODE=1"
    goto :done
)

rem Inspect active rustc sysroot and host triple.
rem Standard installs (rustup, standalone, scoop) already have std inside sysroot and are untouched.
set "RUST_SYSROOT="
set "RUST_HOST="
for /f "delims=" %%S in ('rustc --print sysroot 2^>nul') do set "RUST_SYSROOT=%%S"
for /f "tokens=2" %%H in ('rustc -vV 2^>nul ^| findstr /b "host:"') do set "RUST_HOST=%%H"

if not defined RUST_SYSROOT goto :sysroot_done
if not defined RUST_HOST goto :sysroot_done
if exist "%RUST_SYSROOT%\lib\rustlib\%RUST_HOST%\lib" goto :sysroot_done

set "CANDIDATE_STD="
for %%I in ("%RUST_SYSROOT%\..\rust-std-%RUST_HOST%") do (
    if exist "%%~fI\lib\rustlib\%RUST_HOST%\lib" set "CANDIDATE_STD=%%~fI"
)
if not defined CANDIDATE_STD (
    if exist "%USERPROFILE%\.vfox\sdks\rust\rust-std-%RUST_HOST%\lib\rustlib\%RUST_HOST%\lib" (
        set "CANDIDATE_STD=%USERPROFILE%\.vfox\sdks\rust\rust-std-%RUST_HOST%"
    )
)
if not defined CANDIDATE_STD goto :sysroot_done
if not defined RUSTFLAGS set "RUSTFLAGS=--sysroot %CANDIDATE_STD%"
if not defined RUSTDOCFLAGS set "RUSTDOCFLAGS=--sysroot %CANDIDATE_STD%"

:sysroot_done

if /i "%MODE%"=="test" (
    echo [DbCat] Running Rust tests...
    cargo test --manifest-path src-tauri/Cargo.toml
    set "EXIT_CODE=%ERRORLEVEL%"
    goto :done
)

where pnpm >nul 2>&1
if errorlevel 1 (
    echo [DbCat] pnpm not found in PATH. Please install pnpm to run or build DbCat.
    set "EXIT_CODE=1"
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
