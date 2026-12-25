# Run from a Windows x64 Developer PowerShell with Rust, MSVC, CMake and NASM.
$ErrorActionPreference = 'Stop'
$target = 'x86_64-pc-windows-msvc'
function Invoke-PuffCargo {
    & cargo @args
    if ($LASTEXITCODE -ne 0) { throw "cargo failed ($LASTEXITCODE)" }
}
$previousPolicy = $env:CMAKE_POLICY_VERSION_MINIMUM
$previousStatic = $env:OPUS_STATIC
$previousJobs = $env:CARGO_BUILD_JOBS
$previousReuse = $env:MSBUILDDISABLENODEREUSE
Push-Location $PSScriptRoot
try {
    $env:CMAKE_POLICY_VERSION_MINIMUM = '3.5'
    $env:OPUS_STATIC = '1'
    # Avoid parallel MSBuild hangs while building bundled Opus.
    $env:CARGO_BUILD_JOBS = '1'
    $env:MSBUILDDISABLENODEREUSE = '1'
    Invoke-PuffCargo test --release --locked --target $target
    Invoke-PuffCargo build --release --locked --target $target
    $metadata = cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Missing Cargo metadata' }
    $binary = Join-Path $metadata.target_directory "$target\release\puff.exe"
    $version = ($metadata.packages | Where-Object name -eq 'puff-native').version
    $reported = (& $binary --version | Out-String).Trim()
    $info = (Get-Item $binary).VersionInfo
    if ($LASTEXITCODE -ne 0 -or $reported -ne "Puff v$version" -or $info.ProductVersion -ne $version -or $info.FileVersion -ne $version) {
        throw 'Client version mismatch'
    }
    Write-Output $reported
    $imports = & dumpbin.exe /nologo /dependents $binary
    if ($LASTEXITCODE -ne 0 -or ($imports -match '(VCRUNTIME|MSVCP|CONCRT)\d+.*\.dll|api-ms-win-crt-|ucrtbase\.dll')) {
        throw 'Cannot verify static CRT linkage. Check dumpbin and Rust flag overrides.'
    }
    $help = & $binary --help | Out-String
    if ($LASTEXITCODE -ne 0 -or $help -notmatch 'Puff native voice') { throw 'Windows startup check failed' }
    Write-Output $help
    Get-FileHash -Algorithm SHA256 $binary | Format-List
} finally {
    $env:CARGO_BUILD_JOBS = $previousJobs
    $env:MSBUILDDISABLENODEREUSE = $previousReuse
    Pop-Location
    $env:CMAKE_POLICY_VERSION_MINIMUM = $previousPolicy
    $env:OPUS_STATIC = $previousStatic
}
