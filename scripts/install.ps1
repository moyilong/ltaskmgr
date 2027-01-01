[CmdletBinding()]
param(
    [string]$Version = 'latest',
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA 'Programs/ltaskmgr')
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'Continue'
Set-StrictMode -Version Latest
if ($env:OS -ne 'Windows_NT') { throw 'Use install.sh on Linux/macOS.' }
$arch = $env:PROCESSOR_ARCHITEW6432
if (!$arch) { $arch = $env:PROCESSOR_ARCHITECTURE }
if ($arch -ne 'AMD64') { throw "Unsupported Windows architecture: $arch" }
if ([string]::IsNullOrWhiteSpace($InstallDir)) { throw 'Install directory is empty' }
$InstallDir = [IO.Path]::GetFullPath($InstallDir)
$repo = 'https://github.com/moyilong/ltaskmgr'
if ($Version -eq 'latest') {
    $release = Invoke-RestMethod -Uri 'https://api.github.com/repos/moyilong/ltaskmgr/releases/latest'
    $Version = $release.tag_name
}
$Version = $Version -replace '^v', ''
if ($Version -notmatch '^\d+\.\d+\.\d+(?:-[0-9A-Za-z]+(?:[.-][0-9A-Za-z]+)*)?$') {
    throw "Invalid version: $Version"
}
$tag = "v$Version"
$name = "ltaskmgr-$tag-x86_64-pc-windows-msvc"
$archive = "$name.zip"
$base = "$repo/releases/download/$tag"
$work = Join-Path ([IO.Path]::GetTempPath()) "ltaskmgr-$([Guid]::NewGuid().ToString('N'))"
$staged = $null
try {
    [IO.Directory]::CreateDirectory($work) | Out-Null
    Write-Host "Downloading $archive"
    Write-Progress -Activity "Install $tag" -Status 'Downloading checksums' -PercentComplete 10
    Invoke-WebRequest -UseBasicParsing -Uri "$base/SHA256SUMS.txt" -OutFile (Join-Path $work 'SHA256SUMS.txt')
    $zipPath = Join-Path $work $archive
    Write-Progress -Activity "Install $tag" -Status "Downloading $archive" -PercentComplete 25
    Invoke-WebRequest -UseBasicParsing -Uri "$base/$archive" -OutFile $zipPath
    Write-Progress -Activity "Install $tag" -Status 'Verifying SHA256' -PercentComplete 75
    $pattern = '^([0-9a-fA-F]{64})\s+\*?' + [regex]::Escape($archive) + '$'
    $checksums = @(Get-Content -LiteralPath (Join-Path $work 'SHA256SUMS.txt') | ForEach-Object {
        if ($_ -match $pattern) { $Matches[1] }
    })
    if ($checksums.Count -ne 1) { throw 'Missing or ambiguous SHA256 checksum' }
    if ((Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash -ne $checksums[0]) {
        throw 'SHA256 mismatch; installation cancelled'
    }
    Write-Progress -Activity "Install $tag" -Status 'Extracting and installing' -PercentComplete 85
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [IO.Compression.ZipFile]::OpenRead($zipPath)
    try {
        $entries = @($zip.Entries | Where-Object { $_.FullName.Replace('\', '/') -ceq "$name/ltaskmgr.exe" })
        if ($entries.Count -ne 1 -or $entries[0].Length -eq 0) { throw 'Archive contains no unique nonempty CLI' }
        [IO.Directory]::CreateDirectory($InstallDir) | Out-Null
        $destination = Join-Path $InstallDir 'ltaskmgr.exe'
        if (Test-Path -LiteralPath $destination) {
            $item = Get-Item -LiteralPath $destination -Force
            if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                throw 'Destination is a link or directory'
            }
        }
        $staged = Join-Path $InstallDir ".ltaskmgr-$([Guid]::NewGuid().ToString('N')).tmp"
        $source = $entries[0].Open()
        try {
            $output = [IO.File]::Open($staged, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write)
            try { $source.CopyTo($output) } finally { $output.Dispose() }
        } finally { $source.Dispose() }
        if ([IO.File]::Exists($destination)) {
            $backup = Join-Path $InstallDir ".ltaskmgr-$([Guid]::NewGuid().ToString('N')).bak"
            [IO.File]::Replace($staged, $destination, $backup)
            [IO.File]::Delete($backup)
        } else {
            [IO.File]::Move($staged, $destination)
        }
        $staged = $null
    } finally { $zip.Dispose() }
    Write-Progress -Activity "Install $tag" -Status 'Complete' -PercentComplete 100
    Write-Host "Installed $tag to $destination"
    if (($env:PATH -split ';') -notcontains $InstallDir) {
        Write-Host "Add this directory to PATH: $InstallDir"
    }
} finally {
    Write-Progress -Activity "Install $tag" -Completed
    if ($staged -and (Test-Path -LiteralPath $staged)) { Remove-Item -LiteralPath $staged -Force }
    # $work is an absolute, uniquely created directory under the OS temp directory.
    if (Test-Path -LiteralPath $work) { Remove-Item -LiteralPath $work -Recurse -Force }
}
