param()
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$OutputEncoding = [Console]::OutputEncoding

function Get-Listener {
    $listener = Get-WmiObject -Namespace 'root\cimv2\TerminalServices' -Class Win32_TSGeneralSetting -Filter "TerminalName='RDP-tcp'" -ErrorAction Stop
    if (!$listener) { throw '未找到 Windows RDP-Tcp 侦听器' }
    return $listener
}
function Get-Current {
    $listener = Get-Listener
    $thumb = ([string]$listener.SSLCertificateSHA1Hash).Replace(' ', '').ToUpperInvariant()
    $cert = if ($thumb) { Get-Item -LiteralPath "Cert:\LocalMachine\My\$thumb" -ErrorAction SilentlyContinue } else { $null }
    return @{
        thumbprint = $thumb
        subject = if ($cert) { $cert.Subject } else { '' }
        expires = if ($cert) { $cert.NotAfter.ToString('o') } else { '' }
    }
}
function Assert-Admin {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    try {
        $principal = [Security.Principal.WindowsPrincipal]::new($identity)
        if (!$principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
            throw '设置 RDP 证书需要以管理员身份运行 LTaskMgr'
        }
    } finally { $identity.Dispose() }
}
function Get-Certificate([object]$request) {
    $path = [string]$request.path
    if (!(Test-Path -LiteralPath $path -PathType Leaf)) { throw "证书文件不存在：$path" }
    $password = [string]$request.password
    $temporary = $null
    if ($request.format -eq 'pem') {
        $key = [string]$request.key
        if (!(Test-Path -LiteralPath $key -PathType Leaf)) { throw "私钥文件不存在：$key" }
        $openssl = Get-Command openssl.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
        if (!$openssl) { throw 'PEM 格式需要系统中可用的 openssl.exe' }
        $temporary = Join-Path ([IO.Path]::GetTempPath()) ("ltaskmgr-rdp-" + [Guid]::NewGuid().ToString('N') + '.pfx')
        try {
            $output = & $openssl.Source pkcs12 -export -in $path -inkey $key -out $temporary -passout 'pass:' 2>&1
            if ($LASTEXITCODE -ne 0) { throw "PEM 证书或私钥转换失败：$output" }
            $path = $temporary
            $password = ''
        } catch {
            if ($temporary) { Remove-Item -LiteralPath $temporary -Force -ErrorAction SilentlyContinue }
            throw
        }
    }
    try {
        $flags = if ($request.mode -eq 'apply') {
            [Security.Cryptography.X509Certificates.X509KeyStorageFlags]::MachineKeySet -bor [Security.Cryptography.X509Certificates.X509KeyStorageFlags]::PersistKeySet
        } else {
            [Security.Cryptography.X509Certificates.X509KeyStorageFlags]::EphemeralKeySet
        }
        $cert = [Security.Cryptography.X509Certificates.X509Certificate2]::new($path, $password, $flags)
        if (!$cert.HasPrivateKey) { throw '证书不包含可用私钥' }
        $now = [DateTime]::UtcNow
        if ($cert.NotBefore.ToUniversalTime() -gt $now -or $cert.NotAfter.ToUniversalTime() -le $now) { throw '证书尚未生效或已经过期' }
        $eku = @($cert.Extensions | Where-Object { $_.Oid.Value -eq '2.5.29.37' })
        if ($eku.Count) {
            $serverAuth = $false
            foreach ($extension in $eku) {
                $decoded = [Security.Cryptography.X509Certificates.X509EnhancedKeyUsageExtension]::new($extension, $false)
                if (@($decoded.EnhancedKeyUsages | Where-Object { $_.Value -eq '1.3.6.1.5.5.7.3.1' }).Count) { $serverAuth = $true }
            }
            if (!$serverAuth) { throw '证书 EKU 不包含服务器身份验证' }
        }
        return $cert
    } finally {
        if ($temporary) { Remove-Item -LiteralPath $temporary -Force -ErrorAction SilentlyContinue }
    }
}
function Grant-RdpKeyRead([Security.Cryptography.X509Certificates.X509Certificate2]$cert) {
    $rsa = [Security.Cryptography.X509Certificates.RSACertificateExtensions]::GetRSAPrivateKey($cert)
    $ecdsa = if (!$rsa) { [Security.Cryptography.X509Certificates.ECDsaCertificateExtensions]::GetECDsaPrivateKey($cert) } else { $null }
    $key = if ($rsa) { $rsa } else { $ecdsa }
    if (!$key) { throw '仅支持 RSA 或 ECDSA 私钥' }
    try {
        if ($key -is [Security.Cryptography.RSACng] -or $key -is [Security.Cryptography.ECDsaCng]) {
            $name = $key.Key.UniqueName
            $file = Join-Path $env:ProgramData "Microsoft\Crypto\Keys\$name"
        } elseif ($key -is [Security.Cryptography.RSACryptoServiceProvider]) {
            $name = $key.CspKeyContainerInfo.UniqueKeyContainerName
            $file = Join-Path $env:ProgramData "Microsoft\Crypto\RSA\MachineKeys\$name"
        } else { throw '无法确定私钥的存储位置' }
        if (!(Test-Path -LiteralPath $file -PathType Leaf)) { throw '无法找到已导入私钥的存储文件' }
        $acl = Get-Acl -LiteralPath $file
        $rule = [Security.AccessControl.FileSystemAccessRule]::new('NT AUTHORITY\NETWORK SERVICE', 'Read', 'Allow')
        $acl.AddAccessRule($rule)
        Set-Acl -LiteralPath $file -AclObject $acl
    } finally { $key.Dispose() }
}
try {
    $request = [Console]::In.ReadToEnd() | ConvertFrom-Json -ErrorAction Stop
    $mode = [string]$request.mode
    if ($mode -notin @('query', 'preview', 'apply')) { throw '未知的 RDP 证书操作' }
    $current = Get-Current
    $certificate = $null
    if ($mode -ne 'query') {
        if ($request.format -notin @('pfx', 'pem')) { throw '证书格式必须是 PFX 或 PEM' }
        if ($mode -eq 'apply') { $request.mode = 'preview' }
        $certificate = Get-Certificate $request
    }
    if ($mode -eq 'apply') {
        Assert-Admin
        if ([string]$request.expectedThumbprint -ne $certificate.Thumbprint) { throw '证书在预览后发生变化，请重新预览' }
        $request.mode = 'apply'
        $certificate = Get-Certificate $request
        if ([string]$request.expectedThumbprint -ne $certificate.Thumbprint) { throw '证书在导入前发生变化，请重新预览' }
        $store = [Security.Cryptography.X509Certificates.X509Store]::new('My', 'LocalMachine')
        try { $store.Open('ReadWrite'); $store.Add($certificate) } finally { $store.Close() }
        Grant-RdpKeyRead $certificate
        $listener = Get-Listener
        $null = Set-WmiInstance -InputObject $listener -Arguments @{ SSLCertificateSHA1Hash = $certificate.Thumbprint } -ErrorAction Stop
        $current = Get-Current
        if ($current.thumbprint -ne $certificate.Thumbprint) { throw 'RDP 侦听器未返回预期的证书指纹' }
    }
    @{ ok = $true; current = $current; certificate = if ($certificate) { @{ thumbprint = $certificate.Thumbprint; subject = $certificate.Subject; expires = $certificate.NotAfter.ToString('o') } } else { $null }; message = if ($mode -eq 'apply') { '已设置 RDP 证书；新连接将使用该证书。' } else { '' } } | ConvertTo-Json -Depth 5 -Compress
} catch {
    @{ ok = $false; message = $_.Exception.Message } | ConvertTo-Json -Compress
}
