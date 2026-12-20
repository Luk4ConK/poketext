# Native tools write progress to stderr; rely on $LASTEXITCODE instead of terminating on it.
$ErrorActionPreference = 'Continue'
$desktopRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
$appRoot = Join-Path $desktopRoot 'app'
$targetRoot = Join-Path $desktopRoot 'target-app'
$distRoot = Join-Path $desktopRoot 'dist'
$env:PATH = (Join-Path $env:USERPROFILE '.cargo\bin') + ';' + $env:PATH

Push-Location $appRoot
try {
  $env:CARGO_TARGET_DIR = $targetRoot
  node scripts/make-icons.mjs
  if ($LASTEXITCODE -ne 0) { throw 'Icon generation failed.' }
  $cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
  if (-not (Test-Path (Join-Path $env:USERPROFILE '.cargo\bin\cargo-tauri.exe'))) {
    & $cargo install tauri-cli --version '^2.0.0' --locked
    if ($LASTEXITCODE -ne 0) { throw 'Could not install the Tauri CLI.' }
  }
  & $cargo tauri build --bundles nsis
  if ($LASTEXITCODE -ne 0) { throw 'Tauri release build or NSIS bundling failed.' }
  New-Item -ItemType Directory -Force $distRoot | Out-Null
  $installerDir = Join-Path $targetRoot 'release\bundle\nsis'
  $installer = Get-ChildItem -LiteralPath $installerDir -Filter '*.exe' -File | Sort-Object LastWriteTime -Descending | Select-Object -First 1
  if (-not $installer) { throw "No NSIS installer found in $installerDir" }
  Copy-Item -LiteralPath $installer.FullName -Destination (Join-Path $distRoot $installer.Name) -Force
  Write-Host "Installer copied to $distRoot\$($installer.Name)"
} finally {
  Pop-Location
}
