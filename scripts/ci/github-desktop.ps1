$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '../..')
& ./scripts/build-desktop.ps1
if ($LASTEXITCODE -ne 0) { throw 'Desktop release build failed' }
foreach ($Path in @('target/release/cinlum.exe', 'target/release/licenses/velorra/LICENSE')) {
    if (!(Test-Path -LiteralPath $Path -PathType Leaf)) { throw "Missing release output: $Path" }
}
New-Item -ItemType Directory -Force target/ci-artifacts | Out-Null
New-Item -ItemType Directory -Force target/release/shaders | Out-Null
Copy-Item -Recurse -Force assets/shaders/* target/release/shaders/
Compress-Archive -Path target/release/cinlum.exe,target/release/licenses,target/release/shaders -DestinationPath target/ci-artifacts/Cinlum-Windows-x64-ci.zip -Force
