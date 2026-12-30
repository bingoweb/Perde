param([switch]$Hizli)
# Perde full gate. Success line: Hepsi geçti.
# Fast inner loop: pwsh -NoProfile -File scripts/kapi.ps1 -Hizli (skips clippy only).
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$OutputEncoding = [Text.UTF8Encoding]::new($false)
$root = Split-Path -Parent $PSScriptRoot
Set-Location -LiteralPath $root

# aws-lc-sys must build with the MSVC toolchain: a `CC` pointing at mingw gcc breaks the link on Windows.
$env:CC = $null
Write-Host '== cargo fmt --check'
cargo fmt --all -- --check
if ($LASTEXITCODE -ne 0) { Write-Host "cargo fmt --check: failed (exit $LASTEXITCODE)"; exit $LASTEXITCODE }

if (-not $Hizli) {
    Write-Host '== cargo clippy'
    cargo clippy --locked --workspace --all-targets -- -D warnings
    if ($LASTEXITCODE -ne 0) { Write-Host "cargo clippy: failed (exit $LASTEXITCODE)"; exit $LASTEXITCODE }
}

Write-Host '== cargo test'
cargo test --locked --workspace
if ($LASTEXITCODE -ne 0) { Write-Host "cargo test: failed (exit $LASTEXITCODE)"; exit $LASTEXITCODE }

Write-Host '== modern-tara'
pwsh -NoProfile -File (Join-Path $PSScriptRoot 'modern-gate.ps1')
if ($LASTEXITCODE -ne 0) { Write-Host "modern-tara: failed (exit $LASTEXITCODE)"; exit $LASTEXITCODE }

Write-Host 'Hepsi geçti.'

