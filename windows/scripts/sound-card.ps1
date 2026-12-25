# Virtuelle Soundkarte für den Selbsttest audio, nur für die CI: installiert einen Treiber und ändert Einstellungen.
# Die Rechner von GitHub haben kein Tongerät. VB-CABLE (Donationware, https://vb-audio.com/Cable/) gibt am Mikrofon wieder aus,
# was Programme abspielen. Das Gerät legt devcon an, das Werkzeug liegt dem Treiber Scream bei
# (https://github.com/duncanthrax/scream). Beide Pakete in festem Stand, verglichen wird die Prüfsumme.
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
if (-not $env:GITHUB_ACTIONS) { throw "Nur für die CI: installiert einen Treiber." }
$work = (New-Item -ItemType Directory -Force (Join-Path $env:RUNNER_TEMP "soundkarte")).FullName

function Get-Zip([string]$Name, [string]$Url, [string]$Sha256) {
  $zip = Join-Path $work "$Name.zip"
  Invoke-WebRequest $Url -OutFile $zip -MaximumRetryCount 3 -RetryIntervalSec 5 -TimeoutSec 60
  $actual = (Get-FileHash $zip -Algorithm SHA256).Hash
  if ($actual -ne $Sha256) { throw "$Name hat die Prüfsumme $actual statt $Sha256" }
  Expand-Archive $zip (Join-Path $work $Name) -Force
  Join-Path $work $Name
}

$cable = Get-Zip "cable" "https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack46.zip" "bc44e8974191a5a2427d6c979e2dab08dbb09925f3f435dfa2f0ba3e45b6eb90"
$scream = Get-Zip "scream" "https://github.com/duncanthrax/scream/releases/download/4.0/Scream4.0.zip" "fa33e25f9a46c61e4e0cd83362c51c3d2a45c6fe4091aad7507e240e40f1a520"
$arch = if ([Runtime.InteropServices.RuntimeInformation]::OSArchitecture -eq "Arm64") { "arm64" } else { "x64" }

# Ohne diesen Wert bleibt stumm, wer aufnimmt, was aus dem Ausgabegerät kommt.
$key = New-Item "HKLM:\SOFTWARE\VB-Audio\Cable" -Force
New-ItemProperty $key.PSPath -Name VBAudioCableWDM_LoopBack -Value 1 -PropertyType DWord -Force | Out-Null
# Mikrofon für den Rechner erlauben. Für den Benutzer stellt es der Test selbst um.
$key = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone"
if (-not (Test-Path $key)) { New-Item $key -Force | Out-Null }
Set-ItemProperty $key -Name Value -Value "Allow"

# Fragt Windows nach, ob es dem Treiber trauen soll, antwortet hier niemand: nach 90 s aufgeben.
$devcon = Join-Path $scream "Install\helpers\devcon-$arch.exe"
$setup = Start-Process $devcon -ArgumentList @("install", "`"$cable\vbMmeCable64_win10.inf`"", "VBAudioVACWDM") -PassThru -NoNewWindow
if (-not $setup.WaitForExit(90000)) {
  $setup.Kill()
  throw "Der Treiber lässt sich nicht ohne Rückfrage installieren."
}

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
