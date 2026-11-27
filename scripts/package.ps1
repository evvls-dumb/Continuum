param(
    [Parameter(Mandatory)]
    [ValidatePattern('^[a-z0-9_]+(-[a-z0-9_]+){2,3}$')]
    [string] $Target,
    [Parameter(Mandatory)]
    [ValidatePattern('^v[0-9]+\.[0-9]+\.[0-9]+(-[a-zA-Z0-9.-]+)?$')]
    [string] $Tag,
    [string] $BuildRoot = 'target'
)

$ErrorActionPreference = 'Stop'
$repo = (Get-Item -LiteralPath (Join-Path $PSScriptRoot '..')).FullName
$dist = Join-Path $repo 'dist'
$manifest = Get-Content -Raw -LiteralPath (Join-Path $repo 'Cargo.toml')
$version = [regex]::Match($manifest, '(?m)^version = "([^"]+)"').Groups[1].Value
if ($Tag -ne "v$version") { throw "Tag $Tag does not match Cargo package version $version" }

$isWindowsTarget = $Target.Contains('-windows-')
$binary = if ($isWindowsTarget) { 'continuum.exe' } else { 'continuum' }
$installer = if ($isWindowsTarget) { 'continuum-install.exe' } else { 'continuum-install' }
$build = Join-Path (Join-Path $BuildRoot $Target) 'release'
$files = @{
    $binary = (Get-Item -LiteralPath (Join-Path $build $binary)).FullName
    $installer = (Get-Item -LiteralPath (Join-Path $build $installer)).FullName
    'README.md' = Join-Path $repo 'README.md'
    'LICENSE' = Join-Path $repo 'LICENSE'
    'installation.md' = Join-Path $repo 'docs/installation.md'
}
$slug = "continuum-$Tag-$Target"
$archiveName = if ($isWindowsTarget) { "$slug.zip" } else { "$slug.tar.gz" }
$archive = Join-Path $dist $archiveName
if (Test-Path -LiteralPath $archive) { throw "Archive already exists at $archive" }
New-Item -ItemType Directory -Path $dist -Force | Out-Null
$stage = (New-Item -ItemType Directory -Path (Join-Path $dist ('.stage-' + [guid]::NewGuid()))).FullName
try {
    foreach ($name in $files.Keys) {
        Copy-Item -LiteralPath $files[$name] -Destination (Join-Path $stage $name)
    }
    if ($isWindowsTarget) {
        Compress-Archive -LiteralPath @($files.Keys | ForEach-Object { Join-Path $stage $_ }) -DestinationPath $archive
    } else {
        chmod 755 (Join-Path $stage $binary) (Join-Path $stage $installer)
        if ($LASTEXITCODE -ne 0) { throw "chmod failed with exit code $LASTEXITCODE" }
        tar -czf $archive -C $stage @($files.Keys)
        if ($LASTEXITCODE -ne 0) { throw "tar failed with exit code $LASTEXITCODE" }
    }
    $digest = (Get-FileHash -Algorithm SHA256 -LiteralPath $archive).Hash.ToLowerInvariant()
    Set-Content -LiteralPath "$archive.sha256" -Value "$digest  $archiveName" -Encoding ascii
    Write-Output $archive
} finally {
    foreach ($name in $files.Keys) {
        $item = Join-Path $stage $name
        if (Test-Path -LiteralPath $item) { Remove-Item -LiteralPath $item }
    }
    Remove-Item -LiteralPath $stage -Force
}
