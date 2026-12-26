# Builds DrawnCut in release and its Windows installer: dist-installer\drawncut-<version digits>-setup-winx64.exe (0.1.1: drawncut-011-setup-winx64.exe).
$ErrorActionPreference = "Stop"
Push-Location $PSScriptRoot
try {
    cargo build --release
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
    # The Microsoft C++ runtime goes beside DrawnCut.exe: a PC without it cannot start the app (0xC0000135).
    $crtNames = "msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"
    $crt = Get-ChildItem "$env:ProgramFiles\Microsoft Visual Studio\*\*\VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT" -Directory -ErrorAction SilentlyContinue |
        Sort-Object { [version]$_.Parent.Parent.Name } -Descending | Select-Object -First 1
    if (-not $crt) { throw "Visual Studio C++ redist folder not found (VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT)" }
    foreach ($n in $crtNames) { if (-not (Test-Path (Join-Path $crt.FullName $n))) { throw "$n missing in $($crt.FullName)" } }
    Write-Host "runtime: $($crt.FullName)"
    $version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
    & "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" /Q "/DVersion=$version" "/DShort=$($version -replace '\.','')" "/DCrt=$($crt.FullName)" installer.iss
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
    Write-Host "installer: $PSScriptRoot\dist-installer\drawncut-$($version -replace '\.','')-setup-winx64.exe"
}
finally {
    Pop-Location
}
