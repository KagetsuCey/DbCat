<#
.SYNOPSIS
    Builds and packages a portable Windows distribution of DbCat.

.DESCRIPTION
    Compiles the frontend and Rust/Tauri release binary without modifying
    system environment or portable data, then stages DbCat.exe, an empty
    data\ folder, and README-PORTABLE.txt into the output directory, plus
    an optional .zip archive and .sha256 checksum file.

.PARAMETER OutDir
    Output directory for staged folder, zip archive, and checksum file.
    Defaults to <repo>\release.

.PARAMETER Version
    Override the package version label. Defaults to version in
    src-tauri\tauri.conf.json.

.PARAMETER SkipChecks
    Skip the standalone "pnpm typecheck" step before "pnpm tauri build".

.PARAMETER NoZip
    Stage the portable folder only; skip creating .zip and .sha256 files.

.PARAMETER Clean
    Remove any existing staged folder, .zip, and .sha256 for this version
    before packaging.

.PARAMETER Help
    Show this help message and exit.
#>
[CmdletBinding()]
param(
    [string]$OutDir = "",
    [string]$Version = "",
    [switch]$SkipChecks,
    [switch]$NoZip,
    [switch]$Clean,
    [switch]$Help
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Show-Usage {
    Write-Host @"
DbCat Portable Packaging Script (Windows)

Usage:
  .\scripts\package-portable.ps1 [options]
  .\scripts\package-portable.bat [options]

Options:
  -OutDir <path>    Output directory (default: <repo>\release)
  -Version <ver>    Override version (default: src-tauri\tauri.conf.json)
  -SkipChecks       Skip standalone "pnpm typecheck" step
  -NoZip            Stage folder only (skip .zip and .sha256 generation)
  -Clean            Remove existing output folder, .zip, and .sha256 first
  -Help             Show this help message and exit

Examples:
  .\scripts\package-portable.ps1
  .\scripts\package-portable.ps1 -Clean
  .\scripts\package-portable.ps1 -NoZip -SkipChecks
  .\scripts\package-portable.bat -OutDir D:\Builds\DbCat
"@
}

if ($Help) {
    Show-Usage
    exit 0
}

function Assert-Command {
    param([Parameter(Mandatory = $true)][string]$Name)
    $cmd = Get-Command $Name -ErrorAction SilentlyContinue
    if ($null -eq $cmd) {
        throw "Required tool '$Name' was not found in PATH."
    }
}

function Invoke-Native {
    param(
        [Parameter(Mandatory = $true)][string]$FilePath,
        [Parameter(Mandatory = $true)][string[]]$Arguments
    )
    Write-Host "[DbCat] > $FilePath $($Arguments -join ' ')" -ForegroundColor Cyan
    & $FilePath @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "Command failed with exit code ${LASTEXITCODE}: $FilePath $($Arguments -join ' ')"
    }
}

function Format-FileSize {
    param([Parameter(Mandatory = $true)][long]$Bytes)
    if ($Bytes -ge 1MB) {
        return "{0:N2} MB" -f ($Bytes / 1MB)
    }
    if ($Bytes -ge 1KB) {
        return "{0:N2} KB" -f ($Bytes / 1KB)
    }
    return "$Bytes B"
}

function Get-ArchLabel {
    param([Parameter(Mandatory = $true)][string]$HostTriple)
    if ($HostTriple -match '^x86_64-') { return "x64" }
    if ($HostTriple -match '^aarch64-') { return "arm64" }
    if ($HostTriple -match '^i[3-6]86-') { return "x86" }
    return ($HostTriple -split '-')[0]
}

$stopwatch = [System.Diagnostics.Stopwatch]::StartNew()
$repoRoot = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot ".."))
$tauriConfPath = Join-Path $repoRoot "src-tauri\tauri.conf.json"

if (-not (Test-Path -LiteralPath $tauriConfPath)) {
    throw "Could not find Tauri config at '$tauriConfPath'."
}

if ([string]::IsNullOrWhiteSpace($OutDir)) {
    $resolvedOutDir = Join-Path $repoRoot "release"
} elseif ([System.IO.Path]::IsPathRooted($OutDir)) {
    $resolvedOutDir = [System.IO.Path]::GetFullPath($OutDir)
} else {
    $resolvedOutDir = [System.IO.Path]::GetFullPath((Join-Path (Get-Location).ProviderPath $OutDir))
}

if ([string]::IsNullOrWhiteSpace($Version)) {
    $tauriConf = Get-Content -LiteralPath $tauriConfPath -Raw -Encoding UTF8 | ConvertFrom-Json
    $Version = [string]$tauriConf.version
}
$Version = $Version.Trim()
if ([string]::IsNullOrWhiteSpace($Version)) {
    throw "Package version could not be determined."
}
$invalidChars = [System.IO.Path]::GetInvalidFileNameChars()
if ($Version.IndexOfAny($invalidChars) -ge 0) {
    throw "Version '$Version' contains invalid filename characters."
}

Assert-Command "rustc"
Assert-Command "cargo"
Assert-Command "pnpm"

$origRustFlags = [Environment]::GetEnvironmentVariable("RUSTFLAGS", "Process")
$origRustDocFlags = [Environment]::GetEnvironmentVariable("RUSTDOCFLAGS", "Process")
$origLocation = $false

try {
    Push-Location -LiteralPath $repoRoot
    $origLocation = $true

    # Inspect active rustc sysroot and host triple.
    # Standard installs (rustup, standalone, scoop) already include std inside sysroot and stay untouched.
    $rustSysroot = (& rustc --print sysroot 2>$null | Select-Object -First 1)
    if ($null -ne $rustSysroot) { $rustSysroot = $rustSysroot.Trim() }

    $rustHostLine = (& rustc -vV 2>$null | Where-Object { $_ -like "host:*" } | Select-Object -First 1)
    $rustHost = ""
    if ($null -ne $rustHostLine) {
        $rustHost = ($rustHostLine -replace '^host:\s*', '').Trim()
    }

    if ([string]::IsNullOrWhiteSpace($rustHost)) {
        throw "Unable to determine Rust host triple from 'rustc -vV'."
    }

    if (-not [string]::IsNullOrWhiteSpace($rustSysroot)) {
        $stdLibDir = Join-Path $rustSysroot "lib\rustlib\$rustHost\lib"
        if (-not (Test-Path -LiteralPath $stdLibDir)) {
            $candidateStd = ""
            $siblingCandidate = [System.IO.Path]::GetFullPath((Join-Path $rustSysroot "..\rust-std-$rustHost"))
            if (Test-Path -LiteralPath (Join-Path $siblingCandidate "lib\rustlib\$rustHost\lib")) {
                $candidateStd = $siblingCandidate
            } else {
                $vfoxCandidate = Join-Path $env:USERPROFILE ".vfox\sdks\rust\rust-std-$rustHost"
                if (Test-Path -LiteralPath (Join-Path $vfoxCandidate "lib\rustlib\$rustHost\lib")) {
                    $candidateStd = $vfoxCandidate
                }
            }

            if (-not [string]::IsNullOrWhiteSpace($candidateStd)) {
                $sysrootFlag = "--sysroot $candidateStd"
                if ([string]::IsNullOrWhiteSpace($origRustFlags)) {
                    $env:RUSTFLAGS = $sysrootFlag
                    Write-Host "[DbCat] Detected external rust-std; set process-local RUSTFLAGS=$sysrootFlag" -ForegroundColor Yellow
                }
                if ([string]::IsNullOrWhiteSpace($origRustDocFlags)) {
                    $env:RUSTDOCFLAGS = $sysrootFlag
                }
            }
        }
    }

    $archLabel = Get-ArchLabel -HostTriple $rustHost
    $packageName = "DbCat-$Version-windows-$archLabel"
    $stageDir = Join-Path $resolvedOutDir $packageName
    $zipPath = Join-Path $resolvedOutDir "$packageName.zip"
    $shaPath = "$zipPath.sha256"

    Write-Host "[DbCat] Packaging $packageName (host: $rustHost)" -ForegroundColor Green
    Write-Host "[DbCat] Output directory: $resolvedOutDir"

    if (-not (Test-Path -LiteralPath (Join-Path $repoRoot "node_modules"))) {
        Write-Host "[DbCat] Installing frontend dependencies..." -ForegroundColor Yellow
        Invoke-Native -FilePath "pnpm" -Arguments @("install")
    }

    if (-not $SkipChecks) {
        Write-Host "[DbCat] Running frontend typecheck..." -ForegroundColor Green
        Invoke-Native -FilePath "pnpm" -Arguments @("typecheck")
    } else {
        Write-Host "[DbCat] Skipping standalone typecheck (-SkipChecks)." -ForegroundColor Yellow
    }

    Write-Host "[DbCat] Building portable release binary..." -ForegroundColor Green
    Invoke-Native -FilePath "pnpm" -Arguments @("tauri", "build")

    $releaseExe = Join-Path $repoRoot "src-tauri\target\release\dbcat.exe"
    if (-not (Test-Path -LiteralPath $releaseExe)) {
        throw "Release executable was not found at '$releaseExe'."
    }

    if (-not (Test-Path -LiteralPath $resolvedOutDir)) {
        New-Item -ItemType Directory -Path $resolvedOutDir -Force | Out-Null
    }

    if ($Clean) {
        if (Test-Path -LiteralPath $stageDir) {
            Remove-Item -LiteralPath $stageDir -Recurse -Force
        }
        if (Test-Path -LiteralPath $zipPath) {
            Remove-Item -LiteralPath $zipPath -Force
        }
        if (Test-Path -LiteralPath $shaPath) {
            Remove-Item -LiteralPath $shaPath -Force
        }
    }

    if (-not (Test-Path -LiteralPath $stageDir)) {
        New-Item -ItemType Directory -Path $stageDir -Force | Out-Null
    }

    $stagedExe = Join-Path $stageDir "DbCat.exe"
    $dataDir = Join-Path $stageDir "data"
    $readmePath = Join-Path $stageDir "README-PORTABLE.txt"

    Copy-Item -LiteralPath $releaseExe -Destination $stagedExe -Force
    if (-not (Test-Path -LiteralPath $dataDir)) {
        New-Item -ItemType Directory -Path $dataDir -Force | Out-Null
    }

    $buildUtc = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
    $readmeLines = @(
        "DbCat Portable Edition ($Version / windows-$archLabel)",
        "Build Time (UTC): $buildUtc",
        "============================================================",
        "",
        "[English]",
        "1. Launch DbCat.exe directly (no installer required).",
        "2. All runtime data (SQLite database, encrypted vault, WebView2 profile,",
        "   and logs) is stored inside the .\data\ folder next to DbCat.exe.",
        "   DbCat does NOT write to the Windows Registry, Credential Manager, or %LOCALAPPDATA%.",
        "3. To use a custom data directory, pass the CLI flag or set the env var:",
        "     DbCat.exe --data-dir D:\MyDbCatData",
        "     DBCAT_DATA_DIR=D:\MyDbCatData",
        "4. To back up or migrate DbCat, simply copy this folder (or the data\ folder).",
        "5. Requirement: Microsoft Edge WebView2 Runtime (preinstalled on Windows 10/11).",
        "",
        "[中文说明]",
        "1. 直接双击运行 DbCat.exe，无需安装。",
        "2. 所有运行数据（SQLite 数据库、加密保险库、WebView2 缓存与日志）",
        "   默认保存在 DbCat.exe 同级目录的 .\data\ 文件夹中。",
        "   DbCat 不会写入系统注册表、系统凭据管理器或 %LOCALAPPDATA%。",
        "3. 如需自定义数据目录，可使用命令行参数或环境变量：",
        "     DbCat.exe --data-dir D:\MyDbCatData",
        "     DBCAT_DATA_DIR=D:\MyDbCatData",
        "4. 备份或迁移时，直接复制整个文件夹（或 data\ 目录）即可。",
        "5. 运行依赖：Microsoft Edge WebView2 Runtime（Windows 10/11 通常已预装）。",
        ""
    )
    $readmeContent = $readmeLines -join "`r`n"
    [System.IO.File]::WriteAllText($readmePath, $readmeContent, (New-Object System.Text.UTF8Encoding($false)))

    $exeInfo = Get-Item -LiteralPath $stagedExe
    Write-Host ""
    Write-Host "[DbCat] Portable folder ready:" -ForegroundColor Green
    Write-Host "  Folder : $stageDir"
    Write-Host "  Binary : $stagedExe ($(Format-FileSize -Bytes $exeInfo.Length))"
    Write-Host "  Data   : $dataDir"
    Write-Host "  Readme : $readmePath"

    if (-not $NoZip) {
        Write-Host "[DbCat] Creating zip archive..." -ForegroundColor Green
        if (Test-Path -LiteralPath $zipPath) {
            Remove-Item -LiteralPath $zipPath -Force
        }
        Compress-Archive -Path $stageDir -DestinationPath $zipPath -CompressionLevel Optimal -Force

        $zipInfo = Get-Item -LiteralPath $zipPath
        $zipHash = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
        $zipFileName = [System.IO.Path]::GetFileName($zipPath)
        [System.IO.File]::WriteAllText($shaPath, "$zipHash  $zipFileName`r`n", (New-Object System.Text.UTF8Encoding($false)))

        Write-Host "  Zip    : $zipPath ($(Format-FileSize -Bytes $zipInfo.Length))"
        Write-Host "  SHA256 : $zipHash"
        Write-Host "  Hash   : $shaPath"
    } else {
        Write-Host "[DbCat] Skipping zip archive (-NoZip)." -ForegroundColor Yellow
    }

    $stopwatch.Stop()
    Write-Host ""
    Write-Host ("[DbCat] Done in {0:N1}s." -f $stopwatch.Elapsed.TotalSeconds) -ForegroundColor Green
    exit 0
} catch {
    Write-Host ""
    Write-Host "[DbCat] ERROR: $($_.Exception.Message)" -ForegroundColor Red
    exit 1
} finally {
    if ($origLocation) {
        Pop-Location
    }
    [Environment]::SetEnvironmentVariable("RUSTFLAGS", $origRustFlags, "Process")
    [Environment]::SetEnvironmentVariable("RUSTDOCFLAGS", $origRustDocFlags, "Process")
}
