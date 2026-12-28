# Execute backend functions with all mutating commands mocked. Never dot-source
# the backend's dispatcher, so no real query/action is run by this test.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$source = [IO.File]::ReadAllText((Join-Path $PSScriptRoot '../src/tools/windows_tools.ps1'))
$tokens = $null
$parseErrors = $null
$ast = [Management.Automation.Language.Parser]::ParseInput($source, [ref]$tokens, [ref]$parseErrors)
if ($parseErrors.Count) { throw ($parseErrors | Out-String) }
$functions = $ast.FindAll({ param($node) $node -is [Management.Automation.Language.FunctionDefinitionAst] }, $false)
$appAssignment = $ast.Find({ param($node)
    $node -is [Management.Automation.Language.AssignmentStatementAst] -and $node.Left.Extent.Text -eq '$Apps'
}, $false)
if (!$appAssignment) { throw 'Missing explicit app allowlist' }
. ([scriptblock]::Create($appAssignment.Extent.Text))
foreach ($definition in $functions) { . ([scriptblock]::Create($definition.Extent.Text)) }
$script:Writes = [Collections.Generic.List[string]]::new()
$script:Admin = $true
$script:Edition = 'Professional'
$script:Installed = $true
function Assert-ToolAdministrator { if (!$script:Admin) { throw 'administrator required' } }
function Enable-WindowsOptionalFeature {
    param([switch]$Online, $FeatureName, [switch]$All, [switch]$NoRestart, $ErrorAction)
    if (!$Online -or !$All -or !$NoRestart) { throw 'Feature enable must be online, include dependencies and never reboot' }
    $script:Writes.Add("feature:$FeatureName")
}
function Invoke-ToolWsl { param([string[]]$Arguments)
    $script:Writes.Add("wsl:$($Arguments -join ' ')")
    'mock completion'
}
function Get-WindowsOptionalFeature { param([switch]$Online, $FeatureName)
    [pscustomobject]@{ State = 'Enabled' }
}
function Get-ItemProperty { param($Path, $Name)
    if ($Name -ne 'EditionID') { throw 'Unexpected registry query' }
    [pscustomobject]@{ EditionID = $script:Edition }
}
function Get-NetFirewallRule { param($Name, $ErrorAction)
    if ($Name -notin @('RemoteDesktop-UserMode-In-TCP', 'RemoteDesktop-UserMode-In-UDP')) { throw 'Unexpected firewall rule' }
    [pscustomobject]@{ Name = $Name }
}
function Set-NetFirewallRule { param($Name, $Enabled, $Profile, $RemoteAddress, $ErrorAction)
    if ($Enabled -ne 'True' -or ($Profile -join ',') -ne 'Domain,Private' -or $RemoteAddress -ne 'LocalSubnet') {
        throw 'Remote desktop rule must retain the intended network scope'
    }
    $script:Writes.Add("firewall:$Name")
}
function Disable-NetFirewallRule { param($Name, $ErrorAction) $script:Writes.Add("disable:$Name") }
function Set-ItemProperty { param($Path, $Name, $Value) $script:Writes.Add("registry:$Name=$Value") }
function Start-Service { param($Name, $ErrorAction)
    if ($Name -ne 'TermService') { throw 'Unexpected service' }
    $script:Writes.Add("service:$Name")
}
function Get-AppxPackage { param($Name, $ErrorAction)
    if ($script:Installed) {
        [pscustomobject]@{ Name = 'Microsoft.Copilot'; PackageFullName = 'Microsoft.Copilot_fixture'; NonRemovable = $false }
    }
    # A similar name must never be removed even if a backend returns it.
    [pscustomobject]@{ Name = 'Microsoft.Copilot.Other'; PackageFullName = 'Other_fixture'; NonRemovable = $false }
}
function Remove-AppxPackage { param($Package, $ErrorAction)
    if ($Package -ne 'Microsoft.Copilot_fixture') { throw 'Unrelated package was selected' }
    $script:Writes.Add("remove:$Package")
    $script:Installed = $false
}
Invoke-ToolAction 'wsl-enable' | Out-Null
if ($script:Writes.Count -ne 2) { throw 'WSL must enable exactly two features' }
Invoke-ToolAction 'wsl-install' | Out-Null
Invoke-ToolAction 'wsl-default' | Out-Null
Invoke-ToolAction 'wsl-ubuntu' | Out-Null
if (!$script:Writes.Contains('wsl:--install --no-distribution')) { throw 'WSL installation unexpectedly installs a distro' }
if (!$script:Writes.Contains('wsl:--install --distribution Ubuntu --no-launch')) { throw 'Ubuntu installation must not launch a distro' }
Invoke-ToolAction 'rdp-enable' | Out-Null
if (!$script:Writes.Contains('registry:UserAuthentication=1')) { throw 'NLA was not enabled' }
Invoke-ToolAction 'rdp-disable' | Out-Null
Invoke-ToolAction 'remove:Microsoft.Copilot' | Out-Null
$before = $script:Writes.Count
Invoke-ToolAction 'remove:Microsoft.Copilot' | Out-Null
if ($script:Writes.Count -ne $before) { throw 'An absent app must not trigger another removal' }
$script:Installed = $true
Invoke-ToolAction 'remove-all' | Out-Null
if ($script:Writes.Count -ne $before + 1 -or $script:Installed) {
    throw 'Remove-all must only remove exact allowlisted Appx packages'
}
$before = $script:Writes.Count
foreach ($bad in @('remove:*', 'remove:Microsoft.WindowsStore', 'remove:Microsoft.Copilot; whoami', 'unknown')) {
    $rejected = $false
    try { Invoke-ToolAction $bad | Out-Null } catch { $rejected = $true }
    if (!$rejected -or $script:Writes.Count -ne $before) { throw "Invalid action was accepted: $bad" }
}
$script:Edition = 'Core'
$rejected = $false
try { Invoke-ToolAction 'rdp-enable' | Out-Null } catch { $rejected = $true }
if (!$rejected -or $script:Writes.Count -ne $before) { throw 'Home edition must not be modified for RDP hosting' }
$script:Admin = $false
$rejected = $false
try { Invoke-ToolAction 'wsl-enable' | Out-Null } catch { $rejected = $true }
if (!$rejected -or $script:Writes.Count -ne $before) { throw 'Non-admin request modified the system' }
Write-Output 'Windows tools backend checks passed (mocked commands only)'
