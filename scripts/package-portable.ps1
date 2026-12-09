# Builds the portable Windows package: dist\litebrisk-ide-<version>-windows-x64.zip
# Usage (from the repository root): powershell -ExecutionPolicy Bypass -File scripts\package-portable.ps1 [-NoBuild] [-KeyFile <file>]
# The work is done by `cargo xtask package-portable` (xtask\src\package.rs); this keeps the old
# command working.
# With -KeyFile (or LITEBRISK_IDE_UPDATE_KEY_FILE set), the zip also gets its signed update manifest,
# dist\litebrisk-ide-<version>-windows-x64.zip.sig.json; without a key it is skipped with a warning.
# See "Signed update manifest" in docs\building.md.
param([switch]$NoBuild, [string]$KeyFile)
$root = Split-Path -Parent $PSScriptRoot
$xtaskArgs = @('xtask', 'package-portable')
if ($NoBuild) { $xtaskArgs += '--no-build' }
if ($KeyFile) { $env:LITEBRISK_IDE_UPDATE_KEY_FILE = (Resolve-Path $KeyFile).Path }
Push-Location $root
try { cargo @xtaskArgs } finally { Pop-Location }
exit $LASTEXITCODE
