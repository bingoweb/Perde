# Embedded in the client. Undoes what Perde 0.1.9 and earlier changed in Windows
# Firewall; newer versions never touch it.
$ErrorActionPreference = 'Stop'
$key = 'HKLM:\SOFTWARE\Perde'
$names = @('Perde Kill Switch', 'Perde Kill Switch Program', 'Perde Kill Switch Loopback', 'Perde QUIC Engeli')
# An older client that was just stopped may still have its own script running.
$lock = New-Object System.Threading.Mutex($false, 'Global\PerdePolicy')
try {
    if (!$lock.WaitOne(30000)) { throw 'Another policy run is still active' }
} catch [System.Threading.AbandonedMutexException] {
    # The previous run was killed; the lock is ours now.
}
if (Test-Path -LiteralPath $key) {
    $backup = (Get-ItemProperty -LiteralPath $key).OutboundBackup
    if ($backup) {
        foreach ($entry in ($backup | ConvertFrom-Json)) {
            Set-NetFirewallProfile -Profile $entry.Name -DefaultOutboundAction $entry.Action
            $current = Get-NetFirewallProfile -Profile $entry.Name -PolicyStore PersistentStore
            if ([string]$current.DefaultOutboundAction -ne $entry.Action) { throw 'Profile restore failed' }
        }
    }
}
Get-NetFirewallRule -PolicyStore PersistentStore -ErrorAction SilentlyContinue | Where-Object { $_.DisplayName -in $names } | Remove-NetFirewallRule
if (Test-Path -LiteralPath $key) { Remove-Item -LiteralPath $key }
