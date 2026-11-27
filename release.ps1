# Builds a release of Folio and packs it as Folio-<versie>-windows.zip.
#
# Gebruik:
#   1. Verhoog "version" in Cargo.toml (bijv. 0.3.0 -> 0.3.1).
#   2. powershell -ExecutionPolicy Bypass -File .\release.ps1
#   3. Maak op GitHub een release met tag v<versie> en upload de zip (zie de uitvoer).

$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

$cargoToml = Get-Content Cargo.toml -Raw
if ($cargoToml -notmatch '(?m)^version\s*=\s*"([^"]+)"') { throw 'Geen version gevonden in Cargo.toml' }
$version = $Matches[1]
Write-Host "Folio $version bouwen..." -ForegroundColor Cyan

$cargo = (Get-Command cargo -ErrorAction SilentlyContinue).Source
if (-not $cargo) { $cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe' }
& $cargo build --release
if ($LASTEXITCODE -ne 0) { throw 'cargo build is mislukt' }

# dist/ bijwerken
New-Item -ItemType Directory -Force dist | Out-Null
Copy-Item target\release\folio.exe dist\Folio.exe -Force
if (-not (Test-Path dist\pdfium.dll)) { Copy-Item assets\pdfium\pdfium.dll dist\pdfium.dll }
if (-not (Test-Path dist\assets\dict)) {
    New-Item -ItemType Directory -Force dist\assets\dict | Out-Null
    Copy-Item assets\dict\* dist\assets\dict\
}
if (Test-Path dist\LEESMIJ.txt) {
    $readme = Get-Content dist\LEESMIJ.txt -Raw -Encoding UTF8
    $readme = $readme -replace '^Folio \S+', "Folio $version"
    [IO.File]::WriteAllText((Resolve-Path dist\LEESMIJ.txt), $readme, (New-Object Text.UTF8Encoding $false))
}

# Zip maken. tar.exe (in Windows 10/11) schrijft paden met '/', zoals het hoort.
$zip = "Folio-$version-windows.zip"
if (Test-Path $zip) { Remove-Item $zip }
$items = Get-ChildItem dist | ForEach-Object { $_.Name }
& tar.exe -a -c -f $zip -C dist @items
if ($LASTEXITCODE -ne 0) { throw 'zip maken is mislukt' }

$size = [math]::Round((Get-Item $zip).Length / 1MB, 1)
Write-Host ""
Write-Host "Klaar: $zip ($size MB)" -ForegroundColor Green
Write-Host ""
Write-Host "Publiceren op GitHub:"
Write-Host "  1. Ga naar je repo -> Releases -> 'Draft a new release'"
Write-Host "  2. Tag: v$version   (precies zo, met de v)"
Write-Host "  3. Titel: Folio $version, en schrijf bij de beschrijving wat er nieuw is"
Write-Host "     (dat ziet je testpersoon in de updatemelding)"
Write-Host "  4. Sleep $zip naar 'Attach binaries' en klik 'Publish release'"
Write-Host "     (geen 'pre-release' aanvinken, die worden overgeslagen)"
