[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidatePattern('^[a-zA-Z0-9][a-zA-Z0-9.-]*$')][string]$Server,
    [Parameter(Mandatory)][string]$IdentityFile,
    [ValidatePattern('^[a-z_][a-z0-9_-]*$')][string]$UserName = 'admin',
    [ValidateSet('Tunnel','Check','InitialPassword')][string]$Mode = 'Tunnel'
)

$ErrorActionPreference = 'Stop'
$sourceKey = (Resolve-Path -LiteralPath $IdentityFile).ProviderPath
$privateDir = New-Item -ItemType Directory -Path (Join-Path $env:TEMP ('mintpanel-ssh-' + [guid]::NewGuid()))
$copy = Join-Path $privateDir.FullName 'key'
try {
    $account = [System.Security.Principal.WindowsIdentity]::GetCurrent().Name
    icacls.exe $privateDir.FullName /inheritance:r /grant:r ($account + ':(OI)(CI)F') | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Failed to create a private key directory.' }
    Copy-Item -LiteralPath $sourceKey -Destination $copy
    $options = @('-o','IdentitiesOnly=yes','-o','ForwardAgent=no','-o','ConnectTimeout=12',
                 '-o','ServerAliveInterval=20','-o','ServerAliveCountMax=3','-i',$copy)
    $target = "$UserName@$Server"
    switch ($Mode) {
        'Check' {
            ssh.exe @options $target 'set -e; systemctl is-active armguard-v1; curl --max-time 5 -fsS http://127.0.0.1:18089/healthz'
        }
        'InitialPassword' {
            ssh.exe @options $target 'sudo -n cat /var/lib/armguard-v1/initial_admin_password'
        }
        'Tunnel' {
            Write-Host 'MintPanel http://127.0.0.1:18089/    Preview http://127.0.0.1:18090/'
            Write-Host 'Keep this window open. Press Ctrl+C to stop forwarding.'
            ssh.exe @options -N -o ExitOnForwardFailure=yes -L 127.0.0.1:18089:127.0.0.1:18089 -L 127.0.0.1:18090:127.0.0.1:18090 -L 127.0.0.1:18091:127.0.0.1:18091 $target
        }
    }
    if ($LASTEXITCODE -ne 0) { throw "SSH exited with code $LASTEXITCODE" }
} finally {
    if (Test-Path -LiteralPath $copy) { Remove-Item -LiteralPath $copy -Force }
    if (Test-Path -LiteralPath $privateDir.FullName) { [System.IO.Directory]::Delete($privateDir.FullName, $false) }
}
