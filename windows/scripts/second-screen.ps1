# Zweiter, virtueller Bildschirm mit HDR für den Selbsttest monitors, nur für die CI: installiert einen Treiber.
# Virtual Display Driver (MIT, https://github.com/VirtualDrivers/Virtual-Display-Driver).
. (Join-Path $PSScriptRoot "ci-driver.ps1")

$release = "https://github.com/VirtualDrivers/Virtual-Display-Driver/releases/download/26.12.3"
$driver = if ($arm) {
  Get-Zip "bildschirm" "$release/VirtualDisplayDriver-ARM64.Driver.Only.zip" "7cab01391c58219fd37d04d01114a1f9b55241c321b3b0b074ffbaa3868c2274"
} else {
  Get-Zip "bildschirm" "$release/VirtualDisplayDriver-x64.Driver.Only.zip" "9238068c6288e05445381e7bfb111d71e1a554d44f5f9293d5156d181c83c066"
}
$inf = (Get-ChildItem $driver -Recurse -Filter "MttVDD.inf" | Select-Object -First 1).FullName
$files = Split-Path $inf

# Auflösungen und Farbtiefe liest der Treiber von hier.
$settings = New-Item -ItemType Directory -Force "C:\VirtualDisplayDriver"
Copy-Item (Join-Path $files "vdd_settings.xml") $settings.FullName -Force

# Dem Herausgeber vorab vertrauen, sonst fragt Windows nach.
$signature = Get-AuthenticodeSignature (Join-Path $files "MttVDD.cat")
Write-Host "Signatur: $($signature.Status), $($signature.SignerCertificate.Subject)"
$store = [Security.Cryptography.X509Certificates.X509Store]::new("TrustedPublisher", "LocalMachine")
$store.Open("ReadWrite")
$store.Add($signature.SignerCertificate)
$store.Close()

Add-Device $inf "Root\MttVDD"
$deadline = (Get-Date).AddSeconds(30)
do {
  Start-Sleep 1
  $screens = @(Get-PnpDevice -Class Monitor -Status OK -ErrorAction SilentlyContinue)
  $adapter = @(Get-PnpDevice -Class Display -Status OK -ErrorAction SilentlyContinue | Where-Object InstanceId -like "ROOT\DISPLAY\*")
} until (($adapter.Count -ge 1 -and $screens.Count -ge 1) -or (Get-Date) -gt $deadline)
Get-PnpDevice -Class Display, Monitor -ErrorAction SilentlyContinue | Format-Table Status, Class, FriendlyName, InstanceId -AutoSize | Out-String | Write-Host
if ($adapter.Count -lt 1) { throw "Der Treiber läuft nicht." }
