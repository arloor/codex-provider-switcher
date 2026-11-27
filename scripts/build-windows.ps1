param(
    [string]$ExpectedVersion = "",
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $RepoRoot

if (-not $SkipBuild) {
    Write-Host "==> Building codex-provider-switcher (release)..." -ForegroundColor Cyan
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }
}

$ExePath = Join-Path $RepoRoot "target\release\codex-provider-switcher.exe"
if (-not (Test-Path $ExePath)) {
    throw "Release binary not found: $ExePath"
}

Write-Host "==> Verifying binary version output (-V and --version)..." -ForegroundColor Cyan
$ShortVersion = (& $ExePath -V | Select-Object -First 1).Trim()
if ($LASTEXITCODE -ne 0 -or -not $ShortVersion) {
    throw "Failed to run -V on $ExePath"
}
$LongVersion = (& $ExePath --version | Select-Object -First 1).Trim()
if ($LASTEXITCODE -ne 0 -or -not $LongVersion) {
    throw "Failed to run --version on $ExePath"
}
Write-Host "    -V        : $ShortVersion" -ForegroundColor Green
Write-Host "    --version : $LongVersion" -ForegroundColor Green

if ($ExpectedVersion -and ($ShortVersion -cne $ExpectedVersion)) {
    throw "Version mismatch: expected '$ExpectedVersion', got '$ShortVersion'"
}
$PkgVersion = if ($ExpectedVersion) { $ExpectedVersion } else { $ShortVersion }

$DistDir = Join-Path $RepoRoot "dist"
New-Item -ItemType Directory -Force -Path $DistDir | Out-Null

# 1. Portable ZIP
$PortableZip = Join-Path $DistDir "codex-provider-switcher-$PkgVersion-windows-x64.zip"
if (Test-Path $PortableZip) { Remove-Item -Force $PortableZip }
Compress-Archive -Path $ExePath, (Join-Path $RepoRoot "LICENSE"), (Join-Path $RepoRoot "README.md") -DestinationPath $PortableZip
Write-Host "==> Created portable archive: $PortableZip" -ForegroundColor Green

# 2. Inno Setup Installer (if ISCC.exe is installed)
$Iscc = $null
foreach ($candidate in @(
    (Get-Command iscc -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source -ErrorAction SilentlyContinue),
    "C:\Program Files (x86)\Inno Setup 6\ISCC.exe",
    "C:\Program Files\Inno Setup 6\ISCC.exe"
)) {
    if ($candidate -and (Test-Path $candidate)) {
        $Iscc = $candidate
        break
    }
}

if ($Iscc) {
    Write-Host "==> Building Inno Setup installer via $Iscc ..." -ForegroundColor Cyan
    & $Iscc "/DMyAppVersion=$PkgVersion" (Join-Path $RepoRoot "installer\codex-provider-switcher.iss")
    if ($LASTEXITCODE -ne 0) { throw "ISCC failed" }
    $SetupExe = Join-Path $DistDir "CodexProviderSwitcher-Setup-$PkgVersion-x64.exe"
    if (-not (Test-Path $SetupExe)) { throw "Expected installer not found: $SetupExe" }
    Write-Host "==> Created installer: $SetupExe" -ForegroundColor Green
} else {
    Write-Host "==> Inno Setup (ISCC.exe) not found; skipped Setup .exe generation." -ForegroundColor Yellow
}
