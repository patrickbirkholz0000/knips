# Gemeinsam für sound-card.ps1 und second-screen.ps1, nur für die CI: Treiber laden und Geräte anlegen, die es auf den
# Rechnern von GitHub nicht gibt. Alle Pakete in festem Stand, verglichen wird die Prüfsumme.
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
if (-not $env:GITHUB_ACTIONS) { throw "Nur für die CI: installiert einen Treiber." }
$work = (New-Item -ItemType Directory -Force (Join-Path $env:RUNNER_TEMP "treiber")).FullName
$arm = [Runtime.InteropServices.RuntimeInformation]::OSArchitecture -eq "Arm64"

# Lädt ein Paket und gibt den Ordner zurück, in dem es ausgepackt liegt.
function Get-Zip([string]$Name, [string]$Url, [string]$Sha256) {
  $zip = Join-Path $work "$Name.zip"
  Invoke-WebRequest $Url -OutFile $zip -MaximumRetryCount 3 -RetryIntervalSec 5 -TimeoutSec 60
  $actual = (Get-FileHash $zip -Algorithm SHA256).Hash
  if ($actual -ne $Sha256) { throw "$Name hat die Prüfsumme $actual statt $Sha256" }
  Expand-Archive $zip (Join-Path $work $Name) -Force
  Join-Path $work $Name
}

# Legt ein Gerät an. Das Werkzeug dafür, devcon, liegt dem Treiber Scream bei (https://github.com/duncanthrax/scream).
function Add-Device([string]$Inf, [string]$HardwareId) {
  $scream = Get-Zip "scream" "https://github.com/duncanthrax/scream/releases/download/4.0/Scream4.0.zip" "fa33e25f9a46c61e4e0cd83362c51c3d2a45c6fe4091aad7507e240e40f1a520"
  $devcon = Join-Path $scream "Install\helpers\devcon-$(if ($arm) { 'arm64' } else { 'x64' }).exe"
  $setup = Start-Process $devcon -ArgumentList @("install", "`"$Inf`"", $HardwareId) -PassThru -NoNewWindow
  # Fragt Windows nach, ob es dem Treiber trauen soll, antwortet hier niemand: nach 90 s aufgeben.
  if (-not $setup.WaitForExit(90000)) {
    $setup.Kill()
    throw "Der Treiber lässt sich nicht ohne Rückfrage installieren."
  }
}
