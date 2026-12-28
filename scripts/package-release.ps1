param(
    [Parameter(Mandatory)][ValidateSet('Linux', 'Metadata')][string]$Mode,
    [Parameter(Mandatory)][string]$Version,
    [string]$Target,
    [string]$BuildDirectory,
    [string]$Artifacts = 'dist',
    [string]$Output = 'dist/packaging',
    [string]$Repository = 'moyilong/ltaskmgr'
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$Version = $Version -replace '^v', ''
if ($Version -notmatch '^\d+\.\d+\.\d+(?:-[0-9A-Za-z]+(?:[.-][0-9A-Za-z]+)*)?$') { throw "Invalid release version: $Version" }
if ($Repository -notmatch '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$') { throw 'Invalid GitHub repository' }
$root = Split-Path -Parent $PSScriptRoot
$homepage = "https://github.com/$Repository"
$download = "$homepage/releases/download/v$Version"
$owner = $Repository.Split('/')[0]
$utf8 = [Text.UTF8Encoding]::new($false)

function Write-Utf8([string]$Path, [string]$Text) {
    $full = [IO.Path]::GetFullPath($Path)
    [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($full)) | Out-Null
    [IO.File]::WriteAllText($full, ($Text -replace "`r`n", "`n") + "`n", $utf8)
}
function Json($Value) { ConvertTo-Json -InputObject $Value -Depth 20 }
function Yaml($Value, [int]$Indent = 0) {
    $pad = ' ' * $Indent
    if ($Value -is [Collections.IDictionary]) {
        foreach ($key in $Value.Keys) {
            $item = $Value[$key]
            if ($item -is [Collections.IDictionary] -or ($item -is [Collections.IEnumerable] -and $item -isnot [string])) {
                "${pad}${key}:"
                Yaml $item ($Indent + 2)
            } else { "${pad}${key}: $(ConvertTo-Json -InputObject $item -Compress)" }
        }
    } else {
        foreach ($item in $Value) {
            if ($item -is [Collections.IDictionary]) { "${pad}-"; Yaml $item ($Indent + 2) }
            else { "${pad}- $(ConvertTo-Json -InputObject $item -Compress)" }
        }
    }
}
function Asset([string]$Name) {
    $path = Join-Path $Artifacts $Name
    if (!(Test-Path -LiteralPath $path -PathType Leaf)) { throw "Missing release artifact: $path" }
    if ((Get-Item -LiteralPath $path).Length -eq 0) { throw "Empty release artifact: $path" }
    [ordered]@{ Name = $Name; Path = [IO.Path]::GetFullPath($path); Url = "$download/$Name"; Sha256 = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant() }
}

if ($Mode -eq 'Linux') {
    if ($Target -notmatch '^(x86_64|aarch64)-unknown-linux-(gnu|musl)$') { throw "Unsupported Linux target: $Target" }
    $arch = if ($Target.StartsWith('x86_64')) { 'amd64' } else { 'arm64' }
    $musl = $Target.EndsWith('-musl')
    if (!$BuildDirectory) { $BuildDirectory = Join-Path $root "target/$Target/release" }
    $BuildDirectory = [IO.Path]::GetFullPath($BuildDirectory)
    $binary = Join-Path $BuildDirectory 'ltaskmgr'
    if (!(Test-Path -LiteralPath $binary -PathType Leaf)) { throw "Missing binary: $binary" }
    $formats = if ($musl) { @('apk') } else { @('deb', 'rpm') }
    foreach ($format in $formats) {
        $libdir = if ($format -eq 'rpm') { '/usr/lib64' } else { '/usr/lib' }
        $contents = @([ordered]@{ src = $binary; dst = '/usr/bin/ltaskmgr'; file_info = @{ mode = 493 } })
        if (!$musl) {
            $library = Join-Path $BuildDirectory 'libltaskmgr_monitor.so'
            if (!(Test-Path -LiteralPath $library -PathType Leaf)) { throw "Missing library: $library" }
            $contents += [ordered]@{ src = $library; dst = "$libdir/libltaskmgr_monitor.so"; file_info = @{ mode = 493 } }
            $contents += [ordered]@{ src = (Join-Path $root 'include/ltaskmgr.h'); dst = '/usr/include/ltaskmgr.h'; file_info = @{ mode = 420 } }
        }
        foreach ($file in @('README.md', 'LICENSE')) {
            $contents += [ordered]@{ src = (Join-Path $root $file); dst = "/usr/share/doc/ltaskmgr/$file"; file_info = @{ mode = 420 } }
        }
        foreach ($dir in @('docs', 'examples')) {
            if ($musl -and $dir -eq 'examples') { continue }
            foreach ($file in Get-ChildItem -LiteralPath (Join-Path $root $dir) -File -Recurse) {
                $relative = $file.FullName.Substring($root.Length + 1).Replace('\', '/')
                $contents += [ordered]@{ src = $file.FullName; dst = "/usr/share/doc/ltaskmgr/$relative"; file_info = @{ mode = 420 } }
            }
        }
        $config = [ordered]@{
            name = 'ltaskmgr'; arch = $arch; platform = 'linux'; version = $Version
            release = $(if ($format -eq 'apk') { '0' } else { '1' })
            section = 'admin'; priority = 'optional'; maintainer = 'moyilong <moyilong@foxmail.com>'
            description = 'Terminal task and system resource manager with optional storage and network tools'
            homepage = $homepage; license = 'MIT'; contents = $contents
        }
        $glibc = if ($arch -eq 'amd64') { '2.35' } else { '2.39' }
        if ($format -eq 'deb') { $config.depends = @("libc6 (>= $glibc)", 'libgcc-s1') }
        if ($format -eq 'rpm') { $config.depends = @("glibc >= $glibc", 'libgcc') }
        # JSON is also valid YAML, which nFPM reads independently of the extension.
        Write-Utf8 (Join-Path $Output "nfpm-$format-$arch.json") (Json $config)
    }
    exit 0
}

$macIntel = Asset "ltaskmgr-v$Version-x86_64-apple-darwin.tar.gz"
$macArm = Asset "ltaskmgr-v$Version-aarch64-apple-darwin.tar.gz"
$linuxIntel = Asset "ltaskmgr-v$Version-x86_64-unknown-linux-musl.tar.gz"
$linuxArm = Asset "ltaskmgr-v$Version-aarch64-unknown-linux-musl.tar.gz"
$windows = Asset "ltaskmgr-v$Version-x86_64-pc-windows-msvc.zip"
$nestedExe = "ltaskmgr-v$Version-x86_64-pc-windows-msvc/ltaskmgr.exe"
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [IO.Compression.ZipFile]::OpenRead($windows.Path)
try {
    if (!($zip.Entries | Where-Object { $_.FullName.Replace('\', '/') -ceq $nestedExe -and $_.Length -gt 0 })) {
        throw "Windows ZIP does not contain $nestedExe"
    }
} finally { $zip.Dispose() }

$formula = @"
class Ltaskmgr < Formula
  desc "Terminal task and system resource manager"
  homepage "$homepage"
  version "$Version"
  license "MIT"

  on_macos do
    on_arm do
      url "$($macArm.Url)"
      sha256 "$($macArm.Sha256)"
    end
    on_intel do
      url "$($macIntel.Url)"
      sha256 "$($macIntel.Sha256)"
    end
  end

  on_linux do
    on_arm do
      url "$($linuxArm.Url)"
      sha256 "$($linuxArm.Sha256)"
    end
    on_intel do
      url "$($linuxIntel.Url)"
      sha256 "$($linuxIntel.Sha256)"
    end
  end

  def install
    bin.install "ltaskmgr"
    libraries = Dir["libltaskmgr_monitor.*"]
    lib.install libraries unless libraries.empty?
    include.install "include/ltaskmgr.h" unless libraries.empty?
    pkgshare.install "README.md", "LICENSE", "docs"
    pkgshare.install "examples" unless libraries.empty?
  end

  test do
    assert_match "LTaskMgr", shell_output("#{bin}/ltaskmgr --help")
  end
end
"@
Write-Utf8 (Join-Path $Output 'homebrew/Formula/ltaskmgr.rb') $formula

$identifier = 'Moyilong.LTaskMgr'
$manifestVersion = '1.6.0'
$common = [ordered]@{ PackageIdentifier = $identifier; PackageVersion = $Version }
$versionManifest = [ordered]@{} + $common + [ordered]@{
    DefaultLocale = 'en-US'; ManifestType = 'version'; ManifestVersion = $manifestVersion
}
$installer = [ordered]@{} + $common + [ordered]@{
    InstallerType = 'zip'; NestedInstallerType = 'portable'; Scope = 'user'
    NestedInstallerFiles = @([ordered]@{ RelativeFilePath = $nestedExe; PortableCommandAlias = 'ltaskmgr' })
    Commands = @('ltaskmgr'); UpgradeBehavior = 'uninstallPrevious'
    Dependencies = @{ PackageDependencies = @(@{ PackageIdentifier = 'Microsoft.VCRedist.2015+.x64' }) }
    Installers = @([ordered]@{ Architecture = 'x64'; InstallerUrl = $windows.Url; InstallerSha256 = $windows.Sha256.ToUpperInvariant() })
    ManifestType = 'installer'; ManifestVersion = $manifestVersion
}
$locale = [ordered]@{} + $common + [ordered]@{
    PackageLocale = 'en-US'; Publisher = 'moyilong'; PublisherUrl = "https://github.com/$owner"
    PackageName = 'LTaskMgr'; PackageUrl = $homepage; License = 'MIT'; LicenseUrl = "$homepage/blob/v$Version/LICENSE"
    ShortDescription = 'Terminal task and system resource manager'
    Description = 'Console process and hardware monitor with SMB, NTP, Wake-on-LAN, TPM, ZFS, Btrfs and Linux MD RAID tools.'
    Tags = @('cli', 'monitor', 'process', 'system', 'task-manager')
    ReleaseNotesUrl = "$homepage/releases/tag/v$Version"
    ManifestType = 'defaultLocale'; ManifestVersion = $manifestVersion
}
$manifestDir = Join-Path $Output "winget/manifests/m/Moyilong/LTaskMgr/$Version"
foreach ($item in @(
    @{ Name = "$identifier.yaml"; Kind = 'version'; Value = $versionManifest },
    @{ Name = "$identifier.installer.yaml"; Kind = 'installer'; Value = $installer },
    @{ Name = "$identifier.locale.en-US.yaml"; Kind = 'defaultLocale'; Value = $locale }
)) {
    $schema = "https://aka.ms/winget-manifest.$($item.Kind).$manifestVersion.schema.json"
    Write-Utf8 (Join-Path $manifestDir $item.Name) ("# yaml-language-server: `$schema=$schema`n" + ((Yaml $item.Value) -join "`n"))
    # The same objects are retained for official JSON Schema validation in CI.
    Write-Utf8 (Join-Path $Output "validation/$($item.Kind).json") (Json $item.Value)
}
Write-Output "Generated Homebrew and WinGet metadata for v$Version"
