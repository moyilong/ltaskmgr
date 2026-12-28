$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = Split-Path -Parent $PSScriptRoot
$fixture = Join-Path $root "target/install-check-$([Guid]::NewGuid().ToString('N'))"
$assets = Join-Path $fixture 'assets'
$destination = Join-Path $fixture 'bin with spaces'
[IO.Directory]::CreateDirectory($assets) | Out-Null
$name = 'ltaskmgr-v1.2.3-x86_64-pc-windows-msvc'
$payload = Join-Path $fixture "payload/$name"
[IO.Directory]::CreateDirectory($payload) | Out-Null
[IO.File]::WriteAllBytes((Join-Path $payload 'ltaskmgr.exe'), [byte[]](77,90,1,2))
Add-Type -AssemblyName System.IO.Compression.FileSystem
$archive = Join-Path $assets "$name.zip"
[IO.Compression.ZipFile]::CreateFromDirectory((Split-Path -Parent $payload), $archive)
$hash = (Get-FileHash -LiteralPath $archive).Hash
[IO.File]::WriteAllText((Join-Path $assets 'SHA256SUMS.txt'), "$hash  $name.zip`n")
function Invoke-RestMethod { param($Uri)
    if ($Uri -ne 'https://api.github.com/repos/moyilong/ltaskmgr/releases/latest') { throw "Unexpected URI: $Uri" }
    @{ tag_name = 'v1.2.3' }
}
function Invoke-WebRequest { param([switch]$UseBasicParsing, $Uri, $OutFile)
    $prefix = 'https://github.com/moyilong/ltaskmgr/releases/download/v1.2.3/'
    if (!$Uri.StartsWith($prefix)) { throw "Unexpected URI: $Uri" }
    Copy-Item -LiteralPath (Join-Path $assets $Uri.Substring($prefix.Length)) -Destination $OutFile
}
& "$PSScriptRoot/install.ps1" -InstallDir $destination
$binary = Join-Path $destination 'ltaskmgr.exe'
$original = (Get-FileHash -LiteralPath $binary).Hash
& "$PSScriptRoot/install.ps1" -Version '1.2.3' -InstallDir $destination
if ((Get-FileHash -LiteralPath $binary).Hash -ne $original) { throw 'Update changed the payload' }
[IO.File]::WriteAllBytes($archive, [byte[]](0))
$rejected = $false
try { & "$PSScriptRoot/install.ps1" -Version 'v1.2.3' -InstallDir $destination }
catch {
    if ($_.Exception.Message -notlike '*SHA256 mismatch*') { throw }
    $rejected = $true
}
if (!$rejected) { throw 'Bad checksum was accepted' }
if ((Get-FileHash -LiteralPath $binary).Hash -ne $original) { throw 'Failed update modified the installed file' }
$rejected = $false
try { & "$PSScriptRoot/install.ps1" -Version '../bad' -InstallDir $destination }
catch {
    if ($_.Exception.Message -notlike '*Invalid version*') { throw }
    $rejected = $true
}
if (!$rejected) { throw 'Invalid version was accepted' }
Write-Output "Installer checks passed; fixtures: $fixture"
