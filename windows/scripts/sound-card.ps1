# Virtuelle Soundkarte für den Selbsttest audio, nur für die CI: installiert einen Treiber und ändert Einstellungen.
# VB-CABLE (Donationware, https://vb-audio.com/Cable/) gibt am Mikrofon wieder aus, was Programme abspielen.
. (Join-Path $PSScriptRoot "ci-driver.ps1")

$cable = Get-Zip "cable" "https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack46.zip" "bc44e8974191a5a2427d6c979e2dab08dbb09925f3f435dfa2f0ba3e45b6eb90"

# Ohne diesen Wert bleibt stumm, wer aufnimmt, was aus dem Ausgabegerät kommt.
$key = New-Item "HKLM:\SOFTWARE\VB-Audio\Cable" -Force
New-ItemProperty $key.PSPath -Name VBAudioCableWDM_LoopBack -Value 1 -PropertyType DWord -Force | Out-Null
# Mikrofon für den Rechner erlauben. Für den Benutzer stellt es der Test selbst um.
$key = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone"
if (-not (Test-Path $key)) { New-Item $key -Force | Out-Null }
Set-ItemProperty $key -Name Value -Value "Allow"

Add-Device (Join-Path $cable "vbMmeCable64_win10.inf") "VBAudioVACWDM"

# Neu starten, damit der Tondienst das Gerät gleich findet. Auf Windows Server läuft er von Haus aus nicht.
"AudioEndpointBuilder", "Audiosrv" | Set-Service -StartupType Automatic
Restart-Service AudioEndpointBuilder -Force
Start-Service Audiosrv
$deadline = (Get-Date).AddSeconds(30)
do {
  Start-Sleep 1
  $ends = @(Get-PnpDevice -Class AudioEndpoint -Status OK -ErrorAction SilentlyContinue)
} until ($ends.Count -ge 2 -or (Get-Date) -gt $deadline)
Get-PnpDevice -Class MEDIA, AudioEndpoint -ErrorAction SilentlyContinue | Format-Table Status, Class, FriendlyName -AutoSize | Out-String | Write-Host
if ($ends.Count -lt 2) { throw "Ausgabegerät und Mikrofon fehlen." }
