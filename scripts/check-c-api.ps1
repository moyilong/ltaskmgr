param([string]$ArtifactDirectory = 'target/release')
$ErrorActionPreference = 'Stop'
$artifacts = (Resolve-Path -LiteralPath $ArtifactDirectory).Path
$root = Split-Path -Parent $PSScriptRoot
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
$installation = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (!$installation) { throw 'Visual Studio C++ tools were not found' }
$vcvars = Join-Path $installation 'VC/Auxiliary/Build/vcvars64.bat'
$command = 'call "{0}" >nul && cl /nologo /W4 /WX /TC /I"{1}\include" "{1}\examples\monitor.c" /Fo"{2}\monitor-c.obj" /Fe"{2}\monitor-c.exe" /link "{2}\ltaskmgr_monitor.dll.lib"' -f $vcvars, $root, $artifacts
& cmd.exe /d /c $command
if ($LASTEXITCODE -ne 0) { throw 'C ABI example compilation failed' }
$lines = & (Join-Path $artifacts 'monitor-c.exe')
if ($LASTEXITCODE -ne 0) { throw 'C ABI example execution failed' }
if ($lines.Count -ne 2) { throw 'Expected two JSON snapshots from C' }
foreach ($line in $lines) {
    $sample = $line | ConvertFrom-Json
    if ($sample.schema_version -ne 1 -or !$sample.memory.total_bytes) {
        throw 'Invalid JSON snapshot from C'
    }
}
Write-Output 'C ABI smoke test passed (two JSON snapshots).'
