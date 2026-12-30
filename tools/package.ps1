# Run after prepare-installer.ps1. The channel is fixed in the resulting executable.
[CmdletBinding()]
param(
    [ValidateRange(1, 2147483647)][int]$GameBananaToolId,
    [string]$Compiler = "$env:LOCALAPPDATA/Programs/Inno Setup 6/ISCC.exe"
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$channel = if ($GameBananaToolId) { 'GameBanana' } else { 'GitHub' }
$oldFlags = $env:RUSTFLAGS
$oldId = $env:MODSTATION_GB_TOOL_ID
Push-Location $root
try {
    if ($env:CARGO_ENCODED_RUSTFLAGS) { throw 'Clear CARGO_ENCODED_RUSTFLAGS before packaging.' }
    $env:MODSTATION_GB_TOOL_ID = if ($GameBananaToolId) { "$GameBananaToolId" } else { $null }
    $paths = @("--remap-path-prefix=$HOME=/builder", "--remap-path-prefix=$($HOME.Replace([char]92,[char]47))=/builder")
    if ($HOME.Contains(' ')) {
        $env:CARGO_ENCODED_RUSTFLAGS = $paths -join [char]31
    } else {
        $env:RUSTFLAGS = $paths -join ' '
    }
    $out = Join-Path $root "dist/$channel"
    New-Item -ItemType Directory -Force -Path $out | Out-Null
    $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
    cargo build --locked --release --target-dir $target
    if ($LASTEXITCODE) { throw 'Cargo build failed.' }
    $exe = Join-Path $out 'ModStation.exe'
    Copy-Item -LiteralPath "$target/release/ModStation.exe" -Destination $exe -Force
    $data = [IO.File]::ReadAllBytes($exe)
    foreach ($encoding in @([Text.Encoding]::UTF8, [Text.Encoding]::Unicode)) {
        $needle = [Text.Encoding]::ASCII.GetString($encoding.GetBytes($HOME))
        if ([Text.Encoding]::ASCII.GetString($data).IndexOf($needle, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
            throw 'Local profile path detected in executable. Do not distribute.'
        }
    }
    & $Compiler "/DBuildDir=$out" "/O$out" 'ModStation.iss'
    if ($LASTEXITCODE) { throw 'Installer build failed.' }
    $setup = Join-Path $out 'ModStation-Setup.exe'
    $hash = (Get-FileHash -LiteralPath $setup -Algorithm SHA256).Hash.ToLowerInvariant()
    Set-Content -LiteralPath "$setup.sha256" -Encoding ASCII -Value "$hash  ModStation-Setup.exe"
    if ($GameBananaToolId) {
        Compress-Archive -LiteralPath $setup -DestinationPath "$out/ModStation.zip" -Force
        Set-Content -LiteralPath "$out/description.txt" -Encoding ASCII -Value "sha256:$hash"
    }
    Write-Output "Built $channel in $out"
} finally {
    $env:RUSTFLAGS = $oldFlags
    $env:CARGO_ENCODED_RUSTFLAGS = $null
    $env:MODSTATION_GB_TOOL_ID = $oldId
    Pop-Location
}
