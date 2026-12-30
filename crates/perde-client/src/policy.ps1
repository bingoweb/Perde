# Embedded in the client. Only change the local outbound defaults we own.
$ErrorActionPreference = 'Stop'
$key = 'HKLM:\SOFTWARE\Perde'
$names = @('Perde Kill Switch Program', 'Perde Kill Switch Loopback')
$quicName = 'Perde QUIC Engeli'
$backup = $null
if (Test-Path -LiteralPath $key) {
    $backup = (Get-ItemProperty -LiteralPath $key).OutboundBackup
}
# HTTP/3 (QUIC, UDP 443) cannot be carried by the TCP tunnel; while Perde is
# active the QUIC port is blocked so browsers fall back to TCP through the tunnel.
if ($env:PERDE_QUIC -eq 'block') {
    Get-NetFirewallRule -PolicyStore PersistentStore -ErrorAction SilentlyContinue | Where-Object { $_.DisplayName -eq $quicName } | Remove-NetFirewallRule
    New-NetFirewallRule -DisplayName $quicName -Direction Outbound -Action Block -Protocol UDP -RemotePort 443 | Out-Null
} elseif ($env:PERDE_QUIC -eq 'allow') {
    Get-NetFirewallRule -PolicyStore PersistentStore -ErrorAction SilentlyContinue | Where-Object { $_.DisplayName -eq $quicName } | Remove-NetFirewallRule
}
if ($env:PERDE_POLICY -eq 'block') {
    if (!$backup) {
        $profiles = @(Get-NetFirewallProfile -PolicyStore PersistentStore | ForEach-Object {
            [pscustomobject]@{ Name = [string]$_.Name; Action = [string]$_.DefaultOutboundAction }
        })
        if ($profiles.Count -ne 3) { throw 'Missing firewall profile' }
        if (!(Test-Path -LiteralPath $key)) { New-Item -Path $key | Out-Null }
        New-ItemProperty -LiteralPath $key -Name OutboundBackup -PropertyType String -Value (ConvertTo-Json -InputObject $profiles -Compress) -Force | Out-Null
    }
    Get-NetFirewallRule -PolicyStore PersistentStore -ErrorAction SilentlyContinue | Where-Object { $_.DisplayName -in $names } | Remove-NetFirewallRule
    New-NetFirewallRule -DisplayName $names[0] -Direction Outbound -Action Allow -Program $env:PERDE_BINARY | Out-Null
    New-NetFirewallRule -DisplayName $names[1] -Direction Outbound -Action Allow -RemoteAddress '127.0.0.0/8','::1' | Out-Null
    Set-NetFirewallProfile -Profile Domain,Private,Public -DefaultOutboundAction Block
    $active = @(Get-NetFirewallProfile -PolicyStore ActiveStore | Where-Object { $_.Enabled -eq 'True' -and $_.DefaultOutboundAction -eq 'Block' })
    if ($active.Count -ne 3) { throw 'Outbound policy not active' }
} elseif ($env:PERDE_POLICY -eq 'restore' -and $backup) {
    foreach ($entry in ($backup | ConvertFrom-Json)) {
        Set-NetFirewallProfile -Profile $entry.Name -DefaultOutboundAction $entry.Action
        $profile = Get-NetFirewallProfile -Profile $entry.Name -PolicyStore PersistentStore
        if ([string]$profile.DefaultOutboundAction -ne $entry.Action) { throw 'Profile restore failed' }
    }
    Get-NetFirewallRule -PolicyStore PersistentStore -ErrorAction SilentlyContinue | Where-Object { $_.DisplayName -in $names } | Remove-NetFirewallRule
    Remove-ItemProperty -LiteralPath $key -Name OutboundBackup
}
