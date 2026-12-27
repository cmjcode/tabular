# Quick build script for Tabular (native Windows)
# Usage: .\build_windows.ps1 [-Arch x64|arm64|all] [-Deps] [-Clean] [-NoMsi] [-Help]
# Requires: Rust (rustup + cargo) with MSVC toolchain
#           WiX Toolset v4+ for MSI: dotnet tool install --global wix
#
# Output (dist\windows):
#   Tabular-<version>-windows-x86_64.msi   / ...-aarch64.msi   (installer)
#   tabular-<version>-windows-x86_64.zip   / ...-aarch64.zip   (manual install)
#   Tabular-<version>-windows-x86_64.exe   / ...-aarch64.exe   (auto-updater)

[CmdletBinding()]
param(
    [ValidateSet('x64', 'arm64', 'all')]
    [string]$Arch = 'x64',
    [switch]$Deps,
    [switch]$Clean,
    [switch]$NoMsi,
    [switch]$Help
)

$ErrorActionPreference = 'Stop'

$AppName    = 'Tabular'
$RepoRoot   = $PSScriptRoot
$DistDir    = Join-Path $RepoRoot 'dist\windows'
$TargetX64  = 'x86_64-pc-windows-msvc'
$TargetArm  = 'aarch64-pc-windows-msvc'

function Write-Info    ($msg) { Write-Host "[INFO] "    -ForegroundColor Blue   -NoNewline; Write-Host $msg }
function Write-Success ($msg) { Write-Host "[SUCCESS] " -ForegroundColor Green  -NoNewline; Write-Host $msg }
function Write-Warn    ($msg) { Write-Host "[WARNING] " -ForegroundColor Yellow -NoNewline; Write-Host $msg }
function Write-Err     ($msg) { Write-Host "[ERROR] "   -ForegroundColor Red    -NoNewline; Write-Host $msg }

function Show-Help {
    Write-Host @"
================================
  Tabular Windows Build Script
================================

Usage: .\build_windows.ps1 [OPTIONS]

Options:
  -Arch x64|arm64|all   Target architecture (default: x64)
  -Deps                 Install rustup targets first
  -Clean                Run 'cargo clean' and clear dist\windows first
  -NoMsi                Skip .msi installer (zip + exe only)
  -Help                 Show this help message

MSI membutuhkan WiX Toolset v4+ (sekali saja):
  dotnet tool install --global wix

Examples:
  .\build_windows.ps1                    # Build x64: msi + zip + exe
  .\build_windows.ps1 -Arch all -Deps    # Install targets, build x64 + arm64
  .\build_windows.ps1 -Clean -NoMsi      # Clean, build x64 tanpa installer
"@
}

if ($Help) { Show-Help; exit 0 }

# --- Version dari Cargo.toml supaya sinkron -------------------------------
# [workspace.package] version bila ada, selain itu [package] version
# (`version.workspace = true` dan versi di tabel dependensi diabaikan).
$cargoToml = Join-Path $RepoRoot 'Cargo.toml'
$section = ''
$found = @{}
foreach ($line in Get-Content -Path $cargoToml) {
    $t = $line.Trim()
    if ($t -match '^\[([^\]]+)\]') { $section = $Matches[1] -replace '\s', ''; continue }
    if ($t -match '^version\s*=\s*"([^"]+)"' -and ($section -eq 'workspace.package' -or $section -eq 'package')) {
        if (-not $found.ContainsKey($section)) { $found[$section] = $Matches[1] }
    }
}
$Version = if ($found.ContainsKey('workspace.package')) { $found['workspace.package'] } else { $found['package'] }
if (-not $Version) {
    Write-Err "Tidak bisa membaca version dari Cargo.toml"
    exit 1
}

# --- Dependency check ------------------------------------------------------
Write-Info "Checking dependencies..."
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Write-Err "Cargo is not installed. Install Rust first: https://rustup.rs"
    exit 1
}
if (-not (Get-Command rustup -ErrorAction SilentlyContinue)) {
    Write-Err "rustup is not installed. Install Rust first: https://rustup.rs"
    exit 1
}
if (-not $NoMsi -and -not (Get-Command wix -ErrorAction SilentlyContinue)) {
    Write-Warn "WiX CLI not found - skipping .msi installer (zip + exe only)."
    Write-Warn "To build the installer, install WiX then re-run:"
    Write-Warn "  dotnet tool install --global wix"
    $NoMsi = $true
}
Write-Success "All dependencies are available!"

# --- Resolve targets -------------------------------------------------------
$targets = switch ($Arch) {
    'x64'   { @($TargetX64) }
    'arm64' { @($TargetArm) }
    'all'   { @($TargetX64, $TargetArm) }
}

# Check and auto-install missing targets
$installedTargets = rustup target list --installed
$missingTargets = $targets | Where-Object { $_ -notin $installedTargets }

if ($missingTargets) {
    Write-Info "Target Rust required but not installed: $($missingTargets -join ', ')"
    Write-Info "Installing rustup targets: $($missingTargets -join ', ')..."
    rustup target add $missingTargets
    if ($LASTEXITCODE -ne 0) {
        Write-Err "Failed to install rustup target(s): $($missingTargets -join ', ')"
        exit 1
    }
}

if ($Clean) {
    Write-Info "Cleaning previous builds..."
    cargo clean
    if (Test-Path $DistDir) { Remove-Item -Recurse -Force $DistDir }
}

New-Item -ItemType Directory -Force -Path $DistDir | Out-Null

# --- Build + package -------------------------------------------------------
Write-Info "Starting build for $AppName v$Version ($($targets -join ', '))"

$successfulBuilds = 0

foreach ($target in $targets) {
    $archName = if ($target -eq $TargetX64) { 'x86_64' } else { 'aarch64' }

    Write-Info "Building target: $target..."
    cargo build --release --target $target
    if ($LASTEXITCODE -ne 0) {
        if ($target -eq $TargetArm) {
            Write-Warn "Cross-compiling for ARM64 ($TargetArm) failed."
            Write-Warn "Reason: C dependencies (e.g., 'ring') require an ARM64 C compiler ('cl.exe' for ARM64 or LLVM 'clang')."
            Write-Warn "To enable ARM64 cross-compilation:"
            Write-Warn "  1. Install 'MSVC v143 - VS 2022 C++ ARM64 build tools' via Visual Studio Installer, OR"
            Write-Warn "  2. Install LLVM Clang and add it to PATH."
            
            if ($Arch -eq 'all') {
                Write-Warn "Skipping ARM64 build and continuing with available targets..."
                continue
            }
        }
        Write-Err "Build failed for $target"
        exit 1
    }

    $exeSrc = Join-Path $RepoRoot "target\$target\release\tabular.exe"
    if (-not (Test-Path $exeSrc)) {
        Write-Err "Binary not found: $exeSrc"
        exit 1
    }

    # --- Kemas artifact ---------------------------------------------------
    # PENTING: nama file harus cocok dengan PlatformInfo::matches() di src/self_update.rs
    #   ZIP portable : tabular-<ver>-windows-<arch>.zip  (berisi tabular.exe)
    #   MSI installer: Tabular-<ver>-windows-<arch>.msi  (diprioritaskan auto-update)
    #   EXE plain    : tabular-<arch>.exe               (untuk Makefile / testing)

    # Plain binary (untuk Makefile / script lain)
    $exePlain = Join-Path $DistDir "tabular-$archName.exe"
    Copy-Item $exeSrc $exePlain -Force

    # ZIP portable — ZIP berisi tabular.exe (bukan nama panjang)
    # auto_updater::find_exe_in_dir() mencari file *.exe di dalam ZIP
    $zipPath = Join-Path $DistDir "tabular-$Version-windows-$archName.zip"
    if (Test-Path $zipPath) { Remove-Item $zipPath -Force }
    # Buat salinan sementara bernama tabular.exe agar ZIP entry juga bernama tabular.exe
    $exeForZip = Join-Path $DistDir "tabular.exe"
    Copy-Item $exeSrc $exeForZip -Force
    Compress-Archive -Path $exeForZip -DestinationPath $zipPath
    Remove-Item $exeForZip -Force

    # MSI installer (WiX v4+)
    if (-not $NoMsi) {
        Write-Info "Building MSI installer for $archName..."
        $wixArch  = if ($archName -eq 'x86_64') { 'x64' } else { 'arm64' }
        $iconPath = Join-Path $RepoRoot 'assets\tabular.ico'
        $msiPath  = Join-Path $DistDir "$AppName-$Version-windows-$archName.msi"
        wix build (Join-Path $RepoRoot 'wix\main.wxs') `
            -arch $wixArch `
            -d "Version=$Version" `
            -d "ExePath=$exeSrc" `
            -d "IconPath=$iconPath" `
            -o $msiPath
        if ($LASTEXITCODE -ne 0) {
            Write-Err "MSI build failed for $archName"
            exit 1
        }
    }

    Write-Success "$archName build packaged."
    $successfulBuilds++
}

if ($successfulBuilds -eq 0) {
    Write-Err "No targets were built successfully."
    exit 1
}

# --- Show results -----------------------------------------------------------
Write-Host ""
Write-Success "Build completed successfully!"
Write-Host ""
Write-Info "Generated files:"
Get-ChildItem $DistDir -File | Where-Object { $_.Extension -in '.msi', '.zip', '.exe' } | ForEach-Object {
    $size = '{0:N1} MB' -f ($_.Length / 1MB)
    Write-Host "  [FILE] $($_.FullName) ($size)"
}
Write-Host ""
Write-Info "Ready for distribution!"
