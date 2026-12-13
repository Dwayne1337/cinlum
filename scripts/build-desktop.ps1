$ErrorActionPreference = "Stop"

$RootDir = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
Set-Location $RootDir

# Preserve the stamped identity when rebuilding an extracted source release.
$StampPath = Join-Path $RootDir "release-version.json"
if (Test-Path -LiteralPath $StampPath -PathType Leaf) {
    python "$RootDir\scripts\version.py" check
    if ($LASTEXITCODE -ne 0) { throw "Release version stamp is inconsistent" }
    $Stamp = Get-Content -LiteralPath $StampPath -Raw | ConvertFrom-Json
    if (-not $env:CINLUM_BUILD_COMMIT) { $env:CINLUM_BUILD_COMMIT = [string]$Stamp.commit }
    if (-not $env:CINLUM_BUILD_NUMBER) { $env:CINLUM_BUILD_NUMBER = [string]$Stamp.build }
    if (-not $env:CINLUM_BUILD_CHANNEL) { $env:CINLUM_BUILD_CHANNEL = [string]$Stamp.channel }
}

Write-Host "==> Building Cinlum Desktop (Windows Rust + native GPUI release)..."
cargo build --workspace --bin cinlum --release --locked
if ($LASTEXITCODE -ne 0) { throw "Cargo build failed with exit code $LASTEXITCODE" }

$TargetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $RootDir "target" }
# Cargo runs at the repository root. .NET file APIs use the process directory.
if (-not [System.IO.Path]::IsPathRooted($TargetDir)) {
    $TargetDir = Join-Path $RootDir $TargetDir
}
$BinaryPath = Join-Path $TargetDir "release\cinlum.exe"
$BinaryText = [System.Text.Encoding]::ASCII.GetString([System.IO.File]::ReadAllBytes($BinaryPath))
foreach ($Marker in @("VELORRA_DEBUG_DIR", "VELORRA_BACKGROUND", "VELORRA_WINDOW_SIZE", "command.json", "response.json", "state.json", "Unknown cinlum debug action")) {
    if ($BinaryText.Contains($Marker)) {
        throw "Packaged Cinlum binary ($BinaryPath) contains forbidden debug-bridge marker: $Marker"
    }
}

$MetadataJson = cargo metadata --locked --format-version 1
if ($LASTEXITCODE -ne 0) { throw "Cargo metadata failed with exit code $LASTEXITCODE" }
$Metadata = ($MetadataJson -join "`n") | ConvertFrom-Json
$VelorraPackages = @($Metadata.packages | Where-Object { $_.name -eq "velorra" })
if ($VelorraPackages.Count -ne 1) { throw "Expected exactly one resolved Velorra dependency for packaging" }
$VelorraRoot = Split-Path -Parent $VelorraPackages[0].manifest_path
$NoticeFiles = @("LICENSE", "COPYRIGHT", "THIRD_PARTY_NOTICES.md")
foreach ($Name in $NoticeFiles) {
    if (-not (Test-Path -LiteralPath (Join-Path $VelorraRoot $Name) -PathType Leaf)) {
        throw "Missing required Velorra notice: $Name"
    }
}
$LicenseSource = Join-Path $VelorraRoot "licenses"
if (-not (Test-Path -LiteralPath $LicenseSource -PathType Container)) {
    throw "Missing required Velorra license directory"
}
$Notices = Join-Path (Split-Path -Parent $BinaryPath) "licenses\velorra"
New-Item -ItemType Directory -Force -Path $Notices | Out-Null
foreach ($Name in $NoticeFiles) {
    Copy-Item -LiteralPath (Join-Path $VelorraRoot $Name) -Destination (Join-Path $Notices $Name) -Force
}
Copy-Item -LiteralPath $LicenseSource -Destination $Notices -Recurse -Force

Copy-Item -LiteralPath "$RootDir\assets\typography\licenses\Inter-OFL.txt" -Destination (Split-Path -Parent $Notices) -Force
python "$RootDir\scripts\credits.py" --bundle (Split-Path -Parent $Notices)
if ($LASTEXITCODE -ne 0) { throw "Project and dependency notice verification failed with exit code $LASTEXITCODE" }

Write-Host "==> Windows desktop binary ready: $BinaryPath"
Write-Host "    Include the licenses directory with the distributed executable."
Write-Host "    Place libmpv-2.dll beside cinlum.exe (or set CINLUM_LIBMPV_PATH) for native playback."
