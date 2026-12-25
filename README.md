<img src="design/app-icon-1024.png" width="88" height="88" alt="Symbol von Knips: vier Auswahl-Ecken um einen Zensurbalken">

# Knips

Screenshots und Bildschirmvideos für macOS und Windows, mit Zensur für Bilder **und** Videos.
Kostenlos, quelloffen (GPL-3.0), ohne Konto. Alles läuft auf deinem Rechner.

![Der Bild-Editor von Knips unter macOS: Telefonnummer, Teil der IBAN und ein API-Schlüssel sind mit schwarzen Balken zensiert](docs/bilder/editor.png)

- **macOS:** native Menüleisten-App in Swift (ScreenCaptureKit, Vision), ab macOS 14.
- **Windows:** dieselbe App mit Tauri 2, Rust und React, für Windows 10 und 11.

Die Oberfläche ist auf Deutsch. [English version below](#english).

## Funktionen

**Aufnehmen**

- Bereich, Fenster oder ganzer Bildschirm. Die Auswahl läuft auf dem eingefrorenen Bildschirm, mit Lupe.
- Letzten Bereich wiederholen, Text aus einem Bereich erfassen (Texterkennung auf dem Gerät).
- Scroll-Screenshots: Bereich wählen, scrollen, Knips setzt die Ausschnitte pixelgenau zusammen.
- Bildschirmvideo als MP4: 30 oder 60 fps, Countdown, Mauszeiger, Klicks hervorheben, optional
  Kommentar über das Mikrofon. Standardmäßig in Bildschirmgröße, auf Wunsch HEVC. Auf dem Mac brauchen
  Klick-Hervorhebung und Mikrofon macOS 15.
- Das Video nimmt auch den Computerton auf, etwa die Gegenseite in einem Videocall (abschaltbar). Mit
  Mikrofon landen beide in einer Tonspur.
- Stürzt der Rechner mitten in einer Aufnahme ab, legt Knips sie beim nächsten Start ab. Es fehlen höchstens die
  letzten Sekunden.
- Mehrere Bildschirme, auch hochkant und mit verschiedener Skalierung. Unter Windows stimmen die Farben auch
  mit HDR.
- Bild aus der Zwischenablage als schwebendes Fenster anpinnen, Bilddateien im Editor öffnen.

**Nach der Aufnahme**

- Karten unten links: Klick öffnet den Editor. Knöpfe zum Kopieren, Anpinnen, Text kopieren, im
  Finder bzw. Explorer zeigen und Löschen. Karten lassen sich in andere Apps ziehen und blenden auf
  Wunsch nach einer frei wählbaren Zeit aus.
- Verlauf aller Aufnahmen mit Filter nach Bildern, Videos und GIFs.

**Bild-Editor**

- Pfeil, Rechteck, Ellipse, Linie, Text, Nummerierung, Markieren, Zuschneiden, Zoom.
- Hintergrund und Rahmen: Farbverlauf, Abstand, abgerundete Ecken, Schatten.
- Zensur als Balken (Standard), Verpixeln oder Unschärfe. Ein Klick auf Text legt den Balken über die
  Zeile, mit ⌥ bzw. Alt nur über das Wort.
- Auto-Zensur (in den Einstellungen einschaltbar): findet E-Mail-Adressen, IBANs, Telefonnummern,
  Kartennummern, API-Schlüssel und IP-Adressen per Texterkennung.
- „Text kopieren“ lässt zensierte und weggeschnittene Stellen weg.

**Video-Editor**

- Kürzen, Zensurfelder mit eigenem Zeitbereich, Auto-Zensur.
- Zensurbalken, die bewegtem Inhalt folgen, zum Beispiel beim Scrollen.
- Export als MP4 oder GIF.

**Ablage**

- Gespeichert und geteilt wird immer die gerenderte, also bereits zensierte Fassung. Kopieren und
  Herausziehen geben nie das Original weiter. Liegt eine Aufnahme noch in der Zwischenablage, wenn du sie
  im Editor zensierst und speicherst, ersetzt Knips sie dort durch die zensierte Fassung.
- Das Original bleibt mit dem Bearbeitungsstand getrennt erhalten (Standard: 30 Tage), damit sich eine
  Zensur später noch ändern lässt.
- PNG oder JPEG. Standard ist „Automatisch“: auf Retina-Bildschirmen (unter Windows über 100 % Skalierung) die volle
  Auflösung mit höchstens 256 Farben, wenn man keinen Unterschied sieht. Die Datei ist dann etwa so groß wie in
  Bildschirmgröße, aber scharf. Bei Fotos und Videobildern bleibt es bei allen Farben. Auf Wunsch immer
  Bildschirmgröße (1×) oder volle Auflösung, verlustfrei.

## Systemvoraussetzungen

**macOS:** macOS 14 Sonoma oder neuer, Apple Silicon und Intel. Mikrofon in Aufnahmen und
Klick-Hervorhebung ab macOS 15.

**Windows:** Windows 10 ab Version 2004 (empfohlen 22H2) oder Windows 11, 64 Bit (x64).

- Windows 11 auf ARM läuft über die x64-Emulation (nicht getestet). Windows 10 auf ARM wird nicht
  unterstützt.
- N- und KN-Editionen: Screenshots gehen, für Videos braucht es das Media Feature Pack.
- Microsoft Edge WebView2: Fehlt sie, lädt der Installer sie nach. Dafür ist Internet nötig.
- HEVC-Videos brauchen die HEVC-Videoerweiterungen.

Die Oberfläche gibt es auf beiden Systemen nur auf Deutsch.

## Download & Installation

Fertige Pakete gibt es unter [Releases](https://github.com/patrickbirkholz0000/knips/releases/latest).

### macOS

Voraussetzung: macOS 14 (Sonoma) oder neuer, Apple Silicon oder Intel.

1. `Knips-….dmg` laden, öffnen und Knips in den Ordner „Programme“ ziehen.
2. Knips starten. Es erscheint als Symbol in der Menüleiste, nicht im Dock.
3. **Bildschirmaufnahme erlauben:** Knips zeigt beim ersten Start, wie es geht. Der Schalter liegt unter
   Systemeinstellungen → Datenschutz & Sicherheit → Bildschirm- & Systemaudioaufnahme. Danach Knips
   einmal neu starten.
4. **Mikrofon** fragt macOS erst, wenn du Videos mit Kommentar aufnimmst (ab macOS 15).
5. Knips fragt beim Start, ob es die macOS-Kürzel ⇧⌘3, ⇧⌘4 und ⇧⌘5 übernehmen darf. Rückgängig unter
   Einstellungen → Tastaturkürzel → „macOS-Kürzel wiederherstellen“.
6. **Updates** lädt Knips selbst und installiert sie beim Beenden (siehe [Datenschutz](#datenschutz)). Version
   1.0.0 und 1.0.1 können das noch nicht: von dort einmal von Hand aktualisieren, also das neue DMG laden und
   Knips in „Programme“ ersetzen.

### Windows

Voraussetzung: Windows 10 ab Version 2004 oder Windows 11, 64 Bit (siehe [Systemvoraussetzungen](#systemvoraussetzungen)). Knips installiert sich nur für deinen Benutzer und braucht
keine Administratorrechte. Fehlt die Microsoft-WebView2-Laufzeit (unter Windows 11 vorinstalliert), lädt
der Installer sie von Microsoft nach. Drei Wege, alle mit demselben Installer:

1. **winget** (sobald Knips im Windows-Paketmanager aufgenommen ist):

   ```
   winget install PatrickBirkholz.Knips
   ```

2. **PowerShell:**

   ```
   irm https://knips.velno.ai/install.ps1 | iex
   ```

   Das Skript holt den Installer der neuesten Version von der Releases-Seite, prüft seine
   SHA-256-Prüfsumme und, sobald die Installer signiert sind, die Signatur, installiert ohne Rückfragen und
   startet Knips. Die heruntergeladene Datei löscht es danach wieder. Eine SmartScreen-Warnung erscheint
   dabei nicht, weil die Datei nicht über den Browser kommt. Sieh dir das Skript vorher an:
   [windows/install.ps1](windows/install.ps1), oder öffne <https://knips.velno.ai/install.ps1> im Browser
   (dieselbe Datei). Eine bestimmte Version:
   `& ([scriptblock]::Create((irm https://knips.velno.ai/install.ps1))) -Version 1.0.0`.

3. **Installer von der Releases-Seite:** `Knips_…_x64-setup.exe` laden und ausführen. Solange der
   Installer nicht signiert ist, meldet SmartScreen „Der Computer wurde durch Windows geschützt“. Dann auf
   „Weitere Informationen“ und „Trotzdem ausführen“ klicken. Lade den Installer nur von der Releases-Seite
   dieses Repos. `Get-FileHash .\Knips_…_x64-setup.exe` muss den Wert aus der `.sha256`-Datei daneben
   ergeben.

Danach:

- Knips liegt im Infobereich der Taskleiste und startet ab dann mit Windows (abschaltbar unter
  Einstellungen → Allgemein → „Mit Windows starten“ oder im Task-Manager).
- Windows 11 versteckt neue Symbole hinter dem Pfeil in der Taskleiste. Damit das von Knips immer zu sehen ist:
  Einstellungen → Start → „Immer zeigen …“. Die Einstellungen öffnen sich auch, wenn du Knips noch einmal startest.
- Unter Windows 11 öffnet die Druck-Taste den Bildschirmausschnitt. Knips fragt beim ersten Start, ob es
  die Taste übernehmen darf. Zurückgeben lässt sie sich unter Einstellungen → Tastaturkürzel.
- **Updates:** Knips sucht einmal am Tag nach einer neuen Version und lädt sie im Hintergrund. Installiert wird
  sie, wenn du Knips beendest, oder sofort mit „Neu starten und aktualisieren“ (im Menü und unter Einstellungen →
  Über Knips). Abschalten: Einstellungen → Über Knips → „Automatisch aktualisieren“. Fassungen bis 1.0.1 können
  das noch nicht; sie einmal von Hand auf die neue Version bringen (Installer oder PowerShell wie oben).
- **Deinstallieren:** Einstellungen → Apps → Installierte Apps → Knips → Deinstallieren (oder
  `winget uninstall PatrickBirkholz.Knips`).

## Kurzbefehle

| Aktion | macOS | Windows |
|---|---|---|
| Bereich aufnehmen | ⇧⌘4 | Druck |
| Fenster aufnehmen | ⇧⌘2 | Alt+Druck |
| Ganzer Bildschirm | ⇧⌘3 | Strg+Druck |
| Bildschirmvideo starten/stoppen | ⇧⌘5 | Umschalt+Druck |

Alle Kürzel lassen sich in den Einstellungen ändern. Letzter Bereich, Text erfassen, Scroll-Screenshot
und Anpinnen haben kein Standardkürzel, lassen sich aber belegen. Unter Windows setzt der Knopf
„Mac-Belegung“ die Kürzel auf Win+Umschalt+4/2/3/5.

**Bei der Auswahl:** Leertaste wechselt in den Fenstermodus, ⏎ bzw. Eingabe nimmt den ganzen
Bildschirm, Esc bricht ab, ⇧ bzw. Umschalt zieht ein Quadrat.

**Im Editor:** V Auswählen, A Pfeil, R Rechteck, O Ellipse, L Linie, T Text, N Nummerierung,
H Markieren, X Zensieren, C Zuschneiden. Zoom mit ⌘+ / ⌘− / ⌘0 / ⌘1 (Windows: Strg).

**Links:** `knips://area`, `window`, `fullscreen`, `last`, `record`, `text`, `scroll`, `pin`, `menu`,
`history` und `settings`, zum Beispiel für Raycast, Stream Deck, Kurzbefehle oder AutoHotkey. Solche Links kann
jede App und jede Webseite öffnen. Deshalb fragt Knips vor `fullscreen`, `last` und `record` immer nach und nennt die
App, die den Link geöffnet hat. Abschalten lässt sich das nicht. Was per Link aufgenommen wird, landet nicht
von selbst in der Zwischenablage; erkannter Text erst, wenn du in der Rückfrage zustimmst.

## Datenschutz

Knips arbeitet vollständig auf deinem Rechner. Es gibt kein Konto, keine Cloud und keinen Upload.
Screenshots, Videos und die Texterkennung (macOS: Vision, Windows: Windows.Media.Ocr) bleiben auf dem
Gerät.

| | macOS | Windows |
|---|---|---|
| Fertige Dateien, immer zensiert (Ordner einstellbar) | `~/Pictures/Knips` | `Bilder\Knips` |
| Originale und Bearbeitungsstand (Standard: 30 Tage) | `~/Library/Application Support/Knips/items/` | `%LOCALAPPDATA%\de.birkgroup.knips\items\` |
| Einstellungen | Benutzereinstellungen `de.birkgroup.knips` | `%APPDATA%\de.birkgroup.knips\settings.json` |

Teilst du deinen Bildschirm (Teams, Zoom, Discord, OBS), sehen die anderen die Knips-Fenster wie jedes andere
Fenster. Soll der Editor mit unzensierten Originalen nicht im Stream auftauchen, schalte in den Einstellungen unter
Datenschutz „In Bildschirmübertragungen verbergen“ ein. Knips' eigene Bildschirmfotos zeigen nie Knips-Fenster.

### Updates

Knips fragt einmal am Tag bei GitHub nach einer neuen Version. GitHub sieht dabei deine IP-Adresse; Knips sendet
dabei nichts weiter: keine Kennung, keine Zähler, keine Angaben zum Rechner, keine Cookies. Abgefragt wird nur eine
Datei am neuesten Release dieses Repos (`appcast.xml` auf dem Mac, `latest.json` unter Windows). Eine neue Version
lädt Knips im Hintergrund, prüft ihre Signatur und installiert sie, wenn du Knips beendest, oder sofort mit „Neu
starten und aktualisieren“. Abschalten lässt sich das unter Einstellungen → Über Knips → „Automatisch
aktualisieren“; „Jetzt nach Updates suchen“ geht dann weiterhin von Hand. Entwickler-Builds, Selbsttests und die CI
fragen nie. Dafür nutzt Knips auf dem Mac [Sparkle](https://sparkle-project.org) (MIT-Lizenz), unter Windows das
Updater-Plugin von Tauri (MIT/Apache-2.0).

### Anonyme Nutzungsstatistik (freiwillig)

Außer der Frage nach Updates ist das die einzige Verbindung ins Internet, die Knips selbst aufbaut, und sie ist
aus, bis du zustimmst.
Beim ersten Start fragt Knips einmal („Knips verbessern?“). Schließt du die Frage ohne Antwort, gilt das
als Nein, und Knips fragt beim nächsten Start noch einmal. Ändern kannst du die Wahl jederzeit in den
Einstellungen unter „Anonyme Nutzungsstatistik“.

Mit Zustimmung sendet Knips höchstens einmal am Tag eine kleine Nachricht an
`https://knips.velno.ai/v1/ping`. Sie enthält genau diese Felder:

| Feld | Beispiel | Bedeutung |
|---|---|---|
| `v` | `1` | Version des Formats |
| `app` | `knips` | immer gleich |
| `platform` | `macos` | `macos` oder `windows` |
| `channel` | `release` | `release`, bei Entwickler-Builds `dev` |
| `app_version`, `build` | `1.3.0`, `57` | Version von Knips |
| `os_version` | `15.1` | Version des Betriebssystems |
| `arch` | `arm64` | `arm64` oder `x86_64` |
| `lang` | `de` | Sprache, nur zwei Buchstaben |
| `install_id` | zufällige UUID | entsteht bei der Zustimmung, wird beim Widerruf gelöscht |
| `events` | `{"capture_area": 3}` | Zähler seit der letzten Nachricht |

Gezählt werden nur Aktionen, die du ausgeführt hast. Der Server verwirft alle anderen Namen:
`app_launch`, `capture_area`, `capture_window`, `capture_fullscreen`, `capture_last_area`,
`capture_scroll`, `capture_text`, `recording_start`, `recording_saved`, `editor_open`,
`video_editor_open`, `censor_manual`, `censor_auto`, `censor_smart`, `export_png`, `export_jpeg`,
`export_mp4`, `export_gif`, `copy_image`, `copy_text`, `pin`, `drag_out`, `history_open`,
`settings_open`.

**Nie gesendet** werden Bilder, Videos, Texte (auch kein erkannter Text), Dateinamen, Fenstertitel oder
Fensterinhalte, App-Namen, Bildschirmgrößen und Zeitmessungen.

**Auf dem Server** (Cloudflare Worker mit D1-Datenbank):

- Der Server läuft bei Cloudflare. Als Hoster verarbeitet Cloudflare technisch die Verbindungsdaten, also
  auch die IP-Adresse. Der Worker selbst speichert weder IP-Adresse noch User-Agent; gegen zu viele
  Anfragen dient die IP-Adresse nur kurz als Schlüssel in einem flüchtigen Zähler von Cloudflare.
  Gespeichert wird nur das Land als Kürzel aus zwei Buchstaben, das Cloudflare aus der Verbindung ableitet.
- Die `install_id` wird nie im Klartext gespeichert, nur als gesalzener Hash (SHA-256 mit geheimem Salz,
  gekürzt).
- Pro Tag und Installation gibt es eine Zeile mit Plattform, Kanal, Version, Betriebssystem,
  Architektur, Sprache, Land und den Zählern. Zeilen, die älter als 400 Tage sind, werden automatisch
  gelöscht.
- Widerrufst du, löscht Knips sofort die ID und alle noch nicht gesendeten Zähler. Bereits gesendete
  Tageszeilen laufen nach 400 Tagen aus.

Selbsttests, die Test-Sandbox und die CI senden nie. Entwickler-Builds senden nur, wenn
`KNIPS_TELEMETRY=1` gesetzt ist, und dann als `dev`. Der Server-Code liegt in diesem Repo:
[telemetry/README.md](telemetry/README.md).

Der Windows-Installer zeigt diesen Hinweis während der Installation, vor dem Lizenztext.

## Code signing policy

Die Windows-Fassung (App und Installer) wird über SignPath signiert, sobald Knips in das
Open-Source-Programm der SignPath Foundation aufgenommen ist. Die Aufnahme ist beantragt, bis dahin sind
die Installer unsigniert. Ab dann gilt:

Free code signing provided by [SignPath.io](https://about.signpath.io/), certificate by
[SignPath Foundation](https://signpath.org/).

- **Was signiert wird:** nur Dateien, die GitHub Actions aus dem Quellcode dieses Repos baut
  ([.github/workflows/release.yml](.github/workflows/release.yml)), also `knips.exe` und
  `Knips_X.Y.Z_x64-setup.exe`. Fremde Dateien im Installer (die Plugins des Installationsprogramms NSIS)
  werden nicht mit diesem Zertifikat signiert.
- **Freigabe:** Jede Signatur gibt der Approver in SignPath einzeln frei.
- **Rollen:**
  - Committer und Reviewer: [Patrick Birkholz](https://github.com/patrickbirkholz0000)
  - Approver: [Patrick Birkholz](https://github.com/patrickbirkholz0000)

  Änderungen von anderen (Pull Requests) prüft ein Reviewer, bevor sie übernommen werden.
- **Datenschutz:** siehe [Datenschutz](#datenschutz). Knips sendet nur nach ausdrücklicher Zustimmung eine
  anonyme Nutzungsstatistik, lässt sie jederzeit abschalten und zeigt den Hinweis schon im Installer.

## Selbst bauen

- **macOS:** `scripts/build.sh` baut `build/Knips.app`, `scripts/install.sh` installiert und startet sie.
- **Windows:** im Ordner `windows/` mit `pnpm install` und `pnpm tauri build`.

Voraussetzungen, Selbsttests und Regeln für Beiträge stehen in [CONTRIBUTING.md](CONTRIBUTING.md).
Sicherheitslücken bitte vertraulich melden, siehe [SECURITY.md](SECURITY.md).

## Lizenz

© 2026 Patrick Birkholz. Knips ist freie Software: Du kannst es unter den Bedingungen der GNU General
Public License, Version 3 oder (nach deiner Wahl) jeder späteren Version, weitergeben und verändern.
Knips wird ohne jede Gewährleistung bereitgestellt. Der vollständige Text steht in [LICENSE](LICENSE).

Die Mac-App enthält [Sparkle](https://sparkle-project.org) für die automatischen Updates (MIT-Lizenz); der
Lizenztext liegt der App bei (Einstellungen → Über Knips) und steht in
[Resources/Sparkle-LICENSE.txt](Resources/Sparkle-LICENSE.txt).

Die 256 Farben der Ausgabe „Automatisch“ wählt [libimagequant](https://github.com/ImageOptim/libimagequant)
(GPL v3 oder neuer): auf dem Mac die Fassung 2.18.0 in [Sources/CImageQuant](Sources/CImageQuant), unter Windows
das Rust-Paket `imagequant`. Der Lizenztext liegt der Mac-App bei und steht in
[Resources/libimagequant-LICENSE.txt](Resources/libimagequant-LICENSE.txt).

---

<img src="design/app-icon-1024.png" width="88" height="88" alt="Knips icon: four selection corners around a censor bar">

## English

Knips takes screenshots and screen recordings on macOS and Windows and lets you censor them, in images
**and** videos. Free, open source (GPL-3.0), no account, everything stays on your computer. The macOS
version is a native Swift menu-bar app (macOS 14+); the Windows version is built with Tauri 2, Rust and
React (Windows 10 and 11). The user interface is in German.

### Features

- Capture an area, a window or the whole screen on a frozen screen with a magnifier; repeat the last
  area, grab text from an area, scrolling screenshots.
- Screen recording to MP4 (30 or 60 fps, countdown, cursor, click highlights, optional microphone;
  on the Mac, click highlights and microphone need macOS 15). Recordings also include the computer's
  audio, such as the other side of a video call (can be turned off); with the microphone on, both end up
  in a single audio track. If the computer crashes while recording, Knips recovers the video on the next
  start; at most the last few seconds are missing.
- Several screens, including rotated ones and different scaling; on Windows, colours are right with HDR too.
- Cards in the bottom-left corner to open, copy, pin, drag out or delete a capture; history window.
- Image editor: arrow, rectangle, ellipse, line, text, numbering, highlighter, crop, zoom, background
  frame. Censoring with solid bars (default), pixelation or blur; click on text to cover the line.
  Optional auto-censoring of e-mail addresses, IBANs, phone numbers, card numbers, API keys and IP
  addresses via on-device text recognition.
- Video editor: trim, censor boxes with their own time range, boxes that follow moving content,
  auto-censoring, export as MP4 or GIF.
- Saved and shared files are always the censored version; the original is kept separately (30 days by
  default) so you can change the censoring later.

### System requirements

- **macOS:** macOS 14 Sonoma or later, Apple Silicon and Intel. Microphone in recordings and click
  highlights need macOS 15.
- **Windows:** Windows 10 version 2004 or later (22H2 recommended) or Windows 11, 64-bit (x64).
  Windows 11 on ARM runs via x64 emulation (not tested); Windows 10 on ARM is not supported. N and KN
  editions: screenshots work, video needs the Media Feature Pack. Microsoft Edge WebView2 is required;
  if it is missing, the installer downloads it, which needs an internet connection. HEVC videos need
  the HEVC Video Extensions.
- The user interface is German only, on both systems.

### Download & installation

Get the packages from [Releases](https://github.com/patrickbirkholz0000/knips/releases/latest).

- **macOS 14+:** open the DMG, drag Knips into Applications, start it and allow screen recording under
  System Settings → Privacy & Security → Screen & System Audio Recording, then restart Knips. The
  microphone is only requested when you record with commentary (macOS 15+). Knips downloads updates by
  itself and installs them when you quit it (see [Privacy](#privacy)); versions 1.0.0 and 1.0.1 can't do that
  yet, so update from them once by hand (download the new DMG and replace Knips in Applications).
- **Windows 10 version 2004 or later / Windows 11 (64-bit, see [System requirements](#system-requirements)),** per-user install without admin rights, three ways with the same installer:
  1. **winget** (once Knips is accepted into the Windows Package Manager):
     `winget install PatrickBirkholz.Knips`
  2. **PowerShell:** `irm https://knips.velno.ai/install.ps1 | iex` downloads the latest installer from
     the Releases page, verifies its SHA-256 checksum (and its signature once installers are signed),
     installs silently, starts Knips and deletes the download. No SmartScreen prompt, because the file does
     not come through the browser. Read the script first: [windows/install.ps1](windows/install.ps1) or
     open <https://knips.velno.ai/install.ps1> in your browser (same file). A specific version:
     `& ([scriptblock]::Create((irm https://knips.velno.ai/install.ps1))) -Version 1.0.0`.
  3. **Installer from the Releases page:** run `Knips_…_x64-setup.exe`. While the installer is unsigned,
     SmartScreen shows “Windows protected your PC”: click “More info”, then “Run anyway”. Only download the
     installer from this repo's Releases page.

  Updates: Knips checks for a new version once a day and downloads it in the background. It is installed when
  you quit Knips, or right away with „Neu starten und aktualisieren“ (menu, or Einstellungen → Über Knips).
  Turn it off under Einstellungen → Über Knips → „Automatisch aktualisieren“. Versions up to 1.0.1 cannot update
  themselves yet; update them once by hand (installer or PowerShell as above).

  Uninstall: Settings → Apps → Installed apps → Knips → Uninstall (or `winget uninstall PatrickBirkholz.Knips`).

Default shortcuts: area ⇧⌘4 / Print, window ⇧⌘2 / Alt+Print, full screen ⇧⌘3 / Ctrl+Print, start/stop
recording ⇧⌘5 / Shift+Print. All shortcuts can be changed in the settings.

`knips://` links (area, window, fullscreen, last, record, text, scroll, pin, menu, history, settings) work
with Raycast, Stream Deck, Shortcuts or AutoHotkey. Since any app or website can open them, `fullscreen`, `last` and `record`
always ask first and name the app that opened the link; this cannot be turned off. Captures triggered by a link are
never copied to the clipboard automatically, recognized text only after you confirm.

### Privacy

When you share your screen (Teams, Zoom, Discord, OBS), Knips windows are visible like any other window. To keep
the editor with unredacted originals out of a stream, turn on „In Bildschirmübertragungen verbergen“ under
Datenschutz in the settings. Knips' own screenshots never show Knips windows.

Everything runs locally. Once a day Knips asks GitHub whether there is a new version (`appcast.xml` on the Mac,
`latest.json` on Windows, from this repo's latest release). GitHub sees your IP address; Knips sends nothing else (no
identifier, no counters, no details about your computer, no cookies). A new version is downloaded in the background,
its signature is checked, and it is installed when you quit Knips or right away via „Neu starten und
aktualisieren“. Turn it off with „Automatisch aktualisieren“ under Über Knips in the settings; „Jetzt nach Updates
suchen“ still works by hand. This uses [Sparkle](https://sparkle-project.org) (MIT license) on the Mac and Tauri's
updater plugin (MIT/Apache-2.0) on Windows.

Apart from the update check, the only network traffic Knips creates is the optional anonymous usage
statistics. Knips asks once on first launch; nothing is sent unless you agree, and you can change it
any time in the settings („Anonyme Nutzungsstatistik“). With consent, Knips sends at most once a day the
fields listed in the table [above](#datenschutz) to `https://knips.velno.ai/v1/ping`: format version,
platform, channel, app version and build, OS version, architecture, two-letter language, a random
install ID and counters for the listed events.

Never sent: images, videos, text (including recognized text), file names, window titles or contents,
app names, screen sizes, timing data. The server runs on Cloudflare, which as the host technically
processes connection data including the IP address. The server itself does not store IP addresses or
user agents (only a two-letter country code derived by Cloudflare; for rate limiting the IP address is
only a short-lived key in a Cloudflare counter), stores the install ID only as a salted hash, and deletes
rows after 400 days. Opting out deletes the install ID and any unsent counters immediately. The Windows
installer shows this notice during installation. Server code: [telemetry/README.md](telemetry/README.md).

### Code signing policy

The Windows version (app and installer) will be signed through SignPath once Knips is accepted into the
SignPath Foundation's open source program (applied for; until then the installers are unsigned). From
then on:

Free code signing provided by [SignPath.io](https://about.signpath.io/), certificate by
[SignPath Foundation](https://signpath.org/).

- Only files built by GitHub Actions from the source code in this repository
  ([.github/workflows/release.yml](.github/workflows/release.yml)) are signed: `knips.exe` and
  `Knips_X.Y.Z_x64-setup.exe`. Third-party files inside the installer (the NSIS installer plugins) are not
  signed with this certificate.
- Every signing request is approved manually by the approver in SignPath.
- Committers and reviewers: [Patrick Birkholz](https://github.com/patrickbirkholz0000). Approvers:
  [Patrick Birkholz](https://github.com/patrickbirkholz0000). Changes from others (pull requests) are
  reviewed before they are merged.
- Privacy: see [Privacy](#privacy). Knips only sends anonymous usage statistics after explicit consent,
  lets you turn them off at any time and shows the notice in the installer.

### Building

macOS: `scripts/build.sh`. Windows: `pnpm install` and `pnpm tauri build` in `windows/`. Details in
[CONTRIBUTING.md](CONTRIBUTING.md); security issues: [SECURITY.md](SECURITY.md).

### License

© 2026 Patrick Birkholz. Knips is free software: you can redistribute it and/or modify it under the
terms of the GNU General Public License as published by the Free Software Foundation, either version 3
of the License, or (at your option) any later version. Knips is distributed without any warranty. See
[LICENSE](LICENSE).

The Mac app includes [Sparkle](https://sparkle-project.org) for automatic updates (MIT license); its license text
ships with the app (settings → Über Knips) and is in [Resources/Sparkle-LICENSE.txt](Resources/Sparkle-LICENSE.txt).

The 256 colours of the “Automatisch” output are chosen by [libimagequant](https://github.com/ImageOptim/libimagequant)
(GPL v3 or later): version 2.18.0 in [Sources/CImageQuant](Sources/CImageQuant) on the Mac, the Rust crate `imagequant`
on Windows. Its license text ships with the Mac app and is in
[Resources/libimagequant-LICENSE.txt](Resources/libimagequant-LICENSE.txt).
