# Builds DrawnCut in release and its Windows installer: dist-installer\drawncut-<version>-windows-x64-setup.exe.
$ErrorActionPreference = "Stop"
Push-Location $PSScriptRoot
try {
    cargo build --release
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
    $version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
    & "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" /Q "/DVersion=$version" installer.iss
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
    Write-Host "installer: $PSScriptRoot\dist-installer\drawncut-$version-windows-x64-setup.exe"
}
finally {
    Pop-Location
}
