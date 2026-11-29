# SPDX-License-Identifier: Apache-2.0
# Print the linker inputs for the shared Rust adapter check and F5 C ABI.
param([Parameter(Mandatory)][string]$VsDevCmd)
$ErrorActionPreference = 'Stop'
$cargo = (Get-Command cargo -CommandType Application -ErrorAction Stop).Source
$crate = Join-Path (Split-Path -Parent $PSScriptRoot) 'rust\f5-target'
$manifest = Join-Path $crate 'Cargo.toml'
$target = Join-Path $crate 'target'
$triple = 'x86_64-pc-windows-msvc'
$library = Join-Path $target "$triple\release\f5_target.lib"
$oldFlags = $env:RUSTFLAGS
try {
    # Native callers and the SDK use the static MSVC runtime.
    $env:RUSTFLAGS = (($oldFlags, '-C target-feature=+crt-static') -join ' ').Trim()
    $command = "call `"$VsDevCmd`" -arch=x64 -no_logo >nul 2>&1 && " +
               "`"$cargo`" build --manifest-path `"$manifest`" --lib --release --locked --features nd-probe " +
               "--target $triple --target-dir `"$target`""
    & cmd.exe /d /c $command | Out-Host
    if ($LASTEXITCODE -ne 0 -or !(Test-Path -LiteralPath $library -PathType Leaf)) {
        throw "Rust adapter build failed (rc=$LASTEXITCODE). Expected $library"
    }
} finally {
    if ($null -eq $oldFlags) { Remove-Item Env:RUSTFLAGS -ErrorAction SilentlyContinue }
    else { $env:RUSTFLAGS = $oldFlags }
}
"`"$library`" bcrypt.lib ntdll.lib userenv.lib synchronization.lib"
