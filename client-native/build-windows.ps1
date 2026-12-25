# Run from a Windows x64 Developer PowerShell with Rust, MSVC, CMake and NASM.
$ErrorActionPreference = 'Stop'
$target = 'x86_64-pc-windows-msvc'
function Invoke-PuffCargo {
    & cargo @args
    if ($LASTEXITCODE -ne 0) { throw "cargo failed ($LASTEXITCODE)" }
}
$previousPolicy = $env:CMAKE_POLICY_VERSION_MINIMUM
$previousStatic = $env:OPUS_STATIC
Push-Location $PSScriptRoot
try {
    $env:CMAKE_POLICY_VERSION_MINIMUM = '3.5'
    $env:OPUS_STATIC = '1'
    Invoke-PuffCargo test --release --locked --target $target
    Invoke-PuffCargo build --release --locked --target $target
    $metadata = cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Missing Cargo metadata' }
    $binary = Join-Path $metadata.target_directory "$target\release\puff.exe"
    $help = & $binary --help | Out-String
    if ($LASTEXITCODE -ne 0 -or $help -notmatch 'Puff native voice') { throw 'Windows startup check failed' }
    Write-Output $help
    Get-FileHash -Algorithm SHA256 $binary | Format-List
} finally {
    Pop-Location
    $env:CMAKE_POLICY_VERSION_MINIMUM = $previousPolicy
    $env:OPUS_STATIC = $previousStatic
}
