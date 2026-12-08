param()
$ErrorActionPreference = 'Stop'
$version = '26.9.9'
$sha256 = '244deaba2098c2964e49bba90df3707777e5f5f428a82d2f29604015f24beec2'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
$runtimeRoot = Join-Path $root 'src-tauri/runtime'
$xrayDir = Join-Path $runtimeRoot 'xray'
$driversDir = Join-Path $runtimeRoot 'drivers'
$licensesDir = Join-Path $runtimeRoot 'licenses'
$cache = Join-Path $root 'artifacts/core-download'

New-Item -ItemType Directory -Force -Path $xrayDir, $driversDir, $licensesDir, $cache | Out-Null

$archive = Join-Path $cache 'Xray-windows-64.zip'
if (!(Test-Path -LiteralPath $archive)) {
    Invoke-WebRequest "https://github.com/XTLS/Xray-core/releases/download/v$version/Xray-windows-64.zip" -OutFile $archive -UseBasicParsing
}
if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant() -ne $sha256) {
    throw 'Xray archive integrity verification failed'
}

Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [IO.Compression.ZipFile]::OpenRead($archive)
try {
    # Extract xray.exe
    $xrayEntry = $zip.Entries | Where-Object FullName -eq 'xray.exe'
    if ($xrayEntry) {
        [IO.Compression.ZipFileExtensions]::ExtractToFile($xrayEntry, (Join-Path $xrayDir 'xray.exe'), $true)
    }

    # Extract wintun.dll into runtime/drivers/
    $wintunEntry = $zip.Entries | Where-Object FullName -eq 'wintun.dll'
    if ($wintunEntry) {
        [IO.Compression.ZipFileExtensions]::ExtractToFile($wintunEntry, (Join-Path $driversDir 'wintun.dll'), $true)
    }

    # Extract LICENSE into runtime/licenses/xray.txt
    $licenseEntry = $zip.Entries | Where-Object FullName -eq 'LICENSE'
    if ($licenseEntry) {
        [IO.Compression.ZipFileExtensions]::ExtractToFile($licenseEntry, (Join-Path $licensesDir 'xray.txt'), $true)
    }
} finally {
    $zip.Dispose()
}

# Russian GeoIP and GeoSite databases are committed in src-tauri/runtime/xray:
# geoip.dat as released by runetfreedom/russia-v2ray-rules-dat 202612080432
# (sha256 c85eff99...) and geosite.dat from the same release (sha256 f3990c61...)
# without its oversized categories, written by src-tauri/build/strip-geosite.py.
$geoFiles = @{
    'geoip.dat'   = 'c85eff994bec05525cbced5268fa35c5fc56d10e5a6afb72b5304742c4fa080e'
    'geosite.dat' = 'a51c4a22306e768985e8f62e5739ad900e97027aeda96bf846dad530ce3ad32b'
}
foreach ($geoName in $geoFiles.Keys) {
    $geoPath = Join-Path $xrayDir $geoName
    if (!(Test-Path -LiteralPath $geoPath) -or ((Get-FileHash -LiteralPath $geoPath -Algorithm SHA256).Hash.ToLowerInvariant() -ne $geoFiles[$geoName])) {
        throw "Integrity verification failed for $geoName"
    }
}

$binary = Join-Path $xrayDir 'xray.exe'
if (!(Test-Path -LiteralPath $binary)) { throw 'Missing verified Xray executable' }

$manifest = @{
    version = $version
    architecture = 'x86_64'
    archiveSha256 = $sha256
    files = @{
        'xray.exe'   = (Get-FileHash -LiteralPath (Join-Path $xrayDir 'xray.exe') -Algorithm SHA256).Hash.ToLowerInvariant()
        'geoip.dat'  = (Get-FileHash -LiteralPath (Join-Path $xrayDir 'geoip.dat') -Algorithm SHA256).Hash.ToLowerInvariant()
        'geosite.dat'= (Get-FileHash -LiteralPath (Join-Path $xrayDir 'geosite.dat') -Algorithm SHA256).Hash.ToLowerInvariant()
        'wintun.dll' = (Get-FileHash -LiteralPath (Join-Path $driversDir 'wintun.dll') -Algorithm SHA256).Hash.ToLowerInvariant()
        'xray.txt'   = (Get-FileHash -LiteralPath (Join-Path $licensesDir 'xray.txt') -Algorithm SHA256).Hash.ToLowerInvariant()
    }
}

$json = $manifest | ConvertTo-Json -Depth 4
[IO.File]::WriteAllText((Join-Path $xrayDir 'manifest.json'), $json, [Text.UTF8Encoding]::new($false))

# Clean up legacy resources/core folder if it exists
$legacyCore = Join-Path $root 'src-tauri/resources/core'
if (Test-Path -LiteralPath $legacyCore) {
    Remove-Item -LiteralPath $legacyCore -Recurse -Force
}
$legacyResources = Join-Path $root 'src-tauri/resources'
if ((Test-Path -LiteralPath $legacyResources) -and (Get-ChildItem -LiteralPath $legacyResources).Count -eq 0) {
    Remove-Item -LiteralPath $legacyResources -Force
}

Write-Output "Verified Xray $version (x86_64) prepared in $runtimeRoot."
