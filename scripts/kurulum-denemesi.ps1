# Installs, upgrades, starts and removes Perde. CI only: it changes the machine.
param(
    [Parameter(Mandatory)][string]$Setup,
    [Parameter(Mandatory)][string]$Build
)
$ErrorActionPreference = 'Stop'
if (-not $env:CI) { throw 'Bu betik yalnız CI makinesinde çalışır: Perde kurar ve kaldırır.' }
$app = Join-Path $env:ProgramFiles 'Perde'
$quiet = '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'

function Invoke-Setup([string]$File, [string[]]$Extra) {
    $run = Start-Process -FilePath $File -ArgumentList ($quiet + $Extra) -Wait -PassThru
    if ($run.ExitCode -ne 0) { throw "$File $($run.ExitCode) ile bitti" }
}
function Assert-That([bool]$Ok, [string]$What) {
    if (-not $Ok) { throw "Olmadı: $What" }
    Write-Host "Tamam: $What"
}

# The published version first, so that the new one is installed as an upgrade.
gh release download --repo $env:GITHUB_REPOSITORY --pattern 'Perde-Setup-*.exe' --dir published
if ($LASTEXITCODE -ne 0) { throw 'yayındaki kurulum indirilemedi' }
Invoke-Setup (Get-ChildItem published/Perde-Setup-*.exe).FullName @()
Assert-That (Test-Path "$app/perde-client.exe") 'yayındaki sürüm kuruldu'

# Upgrade over a running copy and its watchdog, with a logon task that an older
# version registered for a copy installed elsewhere.
$old = Start-Process "$app/perde-client.exe" -PassThru
Start-Sleep -Seconds 8
Assert-That (-not $old.HasExited) 'yayındaki sürüm açıldı'
schtasks /Create /TN Perde /TR 'C:\Users\Public\perde-client.exe' /SC ONLOGON /RL HIGHEST /F | Out-Null
Assert-That ($LASTEXITCODE -eq 0) 'başka klasörü gösteren bir oturum açma görevi kuruldu'

# Once Perde has connected, Windows keeps the driver file locked after it stops.
# No tunnel comes up here, so the lock is made by hand.
$driver = [IO.File]::Open("$app/WinDivert64.sys", 'Open', 'Read', 'Read')
try { Invoke-Setup $Setup @() } finally { $driver.Dispose() }
$shipped = Join-Path $PSScriptRoot '../crates/perde-client/resources/windivert/WinDivert64.sys'
Assert-That ((Get-FileHash "$app/WinDivert64.sys").Hash -eq (Get-FileHash $shipped).Hash) 'kilitli sürücü dosyası yükseltmeyi durdurmadı'
Assert-That ($old.HasExited) 'yükseltme çalışan sürümü durdurdu'
Assert-That (-not (Get-Process perde-client -ErrorAction SilentlyContinue)) 'gözcü süreç de kapandı'
$task = (Get-ScheduledTask -TaskName Perde).Actions.Execute
Assert-That ($task -eq (Join-Path $app 'perde-client.exe')) 'oturum açma görevi kurulu programı gösteriyor'
$installed = (Get-FileHash "$app/perde-client.exe").Hash
Assert-That ($installed -eq (Get-FileHash $Build).Hash) 'yeni sürüm üstüne kuruldu'

$write = [Security.AccessControl.FileSystemRights]'WriteData, AppendData, Delete, ChangePermissions'
$open = (Get-Acl $app).Access | Where-Object {
    "$($_.IdentityReference)" -eq 'BUILTIN\Users' -and $_.AccessControlType -eq 'Allow' -and ($_.FileSystemRights -band $write)
}
Assert-That (-not $open) 'program klasörüne yalnız yöneticiler yazabiliyor'

Invoke-Setup $Setup @('/CURRENTUSER')
Assert-That (-not (Test-Path "$env:LOCALAPPDATA/Programs/Perde")) 'kullanıcıya özel kurulum yapılamıyor'

$restore = Start-Process "$app/perde-client.exe" -ArgumentList '--geri-al' -Wait -PassThru
Assert-That ($restore.ExitCode -eq 0) 'güvenlik filtreleri kaldırılabiliyor'

# Saved settings, so that the protected copy is made. The kill switch stays off:
# it must not cut this machine off.
New-Item "$env:APPDATA/Perde" -ItemType Directory -Force | Out-Null
'{"server_url":"wss://perde.invalid/tunnel","token":"ci-deneme","kill_switch":false,"auto_start":false}' |
    Set-Content "$env:APPDATA/Perde/config.json" -Encoding utf8NoBOM

$running = Start-Process "$app/perde-client.exe" -PassThru
Start-Sleep -Seconds 8
Assert-That (-not $running.HasExited) 'kurulan program açılıyor'
Assert-That (Test-Path "$app/state/protection-*.state") 'durum dosyaları program klasöründe'
$kept = Get-Content "$app/settings.json" -Raw
Assert-That ($kept -match 'perde\.invalid' -and $kept -notmatch 'ci-deneme') 'ayarların korunan kopyasında anahtar yok'

# The uninstaller has to stop the running program itself.
Start-Process "$app/unins000.exe" -ArgumentList $quiet -Wait
foreach ($second in 1..60) {
    if (-not (Test-Path $app)) { break }
    Start-Sleep -Seconds 1
}
Assert-That ($running.HasExited) 'kaldırma çalışan programı durdurdu'
Assert-That (-not (Test-Path $app)) 'kaldırınca program klasörü silindi'
Assert-That (-not (Test-Path "$env:ProgramData/Perde")) 'eski durum klasörü silindi'
schtasks /Query /TN Perde 2>$null | Out-Null
Assert-That ($LASTEXITCODE -ne 0) 'oturum açma görevi kalmadı'
exit 0
