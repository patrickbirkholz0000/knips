# Alle Selbsttests nacheinander, je mit Zeitlimit. Ergebnis: <Out>\<test>\ (Bilder) + <Out>\<test>.log,
# Zusammenfassung in <Out>\ergebnis.txt. Exit 1, wenn ein Test fehlschlägt.
param(
  [string]$Exe = "target/release/knips.exe",
  [string]$Out = "shots",
  [string[]]$Tests = @("detect", "output", "selection", "firstshot", "capture", "record", "track", "video", "perf", "hotkeys", "hotkeyrecord", "clipboard", "import", "overlay", "telemetry", "render", "ui", "links", "nomedia", "oldwin", "sharing", "storage", "safety", "quit", "crash", "cards", "update", "output+", "import+", "video+", "storage+", "safety+", "crash+", "cards+", "screens", "soak", "sound", "audio", "monitors", "access")
)
# Auswahl als eine Zeichenkette („selection firstshot ui“ oder mit Kommas), z. B. aus der CI.
if ($Tests.Count -eq 1 -and $Tests[0] -match "[\s,]") { $Tests = $Tests[0] -split "[\s,]+" | Where-Object { $_ } }
$ErrorActionPreference = "Continue"
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$exePath = (Resolve-Path $Exe).Path
$summary = @()
$failed = 0
$card = $null
# „output+“ ist derselbe Test in einem Ordner, wie ihn echte Benutzer haben: Umlaute, Leerzeichen und Zeichen, die in Adressen und
# Mustern etwas bedeuten. Auf den Rechnern von GitHub heißt der Benutzer schlicht „runneradmin“.
$special = "Jürgen O'Groß & Söhne [1] #2 100%20 日本"
foreach ($name in $Tests) {
  $test = $name.TrimEnd("+")
  $parent = (Resolve-Path $Out).Path
  if ($name.EndsWith("+")) { $parent = Join-Path $parent $special }
  $dir = Join-Path $parent $test
  New-Item -ItemType Directory -Force -Path $dir | Out-Null
  $log = Join-Path (Resolve-Path $Out).Path "$name.log"
  $err = Join-Path (Resolve-Path $Out).Path "$name.err.log"
  $argList = @("--selftest", $test, "`"$dir`"")
  if ($test -eq "record") { $argList += "3" }
  # sound nimmt in der CI von echten Geräten auf: Ein zweites Programm spielt dafür einen Ton ab. audio prüft danach, was Knips
  # sagt, wenn das Mikrofon nicht erlaubt ist. Ohne Soundkarte bleiben erzeugte Töne.
  if ($test -in "sound", "audio" -and $env:GITHUB_ACTIONS -and $null -eq $card) {
    try {
      & (Join-Path $PSScriptRoot "sound-card.ps1")
      $card = $true
      $env:KNIPS_TEST_TONE = "1030"
    } catch {
      $card = $false
      Write-Host "::warning::Keine virtuelle Soundkarte, echte Tongeräte bleiben ungeprüft: $_"
    }
  }
  $player = $null
  if ($test -eq "sound" -and $card) {
    $player = Start-Process -FilePath $exePath -ArgumentList @("--selftest", "ton", "`"$dir`"", $env:KNIPS_TEST_TONE) -PassThru -NoNewWindow -RedirectStandardOutput (Join-Path $dir "ton.log") -RedirectStandardError (Join-Path $dir "ton.err.log")
    Start-Sleep 3
  }
  # monitors braucht einen zweiten Bildschirm. Ohne ihn hat der Test nichts zu prüfen.
  if ($test -eq "monitors" -and $env:GITHUB_ACTIONS) {
    try {
      & (Join-Path $PSScriptRoot "second-screen.ps1")
    } catch {
      Write-Host "::warning::Kein zweiter Bildschirm, mehrere Bildschirme und HDR bleiben ungeprüft: $_"
    }
  }
  $sw = [Diagnostics.Stopwatch]::StartNew()
  $p = Start-Process -FilePath $exePath -ArgumentList $argList -PassThru -NoNewWindow -RedirectStandardOutput $log -RedirectStandardError $err
  # soak wiederholt alles oft hintereinander.
  $done = $p.WaitForExit($(if ($test -eq "soak") { 420000 } else { 240000 }))
  $sw.Stop()
  if (-not $done) {
    Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
    $status = "ZEITÜBERSCHREITUNG"
  } elseif ($p.ExitCode -eq 0) {
    $status = "OK"
  } else {
    $status = "FEHLER ($($p.ExitCode))"
  }
  if ($player) {
    if ($player.HasExited) { Write-Host "::warning::Das andere Programm spielt keinen Ton: $(Get-Content (Join-Path $dir "ton.log") -ErrorAction SilentlyContinue | Select-Object -Last 1)" }
    Stop-Process -Id $player.Id -Force -ErrorAction SilentlyContinue
  }
  if ($status -ne "OK") { $failed++ }
  $line = "{0,-10} {1,-20} {2,6:N1} s" -f $name, $status, $sw.Elapsed.TotalSeconds
  $summary += $line
  Write-Host "::group::$name — $status"
  Get-Content $log -ErrorAction SilentlyContinue | Write-Host
  Get-Content $err -ErrorAction SilentlyContinue | Select-Object -Last 40 | Write-Host
  Write-Host "::endgroup::"
}
# Sandbox-Daten nicht ins Artefakt
Get-ChildItem -Path $Out -Recurse -Directory -Filter sandbox | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
$summary | Set-Content (Join-Path $Out "ergebnis.txt")
Write-Host ""
$summary | ForEach-Object { Write-Host $_ }
if ($failed -gt 0) { exit 1 }
