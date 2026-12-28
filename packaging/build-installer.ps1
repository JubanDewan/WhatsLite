# Builds WhatsLite-Setup-1.0.0.exe into zaplite\dist\ (per-user Windows GUI installer)
$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $PSScriptRoot
$installerDir = Join-Path $root "installer"
$distDir = Join-Path $root "dist"

Write-Host "[1/3] Memastikan target\release\whatslite.exe sudah terbaru..."
Push-Location $root
cargo build --release
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Pop-Location

Write-Host "[2/3] Membangun whatslite-uninstall.exe..."
Push-Location $installerDir
cargo build --release --bin whatslite-uninstall
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "[3/3] Mengompres payload & membangun WhatsLite-Setup-1.0.0.exe..."
cargo build --release --bin whatslite-setup --features embed-payload
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Pop-Location

New-Item -ItemType Directory -Force -Path $distDir | Out-Null
$outExe = Join-Path $distDir "WhatsLite-Setup-1.0.0.exe"
Copy-Item -Force (Join-Path $installerDir "target\release\whatslite-setup.exe") $outExe

$info = Get-Item $outExe
$hash = (Get-FileHash $outExe -Algorithm SHA256).Hash
Write-Host ("Selesai: {0} ({1:N2} MB)" -f $outExe, ($info.Length / 1MB))
Write-Host ("SHA256 : {0}" -f $hash)
