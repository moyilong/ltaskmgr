$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = Split-Path -Parent $PSScriptRoot
$fixture = Join-Path $root "target/packaging-check-$([Guid]::NewGuid().ToString('N'))"
$assets = Join-Path $fixture 'assets'
$metadata = Join-Path $fixture 'metadata'
$payload = Join-Path $fixture 'payload'
[IO.Directory]::CreateDirectory($assets) | Out-Null
[IO.Directory]::CreateDirectory($payload) | Out-Null
$version = '1.2.3-rc.1'
foreach ($target in @('x86_64-apple-darwin', 'aarch64-apple-darwin', 'x86_64-unknown-linux-musl', 'aarch64-unknown-linux-musl')) {
    [IO.File]::WriteAllText((Join-Path $assets "ltaskmgr-v$version-$target.tar.gz"), "archive fixture for $target")
}
$windowsName = "ltaskmgr-v$version-x86_64-pc-windows-msvc"
$staging = Join-Path $fixture "windows/$windowsName"
[IO.Directory]::CreateDirectory($staging) | Out-Null
[IO.File]::WriteAllBytes((Join-Path $staging 'ltaskmgr.exe'), [byte[]](77,90))
Add-Type -AssemblyName System.IO.Compression.FileSystem
[IO.Compression.ZipFile]::CreateFromDirectory((Split-Path -Parent $staging), (Join-Path $assets "$windowsName.zip"))
[IO.File]::WriteAllText((Join-Path $payload 'ltaskmgr'), 'binary fixture')
[IO.File]::WriteAllText((Join-Path $payload 'libltaskmgr_monitor.so'), 'library fixture')

& "$PSScriptRoot/package-release.ps1" -Mode Metadata -Version "v$version" -Artifacts $assets -Output $metadata
$installer = Get-Content (Join-Path $metadata 'validation/installer.json') -Raw | ConvertFrom-Json
$sha = (Get-FileHash (Join-Path $assets "$windowsName.zip") -Algorithm SHA256).Hash
if ($installer.Installers[0].InstallerSha256 -cne $sha) { throw 'Installer SHA does not match ZIP' }
if ($installer.NestedInstallerFiles[0].RelativeFilePath -cne "$windowsName/ltaskmgr.exe") { throw 'Incorrect nested executable path' }
if ($installer.InstallerType -ne 'zip' -or $installer.NestedInstallerType -ne 'portable') { throw 'Incorrect WinGet installer type' }
$yaml = Get-Content (Join-Path $metadata "winget/manifests/m/Moyilong/LTaskMgr/$version/Moyilong.LTaskMgr.installer.yaml") -Raw
if (!$yaml.Contains('NestedInstallerFiles:') -or !$yaml.Contains($sha)) { throw 'YAML manifest is incomplete' }
$formula = Get-Content (Join-Path $metadata 'homebrew/Formula/ltaskmgr.rb') -Raw
foreach ($archive in Get-ChildItem -LiteralPath $assets -Filter '*.tar.gz') {
    $hash = (Get-FileHash -LiteralPath $archive.FullName).Hash.ToLowerInvariant()
    if (!$formula.Contains($hash) -or !$formula.Contains($archive.Name)) { throw "Formula omitted $($archive.Name)" }
}
if (!$formula.Contains('#{bin}/ltaskmgr --help')) { throw 'Ruby interpolation was damaged' }

foreach ($target in @('x86_64-unknown-linux-gnu', 'aarch64-unknown-linux-gnu', 'x86_64-unknown-linux-musl', 'aarch64-unknown-linux-musl')) {
    $output = Join-Path $fixture $target
    & "$PSScriptRoot/package-release.ps1" -Mode Linux -Version $version -Target $target -BuildDirectory $payload -Output $output
    $configs = @(Get-ChildItem -LiteralPath $output -Filter 'nfpm-*.json')
    $musl = $target.EndsWith('-musl')
    if ($configs.Count -ne $(if ($musl) { 1 } else { 2 })) { throw "Wrong package count for $target" }
    foreach ($file in $configs) {
        $config = Get-Content -LiteralPath $file.FullName -Raw | ConvertFrom-Json
        $library = @($config.contents | Where-Object { $_.dst.EndsWith('libltaskmgr_monitor.so') })
        if ($musl -and $library.Count) { throw 'APK must not ship a glibc library' }
        if (!$musl -and $library.Count -ne 1) { throw 'GNU package omitted shared library' }
        if ($config.version -ne $version) { throw 'Version mismatch' }
        if ($file.Name.Contains('deb') -and !$config.depends[0].Contains($(if ($target.StartsWith('aarch64')) { '2.39' } else { '2.35' }))) { throw 'Incorrect glibc baseline' }
        foreach ($content in $config.contents) {
            if (!(Test-Path -LiteralPath $content.src -PathType Leaf)) { throw "Package source is absent: $($content.src)" }
            if ($content.dst.Contains('\')) { throw 'Package destination has Windows separators' }
        }
    }
}
$rejected = $false
try { & "$PSScriptRoot/package-release.ps1" -Mode Metadata -Version '../bad' -Artifacts $assets -Output (Join-Path $fixture 'invalid') }
catch { $rejected = $true }
if (!$rejected) { throw 'Invalid version was not rejected' }
[IO.File]::WriteAllBytes((Join-Path $assets "$windowsName.zip"), [byte[]](0))
$rejected = $false
try { & "$PSScriptRoot/package-release.ps1" -Mode Metadata -Version $version -Artifacts $assets -Output (Join-Path $fixture 'bad-zip') }
catch { $rejected = $true }
if (!$rejected) { throw 'Invalid ZIP was not rejected' }
Write-Output "Packaging checks passed; fixtures: $fixture"
