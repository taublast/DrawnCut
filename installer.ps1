# Builds DrawnCut in release and its Windows installer: dist-installer\drawncut-<version digits>-setup-winx64.exe (0.1.1: drawncut-011-setup-winx64.exe).
$ErrorActionPreference = "Stop"
Push-Location $PSScriptRoot
try {
    cargo build --release
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
    $version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
    & "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" /Q "/DVersion=$version" "/DShort=$($version -replace '\.','')" installer.iss
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
    Write-Host "installer: $PSScriptRoot\dist-installer\drawncut-$($version -replace '\.','')-setup-winx64.exe"
}
finally {
    Pop-Location
}
