# The browser trimmer: dist\ holds the page, DrawnCut.js / .wasm, the assets, trim.js,
# Mediabunny and drawnui_host.js. Serve dist\ over http.
$ErrorActionPreference = "Stop"
Push-Location $PSScriptRoot
try {
    if (-not (Get-Command em++ -ErrorAction SilentlyContinue)) { & C:\Dev\Tools\emsdk\emsdk_env.ps1 | Out-Null }
    cargo build --release --target wasm32-unknown-emscripten
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
    $built = "target\wasm32-unknown-emscripten\release"
    New-Item -ItemType Directory -Force dist | Out-Null
    Copy-Item "$built\DrawnCut.js", "$built\DrawnCut.wasm" dist -Force
    Copy-Item web\* dist -Recurse -Force -Exclude site.py, site-i18n.json
    Copy-Item assets dist -Recurse -Force
    # The pages in every language (dist\index.html, dist\de\index.html ...).
    python web\site.py dist
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
    # The page script of the drawnui version this build linked: it and the wasm speak one protocol.
    $drawnui = (cargo metadata --format-version 1 | ConvertFrom-Json).packages | Where-Object name -eq "drawnui"
    Copy-Item (Join-Path (Split-Path $drawnui.manifest_path) "web\drawnui_host.js") dist -Force
    Write-Host "web build: $PSScriptRoot\dist"
}
finally {
    Pop-Location
}
