# Makes the update-signing key (unless the file exists already) and puts its public key into
# UPDATE_PUBLIC_KEYS in crates/brisk-update/src/lib.rs, replacing the placeholder or the keys
# there. The key file is the secret: keep it out of the repository and back it up.
# Usage (from the repository root): powershell -ExecutionPolicy Bypass -File scripts\set-update-key.ps1 [-KeyFile <path>]
# The default key file is %USERPROFILE%\.brisk-keys\brisk-update.key.
param([string]$KeyFile = (Join-Path $env:USERPROFILE ".brisk-keys\brisk-update.key"))
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    $KeyFile = [IO.Path]::GetFullPath($KeyFile)
    if ($KeyFile.StartsWith($root, [StringComparison]::OrdinalIgnoreCase)) { throw "keep the key file out of the repository: $KeyFile" }
    New-Item -ItemType Directory -Force (Split-Path $KeyFile) | Out-Null
    if (Test-Path $KeyFile) {
        "Using the existing key $KeyFile"
    } else {
        cargo run -q -p brisk-update --example update-sign -- keygen $KeyFile
        if ($LASTEXITCODE -ne 0) { throw "keygen failed" }
    }
    $public = (cargo run -q -p brisk-update --example update-sign -- pubkey $KeyFile | Select-Object -Last 1).Trim()
    if ($LASTEXITCODE -ne 0 -or $public -notmatch '^[0-9a-f]{64}$') { throw "could not read the public key of $KeyFile" }

    $lib = Join-Path $root 'crates\brisk-update\src\lib.rs'
    $text = [IO.File]::ReadAllText($lib)
    $pattern = 'pub const UPDATE_PUBLIC_KEYS: &\[&str\] = &\[[^\]]*\];'
    if ($text -notmatch $pattern) { throw "UPDATE_PUBLIC_KEYS not found in $lib" }
    $line = 'pub const UPDATE_PUBLIC_KEYS: &[&str] = &["' + $public + '"];'
    [IO.File]::WriteAllText($lib, [regex]::Replace($text, $pattern, { param($m) $line }))
    "Public key $public is now in crates\brisk-update\src\lib.rs"

    cargo test -q -p brisk-update
    if ($LASTEXITCODE -ne 0) { throw "brisk-update tests failed" }
    "Done. Commit crates\brisk-update\src\lib.rs; back up $KeyFile (it is the only copy)."
} finally {
    Pop-Location
}
