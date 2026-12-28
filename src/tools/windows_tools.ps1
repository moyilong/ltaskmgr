param([string]$Action = 'query')
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$WarningPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$OutputEncoding = [Console]::OutputEncoding

# Exact Appx names only. No wildcards, AllUsers or provisioned-package removal.
$Apps = @(
    'Microsoft.Copilot', 'Microsoft.MicrosoftPCManager', 'Clipchamp.Clipchamp',
    'Microsoft.BingNews', 'Microsoft.BingWeather', 'Microsoft.MicrosoftSolitaireCollection',
    'Microsoft.XboxGamingOverlay', 'Microsoft.MicrosoftOfficeHub'
)
function Test-ToolAdministrator {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    try {
        $principal = [Security.Principal.WindowsPrincipal]::new($identity)
        return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    } finally { $identity.Dispose() }
}
function Assert-ToolAdministrator {
    if (!(Test-ToolAdministrator)) { throw '请以管理员身份重新运行 LTaskMgr，或在确认后允许 UAC 提权。' }
}
function Get-ToolIdentityName {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    try { return $identity.Name } finally { $identity.Dispose() }
}
function Read-ToolValue([scriptblock]$Read) {
    try { & $Read } catch { "未读取：$($_.Exception.Message)" }
}
function Read-ToolReport {
    $edition = Read-ToolValue { (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion' -Name EditionID).EditionID }
    $appError = $null
    try { $packages = @(Get-AppxPackage -ErrorAction Stop) }
    catch { $packages = @(); $appError = $_.Exception.Message }
    $appsReport = @($Apps | ForEach-Object {
        $id = $_
        $matches = @($packages | Where-Object { $_.Name -ceq $id })
        $state = if ($appError) { "未读取：$appError" }
            elseif ($matches.Count) { ($matches | ForEach-Object { $_.PackageFullName }) -join '; ' }
            else { '当前用户未安装' }
        @{ id = $id; state = $state }
    })
    @{
        user = Get-ToolIdentityName
        admin = Test-ToolAdministrator
        edition = [string]$edition
        wslFeature = [string](Read-ToolValue { (Get-WindowsOptionalFeature -Online -FeatureName Microsoft-Windows-Subsystem-Linux).State.ToString() })
        vmFeature = [string](Read-ToolValue { (Get-WindowsOptionalFeature -Online -FeatureName VirtualMachinePlatform).State.ToString() })
        wslPackage = [string](Read-ToolValue {
            $installed = @(Get-AppxPackage -Name MicrosoftCorporationII.WindowsSubsystemForLinux)
            if ($installed.Count) { ($installed | ForEach-Object { $_.Version }) -join '; ' }
            else { '未检测到商店版 WSL（可能使用系统内置版本）' }
        })
        rdp = [string](Read-ToolValue {
            $deny = (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Terminal Server' -Name fDenyTSConnections).fDenyTSConnections
            $nla = (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Terminal Server\WinStations\RDP-Tcp' -Name UserAuthentication).UserAuthentication
            "允许连接=$($deny -eq 0)；NLA=$($nla -eq 1)"
        })
        apps = $appsReport
    }
}
function Invoke-ToolWsl([string[]]$Arguments) {
    $exe = Join-Path $env:SystemRoot 'System32\wsl.exe'
    if (!(Test-Path -LiteralPath $exe -PathType Leaf)) { throw '未找到系统 wsl.exe；请先启用 WSL2 组件并重启。' }
    $output = (& $exe @Arguments 2>&1 | Out-String) -replace "`0", ''
    $code = $LASTEXITCODE
    if ($code -eq 3010) { return '安装要求手动重启；重启后再设置 WSL2 默认版本。' }
    if ($code -ne 0) { throw "wsl.exe 退出码 $code ：$output" }
    return $output.Trim()
}
function Remove-ToolAppxPackage([string]$Id) {
    if ($Apps -cnotcontains $Id) { throw '应用不在允许卸载的列表中' }
    $packages = @(Get-AppxPackage -Name $Id -ErrorAction Stop | Where-Object { $_.Name -ceq $Id })
    if (!$packages.Count) { return "当前用户未安装 $Id；未修改任何应用。Win32 安装版请使用 Windows 已安装应用页面卸载。" }
    foreach ($package in $packages) {
        if ($package.NonRemovable) { throw "系统将 $Id 标记为不可卸载。" }
        Remove-AppxPackage -Package $package.PackageFullName -ErrorAction Stop
    }
    if (@(Get-AppxPackage -Name $Id -ErrorAction Stop | Where-Object { $_.Name -ceq $Id }).Count) {
        throw "卸载后仍检测到 $Id 应用包，请刷新状态。"
    }
    return "已卸载当前用户的 $Id；未删除其他用户的应用或系统预配包。"
}
function Invoke-ToolAction([string]$Requested) {
    switch ($Requested) {
        'wsl-enable' {
            Assert-ToolAdministrator
            $features = @('Microsoft-Windows-Subsystem-Linux', 'VirtualMachinePlatform')
            foreach ($feature in $features) {
                Enable-WindowsOptionalFeature -Online -FeatureName $feature -All -NoRestart -ErrorAction Stop | Out-Null
            }
            return 'WSL2 所需组件已启用；可能需手动重启。固件中还需开启 CPU 虚拟化。'
        }
        'wsl-install' {
            Assert-ToolAdministrator
            $result = Invoke-ToolWsl -Arguments @('--install', '--no-distribution')
            return "WSL 安装命令完成；此操作不创建 Linux 发行版。`n$result`n如需重启请手动重启，然后执行设置 WSL2 默认版本。"
        }
        'wsl-default' {
            Assert-ToolAdministrator
            $result = Invoke-ToolWsl -Arguments @('--set-default-version', '2')
            return "WSL 默认版本命令完成（不转换已有发行版）。`n$result"
        }
        'wsl-ubuntu' {
            Assert-ToolAdministrator
            # Refuse to proceed until both required Windows features are enabled.
            foreach ($feature in @('Microsoft-Windows-Subsystem-Linux', 'VirtualMachinePlatform')) {
                if ((Get-WindowsOptionalFeature -Online -FeatureName $feature).State.ToString() -ne 'Enabled') {
                    throw '请先启用 WSL2 组件并完成重启。'
                }
            }
            $result = Invoke-ToolWsl -Arguments @('--set-default-version', '2')
            $result += "`n" + (Invoke-ToolWsl -Arguments @('--install', '--distribution', 'Ubuntu', '--no-launch'))
            return "Ubuntu 安装命令完成；首次启动时需创建 Linux 用户。`n$result"
        }
        'rdp-enable' {
            Assert-ToolAdministrator
            $edition = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion' -Name EditionID).EditionID
            if ($edition -notmatch '^(Professional|Enterprise|Education|Server)') {
                throw "当前 Windows 版本 $edition 未确认支持远程桌面主机；家庭版不支持。"
            }
            $rules = @('RemoteDesktop-UserMode-In-TCP', 'RemoteDesktop-UserMode-In-UDP')
            foreach ($rule in $rules) { Get-NetFirewallRule -Name $rule -ErrorAction Stop | Out-Null }
            Set-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Terminal Server\WinStations\RDP-Tcp' -Name UserAuthentication -Value 1
            foreach ($rule in $rules) {
                Set-NetFirewallRule -Name $rule -Enabled True -Profile Domain,Private -RemoteAddress LocalSubnet -ErrorAction Stop
            }
            Set-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Terminal Server' -Name fDenyTSConnections -Value 0
            Start-Service -Name TermService -ErrorAction Stop
            return '已开启远程桌面和 NLA；内置规则仅允许域/专用网络的本地子网。用户仍需登录权限与密码；组织策略可能覆盖设置。'
        }
        'rdp-disable' {
            Assert-ToolAdministrator
            Set-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Terminal Server' -Name fDenyTSConnections -Value 1
            foreach ($rule in @('RemoteDesktop-UserMode-In-TCP', 'RemoteDesktop-UserMode-In-UDP')) {
                Disable-NetFirewallRule -Name $rule -ErrorAction Stop
            }
            return '已关闭远程桌面连接与内置 TCP/UDP 入站规则。'
        }
        'remove-all' {
            $results = @()
            foreach ($id in $Apps) { $results += Remove-ToolAppxPackage $id }
            return "已按白名单处理全部可选应用。`n$($results -join "`n")"
        }
        default {
            if (!$Requested.StartsWith('remove:')) { throw '未知 Windows 工具操作' }
            $id = $Requested.Substring(7)
            return Remove-ToolAppxPackage $id
        }
    }
}
try {
    $message = ''
    if ($Action -ne 'query') { $message = Invoke-ToolAction $Action }
    @{ ok = $true; message = $message; report = Read-ToolReport } | ConvertTo-Json -Depth 5 -Compress
} catch {
    @{ ok = $false; message = $_.Exception.Message } | ConvertTo-Json -Compress
}
