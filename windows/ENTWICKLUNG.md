# Knips für Windows

Windows-Fassung von Knips, 1:1 nach der Mac-App in `../Sources/Knips/`. Überblick und Mac-Fassung: `../docs/ENTWICKLUNG.md`.
Begonnen 12.10.2026 auf dem Mac, ohne Windows-Rechner — geprüft wird auf echtem Windows über die
GitHub-CI (`.github/workflows/windows.yml`, Artefakt „knips-windows“ mit Selbsttest-Bildern und Installer).

## Aufbau

| Teil | Was | Mac-Gegenstück |
|---|---|---|
| `crates/core` (`knips-core`) | Datenmodell, Einstellungen, Bildoperationen, Erkennung sensibler Daten, Scroll-Zusammensetzen, Verfolger für mitlaufende Balken, Video-Auto-Zensur, GIF, Umbau unterbrochener Aufnahmen (`mp4.rs`), Karten-Raster. Plattformunabhängig, läuft und testet auf dem Mac. | Models, `SensitiveDetector`, `ScrollStitcher`, `VideoRedactor` (Logik) |
| `crates/platform` (`knips-platform`) | Windows-Schicht in `src/win/`: Monitore, Aufnahme (Desktop Duplication, Fallback Windows.Graphics.Capture), Fensterliste, Auswahl-Overlay (Direct2D), Aufnahmerahmen, Texterkennung (Windows.Media.Ocr), Zwischenablage (verzögertes Rendern), Kürzel (RegisterHotKey + Tastatur-Hook), Video (WGC → Media Foundation, Export, GIF), Explorer/Papierkorb, Auslöser-Ton. `src/mock/` = Attrappe mit identischer Schnittstelle, damit die App auf dem Mac startet. | ScreenCaptureKit, Vision, AVFoundation, Carbon, AppKit |
| `src-tauri` (`knips`) | App: Zustand, Ablage (`store.rs`), Aufnahme-Ablauf (`coordinator.rs`), Bildschirmaufnahme, Scroll, Karten, Menü, Einblendung, Pins, Editor-/Video-Sitzungen, Tray, Befehle (`commands.rs`), Selbsttests (`selftest.rs`, Feature `dev`). | `CaptureCoordinator`, `CaptureStore`, Controller |
| `src` (React + TS) | Alle Fenster als eine Seite, Ansicht über den Hash (`#/menu`, `#/cards`, `#/editor/<id>` …). IPC-Vertrag: `src/shared/ipc.ts` + `types.ts`. Renderer für Bilder: `src/editor/renderer.ts` (Editor-Vorschau und gespeicherte Datei). | SwiftUI-Views, `Renderer.swift` |

Gerendert wird im Editor (Canvas), die Pixel gehen roh an Rust (`editor_commit`), das verkleinert (1×)
und kodiert im Hintergrund. Videos zensiert Rust Bild für Bild (`knips_core::redact`).

## Bauen

Auf Windows (Rust MSVC + Node 22 + pnpm):
```
pnpm install
pnpm tauri build                                   # Installer: target\release\bundle\nsis\Knips_*_x64-setup.exe
cargo build --release -p knips --features dev,custom-protocol   # mit Selbsttests (ohne custom-protocol lädt die App vom Dev-Server :1430)
```
Auf dem Mac (Attrappe statt Windows-Teilen, nur zum Entwickeln):
```
pnpm dev                                           # Oberfläche im Browser auf :1430, Attrappen statt Tauri
node scripts/shot.mjs "/cards" shots/cards.png 1100 1060 --transparent   # Screenshot einer Ansicht
cargo test -p knips-core                           # Kern-Tests
cargo test -p knips-platform                       # reine Video-Rechnungen (win/media/pure.rs) auf dem Mac
cargo check -p knips --features dev --target x86_64-pc-windows-msvc       # Windows-Code prüfen (auch ohne --features dev)
```
Der Windows-Check braucht ein Windows-Ziel (`rustup target add x86_64-pc-windows-msvc`) und für
`tauri-build` einen Ressourcen-Compiler (`llvm-rc`; zum reinen Prüfen genügt eine Attrappe, die eine leere
Datei schreibt). Homebrew-Rust hat kein rustup — dann eine eigene Toolchain mit `CARGO_HOME`/`RUSTUP_HOME` anlegen und
ein eigenes `CARGO_TARGET_DIR` nehmen, damit sich die beiden Compiler nicht gegenseitig neu bauen. Attrappe und
Windows-Prüfung laufen mit zwei Zielordnern gleichzeitig.

## Oberfläche

Gestaltung nach `../docs/design.md` (Markensprache der App-Familie): Werte nur aus
`src/shared/tokens.css` (`--k-*`), Schriften Outfit und JetBrains Mono (`public/fonts`, SIL OFL 1.1). Hell/Dunkel:
Einstellung `appearance` (System/Hell/Dunkel, Einstellungen → Allgemein → „Darstellung“), `src/shared/appearance.ts`
setzt `<html data-theme>` in jedem Fenster — Fenster, die ihn beim Start lesen, brauchen `allow-get-bootstrap`
(auch Einwilligung und Link-Rückfrage). `src/shared/theme.css`: Grundschrift, Papier, Tinte, Fokusrahmen; die alten
Namen (`--ink`, `--accent`, `--panel` …) sind nur noch Aliase auf `--k-*`.

**Kontrastdesigns** (Windows: Einstellungen → Barrierefreiheit): Der Browser lässt dann nur die Farben des Designs zu, malt jede andere
Fläche in der Hintergrundfarbe und lässt Schatten weg. Schalter, gewählte Werkzeuge und Griffe wären so nicht zu sehen. `tokens.css`
setzt dafür alle `--k-*` auf die Farben des Designs, und jede CSS-Datei hat am Ende einen Abschnitt `@media (forced-colors: active)`: Was
sonst nur Fläche oder Schatten ist, bekommt eine Linie, Gewähltes die Auswahlfarbe. Neue Bausteine, die so etwas nur mit einer Fläche
zeigen, brauchen dort einen Eintrag. Prüfen: `scripts/shot.mjs … --contrast`, auch mit `--dark`.

**Größe und Lage der Fenster** (`wm::open`): auf dem Bildschirm mit der Maus, höchstens 90 % seines Arbeitsbereichs, auch die
Mindestgröße. Auf 1080p bei 175 % oder 1366 × 768 bei 125 % bleiben keine 570 Punkte in der Höhe; dort ragten die Einstellungen
früher unten hinaus. Unter 620 Punkten Höhe rückt ihre Seitenleiste enger zusammen, damit alle Bereiche ohne Scrollen zu sehen sind.
Fenster immer über `wm::present` (nach vorn) oder `wm::show` zeigen, nie mit `window.show()` allein (siehe „Bildschirmübertragungen“).

**Textgröße** (Windows: Einstellungen → Barrierefreiheit, 100 bis 225 %): WebView2 vergrößert die Seiten danach, die Fenster aber nicht. Bis
1.0.2 waren sie deshalb abgeschnitten, vom Menü blieben bei 150 % zwei Drittel. Knips setzt den Maßstab der Seiten selbst (Skalierung des
Bildschirms mal Textgröße, `wm::set_page_scale`) und lässt die Fenster im selben Maß wachsen, höchstens so weit, dass alle auf den
Bildschirm passen (`knips_core::textsize`). Größen in Punkten deshalb mit `wm::scale` und `wm::room` umrechnen, nicht mit `monitor.scale` und
`work_points()`. Angepinnte Bilder bleiben so groß wie auf dem Bildschirm, im Auswahl-Overlay wächst nur die Schrift.

**Animationen:** Sind die Effekte in Windows aus, nimmt `theme.css` allen Übergängen und Animationen die Zeit. Was verschwindet, bekommt eine
eigene Animation (`card-out`, `hud-out`). Ein Übergang genügt nicht: Die Animation vom Erscheinen gilt mit `both` weiter, und solange startet
Chromium keinen. Bis 1.0.2 blieben geschlossene Karten deshalb kurz stehen und waren dann mit einem Schlag weg.

Gemeinsame Bausteine in `src/shared/ui` (`index.tsx` + `ui.css`, Präfix `k-`): `Switch` (Königsblau), `Segmented`,
`Select`, `Checkbox`, `Button` (`primary` Tinte / `secondary` / `text`), `KeyCap` und `Keys` (Kürzel-Text →
Tastenkappen in Mono), `Overline` (Mono-Versalien), `Card`, `Section` (Titel 17 + Karte + Satz), `Row` (Titel,
Beschreibung, Bedienelement rechts), `Notice` (`warn`/`success`), `StatusIcon` (Häkchen / roter Punkt / gestrichelt),
`Dot`, `Badge`, `IconTile`, `Point`, `DialogCard` (Dialog-Karte) und `.k-scrim` für Dialoge
im Fenster.

- **Einstellungen** (`src/settings`): dunkle Seitenleiste mit Zeichen + Wortmarke, Gruppen START · AUFNAHME ·
  BEARBEITEN · APP, unten Bereit-Status und Version. Erste Seite **Start** (`Start.tsx`): Kürzel als
  Tastenkappen, drei Schritte, **Bereit-Check** (`readiness.ts`) aus vorhandenen Daten — Video
  (`mediaAvailable`), Kürzel registriert (`hotkeyFailures`), Druck-Taste (`snippingKeyEnabled`, nur wenn ein
  Kürzel auf Druck liegt), Ablageordner (`save_folder_ok`, im Hintergrund, schreibt nichts). Nur Hinweise sind das
  Symbol in der Taskleiste (`trayIconPinned`) und das Mikrofon (Windows meldet die Freigabe für Desktop-Apps nicht).
  Offene Schritte zählen in der Seitenleiste.
  Bereiche: `SETTINGS_PANES` in `commands.rs` = `Pane` in `support.ts`.
- **Dialoge** (Einwilligung `src/consent`, Link-Rückfrage `src/links`, „Alle Originale löschen?“): `DialogCard`
  auf Papier. Die Rückfrage zeigt die Schutzzeit als leisen Fortschritt im Knopf „Aufnehmen“ bzw. „Kopieren“; Tastaturlogik,
  Schutzzeit und `link_confirm_shown` sind davon unberührt. Größen: `CONSENT_SIZE` 480 × 400, „Aufnahme per Link?“
  520 × 366 (Platz für drei Zeilen Absender), „Text kopieren?“ 520 × 396.
- Die Fragen „Druck-Taste übernehmen?“, „Endgültig löschen?“ und Fehlermeldungen sind noch native
  Windows-Dialoge (`tauri_plugin_dialog`).
- Im Browser prüfen: `pnpm dev`, `node scripts/shot.mjs "/settings/start" …`; Attrappen-Schalter in der Adresse:
  `?fehlt` (Bereit-Check mit offenen Schritten), `?bereit` (alles erledigt), `nomedia`, `nohevc`, im Verlauf `?leer` und `?viele` (1500 Aufnahmen),
  in den Tastaturkürzeln `?aufnahme` (wartet ohne Ende), `?ungueltig` (meldet eine Eingabe, die keine Taste ist) und
  `?einzeltaste` (nimmt Pos1 auf, mit Hinweis), jeweils mit `--click='[data-hotkey=captureFullscreen]'`. Dunkel: Systemmodus des Browsers (die Attrappe steht auf „System“), in
  `shot.mjs` mit `--dark`. Rückfrage per Link mit Absender: `?sender=…`.
- Abläufe im Browser prüfen (gegen `pnpm dev`, brechen bei einem Fehler mit Meldung ab): `node scripts/editor-safety.mjs
  <ordner>` und `node scripts/video-safety.mjs <ordner>` (siehe „Zensur ist fertig, bevor etwas hinausgeht“);
  `scripts/editor-interact.mjs` und `scripts/video-interact.mjs` spielen alle Werkzeuge durch und fotografieren sie.

## Selbsttests

`knips.exe --selftest <test> <ordner>` (Feature `dev`, läuft in `<ordner>\sandbox`, Zwischenablage tabu).
Alle zusammen: `scripts/selftest.ps1` (macht die CI). Nur einige in der CI, ohne Installer:
`gh workflow run windows.yml --ref <zweig> -f selbsttests="firstshot sharing ui"`.

| Test | prüft |
|---|---|
| `detect` | Texterkennung + Auto-Zensur am Testbild (E-Mail, IBAN, Telefon, Schlüssel); dazu ein hohes (1×6) und ein breites (4×1) Bild aus Kopien des Testbilds: jede Kopie muss alle vier Arten liefern, keine doppelten Funde (Kacheln statt Verkleinern, `detect-hoch/breit-funde.png`) |
| `output` | Ausgabe „Automatisch“ (Schrift und Flächen bei 200 % und 150 % in voller Auflösung mit Farbtabelle, Foto bei 200 % → Bildschirmgröße und bei 150 % unverändert, 100 % verlustfrei, Eintrag nachgezogen, Original verlustfrei) sowie „Bildschirmgröße“ und „Volle Auflösung“; PNG/JPEG, Editor-Speichern, „Text kopieren“ (Karte und Editor: Texterkennung auf dem gerenderten Bild) ohne Zensiertes und ohne Weggeschnittenes; Speichern in eine blockierte Datei meldet einen Fehler und lässt sie unverändert; die Auflösung steht in der Datei (200 % → 2,0, 150 % → 1,5, in Bildschirmgröße und bei 100 % nichts) |
| `import` | Fremde Bilder öffnen: PNG, JPEG, WebP, GIF, BMP und TIFF, hochkant fotografierte JPEG (EXIF) stehen aufrecht; HEIC und AVIF öffnen sich oder die Meldung nennt die fehlende Erweiterung; kaputte Dateien melden einen Fehler und hinterlassen keinen Eintrag |
| `selection` | Auswahl-Overlay offscreen (Bereich, Fenstermodus, Aufnahme, Text, Scroll, kleine Auswahl) und Aufnahmerahmen (`render_frame_offscreen`: Video Aufnahme-Rot, Scroll Königsblau hell); Pixelprüfung der Farben aus `overlay/brand.rs` (einzige Stelle für Overlay-Farben in Rust, Werte wie `tokens.css`) |
| `capture` | echte Standbilder aller Monitore, Fensterliste, Fensteraufnahme, Bereichsaufnahme (nur Maße) |
| `record [s]` | echte Bildschirmaufnahme mit kreisender Maus, Dauer und Größe; Export der Aufnahme ≥ 24 fps (Datei wird gelöscht) |
| `track` | mitlaufender Balken in scrollendem Testvideo deckt zu jedem Zeitpunkt ab |
| `video` | MP4-Export mit Kürzen + Balken, GIF-Export, Auto-Zensur im Video; Quelle mit variabler Bildrate (wie eine Aufnahme, Ø 9 fps): wirksam ≈ 30 fps, Export ≥ 24 fps, jedes Exportbild zeigt das Quellbild seiner Zeit; eine einzige neue Zeile in sonst stehendem Bild wird gelesen und zensiert, unveränderte Bilder nicht noch einmal gelesen; Größen, die keine Vielfachen von 16 sind (700 × 500, 1920 × 1080), kommen Punkt für Punkt durch Lesen, Export und GIF |
| `perf` | Zeiten: Start mit 2000 Aufnahmen, Standbild, 1×+PNG, Texterkennung |
| `hotkeys` | Kürzel über RegisterHotKey und Tastatur-Hook mit simulierten Tastendrücken (auch Druck, Win-Kombination, einzelne Tasten Pos1 und F8); ein Loslassen, das den Hook nie erreicht hat, blockiert das Kürzel nicht (nach 2,5 s zählt der nächste Druck wieder, eine eben gemeldete Taste bleibt Wiederholung); hat ein anderes Programm das Kürzel (`hotkeys::occupy`), übernimmt der Hook Strg+Alt+F10, Ende bleibt nicht registriert und löst nichts aus, wieder frei löst es aus; Tastennamen und AltGr-Erkennung auf dem deutschen und US-Layout (`probe_layout` lädt sie kurz) |
| `hotkeyrecord` | Kürzel ändern wie ein Nutzer: Einstellungen → Tastaturkürzel, Knopf anklicken (im Fenster und einmal mit simulierter Maus), Tasten per `SendInput` als fremde Eingabe (nicht `OWN_INJECT`). Nur „A“, Umschalt+A, Pos1, Strg+Umschalt+K/L, Umschalt+F7 und Entf: Ereignis `hotkey-recorded`, Einstellung, Anzeige, das neue Kürzel löst aus, das alte nicht mehr; einzelne Tasten zum Tippen mit Hinweis „… wirkt jetzt überall“ (`data-hotkey-note`), Kombinationen und F-Tasten ohne; Pos1 kommt in der Seite im Vordergrund nicht an, eine freie Taste schon; Ende, das ein anderes Programm hat (`hotkeys::occupy`), steht als „Von einer anderen App belegt“ da, wieder frei löst es aus; ein Zeichen per Unicode-Eingabe (VK_PACKET, keine Taste) → `invalid` mit Rückmeldung unter dem Kürzel, die Aufnahme läuft weiter; Esc bricht ab, Rücktaste entfernt, zweiter Klick beendet; Fokus weg oder Fenster zu beendet die Aufnahme; Druck (Hook-Kürzel) löst aus, während die Einstellungen vorn sind. Jede Taste mit Zahl der Hook-Aufrufe im Log. Ausführen ist durch eine Liste ersetzt, nimmt nie auf. Bilder `kuerzel-*.png` (auch dunkel) |
| `overlay` | das echte Auswahl-Overlay mit simulierter Maus/Tastatur: Ziehen, Umschalt-Quadrat, Esc, Eingabe, Leertaste + Fensterklick; per Link geöffnet zählen Eingabe und Ziehen erst nach der Schutzzeit, eine beim Erscheinen schon gehaltene Eingabetaste nimmt nichts auf — nur auf Rechnern ohne Nutzer (CI) |
| `clipboard` | echte Zwischenablage: Bild verzögert anbieten (PNG/JPEG) und zurücklesen; privates Kopieren (nach der Aufnahme) vom Verlauf/Cloud ausgeschlossen und trotzdem einfügbar; die neue Fassung einer Aufnahme ersetzt ihr Bild (bleibt privat), Inhalt eines anderen Programms und späterer eigener Text bleiben unberührt; `flush` liefert angekündigte Bilder vor dem Beenden aus; die Auflösung kommt mit: im eigenen Bild, für ein fremdes Programm (PowerShell liest 144 dpi) und aus einem fremden PNG bzw. einer Bilddatei — nur für die CI |
| `cards` | Karten mit der echten Maus: die Fläche öffnet, jeder Knopf tut nur das Seine, in beiden Spalten; in einen Ordner im Explorer gezogen liegt dort eine Kopie, das Original bleibt; losgelassen, bevor die Datei fertig war, fällt sie nirgends hin; fehlt die Datei, sagt Knips das statt „Kopiert“; Kopieren aus dem Verlauf; „Alle schließen“; der Hinweis „Video wird gespeichert …“ steht nur, wenn es länger als eine Sekunde dauert, und bis es fertig ist (`Hud::waiting`); unter der Maus bleibt eine Karte stehen, sonst geht sie nach der eingestellten Zeit von selbst; erscheinen Karten, Menü oder Einblendung wieder, blitzt nichts von vorhin auf (filmt den Bildschirm), auch der Schleier mit den Knöpfen nicht — nur für die CI |
| `screens` | Wechsel der Auflösung und der Skalierung bei laufendem Knips (stellt den Bildschirm um und danach zurück): Karten rücken nach, ein Pin kommt zurück, ein offenes Overlay bricht ab, ein Scroll-Screenshot ist gespeichert, „Letzter Bereich“ sagt, wenn es ihn nicht mehr gibt; Vollbild-Aufnahme läuft weiter, eine Bereichs-Aufnahme endet mit Meldung und ist gespeichert; ein 701 × 501 großer Bereich ist im Video Punkt für Punkt der Bildschirm; bei 150 % und 125 % Karten, Klicks, Editor, Aufnahme und Video. Verschwindet das Symbol aus der Taskleiste, meldet Knips es von selbst wieder an. Bilder `karten-*.png`, `editor-150.png`, `menu-150.png` — nur für die CI |
| `soak` | Dauerlauf: Aufnahmen, Auswahl, Texterkennung, Pins, Menü, Einstellungen, Verlauf, Editoren, Scroll-Screenshots und Videos laufen je oft hintereinander. Handles, Zeichenobjekte, Threads und Speicher (auch der von WebView2) dürfen in der zweiten Hälfte nicht weiter wachsen (sieht es so aus, läuft alles noch einmal: Ein Leck wächst dann weiter, ein Vorrat an Threads nicht). Zuletzt die Rechenzeit im Leerlauf, auch mit einer wartenden Karte: unter 2 % eines Kerns. Alle Werte stehen im Log — nur für die CI |
| `telemetry` | Nutzungsstatistik gegen einen lokalen Server (127.0.0.1): in Sandbox/CI aus, ohne Zustimmung nichts, Zustimmung → Ereignisse → Senden (Nutzlast, Erlaubt-Liste, Deckel 10000) → Zähler zurückgesetzt, Fehler behält Zähler, Widerruf löscht Kennung + Zähler; Nutzlast als `telemetry-payload.json` |
| `render` | Renderer der Oberfläche — gleiche Dokumente wie `SelfTest.render` auf dem Mac (Vergleich: `tests/vergleich/mac-render-*.png`) |
| `ui` | alle Fenster mit Beispieldaten, je ein Bild, auch `einwilligung.png`, `link-rueckfrage.png` und Allgemein/Datenschutz/Über Knips nach unten gescrollt (`…-unten.png`); Einstellungen (alle 9 Bereiche, Start mit Bereit-Check), Einwilligung, Link-Rückfrage und Verlauf zusätzlich dunkel (`…-dunkel.png`), je Fenster `data-theme` passend zur Einstellung; danach keine der gezeigten Aufnahmen im WebView2-Profil (`EBWebView`), Diagnose mit einem Fenster ohne InPrivate. Maßstab ist `../docs/design.md`; Mac-Vergleichsbilder liefern die Selbsttests der Mac-App |
| `links` | Rückfrage vor knips://fullscreen/last/record (wie `links` auf dem Mac): immer erst Rückfrage, weiterer Link verfällt, Esc/Schließen/Abbrechen = nichts, Aufnehmen erst nach der Schutzzeit (Rust und Oberfläche), gehaltene ⏎ / Wiederholungen / ⏎ ohne Loslassen / ⏎ direkt nach Tippen bestätigen nichts, Stoppen und eigener Weg direkt; jede Aufnahme trägt die Quelle „Link“; Absender in der Rückfrage (zweiter Start aus der eigenen EXE → „Knips“); „Text kopieren?“ mit Vorschau: erst „Kopieren“ legt den Text ab, Abbrechen nichts; zweiter Start (`app::second_instance` → Deep-Link-Plugin) und Erststart mit `knips://pin` (Kindprozess, mit zwanzig früheren Aufnahmen auf einem Netzlaufwerk, das es nicht gibt) je genau ein Aufruf, zweiter Start ohne Link öffnet die Einstellungen. Aufnehmen und Kopieren sind durch Listen ersetzt (`links::Effects`), nimmt nie auf. Bilder: `link-rueckfrage-*.png`, `link-text-kopieren*.png` |
| `nomedia` | Windows N/KN ohne Media Feature Pack (simuliert, `KNIPS_TEST_NO_MEDIA`): Importtabelle der knips.exe (mfplat und mfreadwrite nur verzögert, sonst nichts von Media Foundation), alle Videofunktionen melden den Hinweis statt abzustürzen, Video-Kürzel zeigt Hinweis statt Auswahl, Screenshot geht; Bilder `einstellungen-aufnahme-ohne-media.png`, `menu-ohne-media.png` |
| `oldwin` | Windows vor 10 2004 (simuliert, `KNIPS_TEST_OLD_WINDOWS`): kein `WDA_EXCLUDEFROMCAPTURE`, eigene Fenster für das Standbild verhüllt (`DWMWA_CLOAK`, nicht ausgeblendet), Standbild zeigt dort, was dahinter liegt (Vergleich mit einem Bild ohne die Einstellungen), danach wieder sichtbar; Aufnahmerahmen ohne Ausschluss |
| `firstshot` | das allererste Standbild eines frischen Prozesses über einer Testfläche mit Farbbalken (nur GDI): Kindprozess ohne App (`firstshot-roh`: erstes `freeze`, rohe Meldungen frischer Desktop-Duplication-Sitzungen, auch bei bewegtem Zeiger), derselbe mit simulierter leerer erster Meldung (`KNIPS_TEST_DDA_EMPTY_FIRST`: wird verworfen, Bild stimmt trotzdem), dann zweimal der Weg der Druck-Taste in der App (`Coordinator::perform` → Standbild → Overlay): Standbild zeigt 8/8 Balken, und eine zweite Sitzung fotografiert den Bildschirm, während das Overlay erscheint (im Test nicht ausgeschlossen) — nur abgedunkelt, nie schwarz; dazu das Overlay offscreen aus dem ersten Standbild. Nur ohne Nutzer (CI) |
| `sharing` | Knips-Fenster in Bildschirmübertragungen (Ausschluss wie in der echten App): Einstellungen, Karte, Menü, Pin für andere Apps sichtbar, Einblendung und Leisten ausgeschlossen; ein Bildschirmbild (wie Discord/OBS) zeigt die Einstellungen; Wartezeit des Ausschlusses gemessen; eigenes Standbild ohne Knips-Fenster, dabei auf dem Bildschirm unverändert; Schalter „In Bildschirmübertragungen verbergen“ über die Oberfläche (an: alle Fenster sofort aus, auch neue; aus: wieder sichtbar); verborgene Fenster (Menü, Leisten) bleiben ausgeschlossen, bis sie erscheinen, und liegen nie im Bild; eine Karte, die während eines Standbilds erscheint, fehlt darin; Videoaufnahme bis zum Countdown: Karten weg, Menü zu, Fenster aus dem Video, danach zurück. Bilder `einstellungen-datenschutz-uebertragung.png`, `sharing-*.png` (Bildschirmbilder) |
| `update` | automatische Aktualisierung gegen einen lokalen Feed (127.0.0.1, Testkanal), installiert nichts: Regeln (ohne Testkanal nie, Weitergabe nur HTTPS), gleiche/ältere Version → nichts, veränderte Datei, fremder Schlüssel, Version passt nicht zur Signatur → verworfen, richtig signiert → geladen und bereit (Zwischenspeicher), kein zweiter Download, automatisch höchstens einmal am Tag und nie mit ausgeschalteter Einstellung, „Jetzt suchen“ über Thread und Knopf, Installieren gesperrt bei Aufnahme/Scroll/Speichern/offenen Editoren (Knöpfe in Menü und Einstellungen nennen den Grund), Zwischenspeicher nach Neustart (verändert → verworfen). Bilder `einstellungen-about-update[-dunkel].png`, `menu-update.png`. Echte Installation: `scripts/update-test.ps1` (siehe „Automatische Aktualisierung“) |
| `storage` | Umzug aus dem Installationsordner (bis 1.0.0) an den Ort der App-Kennung, Zwischendateien (Start: alles, regelmäßig: nur Altes, Pins bleiben), Video-Vorschaubilder gehen mit Löschen/„Originale löschen“, Ablauf nach der Frist (geöffnete bleiben), Papierkorb-Erkennung (lokal ja, `\\localhost\C$` nein); in der CI der Druck-Tasten-Vermerk in `HKCU\Software\Knips` und der Start mit Windows (im Task-Manager abgeschaltet bleibt abgeschaltet, Einträge von 1.0.2 kommen in Ordnung) |
| `safety` | Es geht nichts verloren (ohne Fenster, läuft auch in der Attrappe): Ablageordner weg → `Bilder\Knips` mit Hinweis, beide weg → Aufnahme bleibt in Knips unter ihrem Namen, wird einmal erklärt, verfällt nicht und kommt von selbst in den Ordner, sobald er wieder da ist (die zensierte Fassung, nicht das Original); Ordner verschwindet vor dem Speichern im Editor; Absturz mittendrin (Eintrag ohne Datei, Original ohne oder mit zerrissenem Eintrag, halb gelöscht, abgelaufen, schon bearbeitet → bleibt unberührt); Ordner, der erst nach Sekunden antwortet: Aufnahme gleich da und zu bearbeiten, danach liegt die richtige Fassung unter dem richtigen Namen (unter Windows auch mit einem Server, den es nicht gibt); Löschen, während die Datei noch ausweicht; unlesbare Einstellungen; eine Aufnahme steht nie in der Liste, bevor ihr Schreiben angemeldet ist (zwölf große Bilder nacheinander, ein zweiter Thread fragt laufend nach); Originale bleiben nur kurz im Speicher. Unter Windows dazu Videos, Ablage auf einem zweiten Laufwerk, eine Datei, die ein anderes Programm festhält (Fehler, alte Fassung bleibt; kurz festgehalten → klappt trotzdem) und die Videogrößen, die der H.264-Encoder annehmen muss, auch von sehr kleinen Bereichen |
| `quit` | Beenden und Herunterfahren (echte Fenster und Maus, beendet nicht wirklich: `quit::TEST_LEFT`): Bild-Editor mit frischem Zensurbalken speichert und schließt sich, Video-Editor fragt (Abbrechen → Knips läuft weiter, Speichern, Verwerfen), laufende Aufnahme und Scroll-Screenshot werden abgeschlossen, festgehaltene Datei → Meldung, Knips und Editor bleiben offen; dasselbe über `WM_QUERYENDSESSION` (`session::test::query`) mit Zeiten und Grund; Abschluss im letzten Moment und Rettung beim nächsten Start; Platte fast voll vor und während einer Aufnahme; kleine Bereiche (zu schmale lehnt Knips ab, 400 × 20 wird ein Video). Bild `beenden-rueckfrage-video.png` |
| `crash` | Absturz mitten in einer Aufnahme: Ein zweiter Prozess nimmt Bild und Ton auf und wird nach zehn Sekunden beendet wie im Task-Manager, erst mit Bewegung, dann steht das Bild. Der nächste Start macht daraus ein gewöhnliches Video, es fehlen höchstens anderthalb Sekunden; der Ton passt zum Bild, auch eine Änderung kurz vor dem Ende ist zu sehen, und es lässt sich bearbeiten. Steht nur ein Teil auf der Platte (abgeschnitten, dahinter Nullen), wird auch der Rest ein Video. Hält ein anderes Programm die Datei fest, bleibt sie liegen und wird später gerettet |
| `audio` | Ton im Video mit erzeugten Tönen (nur Windows): Mikrofon und Computerton gemischt in einer Spur, auf 5 ms am Bild, auch im gekürzten Export und wenn der Hardware-Encoder nach drei Bildern aufgibt; nur Mikrofon, nur Computerton, keins von beidem; Symbole in der Leiste (`leiste-ton.png`), Hinweis und Erklärung ohne Mikrofon; mit Soundkarte auch verweigerter Mikrofonzugriff |
| `sound` | Ton von echten Geräten, ohne Fenster (stockt die virtuelle Soundkarte selbst, gibt es je Weg einen zweiten Versuch) — nur in der CI: `scripts/sound-card.ps1` richtet eine virtuelle Soundkarte ein, ein zweiter Prozess (`--selftest ton`) spielt einen Dauerton und zu jeder vollen Sekunde der Systemuhr einen Schlag. „Alles außer Knips“, das Ausgabegerät (Weg unter Windows 10) und das Mikrofon: richtiger Ton, keine Aussetzer oder Sprünge, Ton endet mit dem Bild, Schläge zur richtigen Zeit im Video. Eigener Prozess, weil Windows sich ein Nein fürs Mikrofon bis zum Programmende merkt |
| `monitors` | Zweiter Bildschirm mit eigener Skalierung und HDR — nur in der CI, `scripts/second-screen.ps1` richtet einen virtuellen ein: erst rechts (1080p, 150 %), dann links oberhalb mit negativen Koordinaten (1440p, 125 %), dann hochkant (1440 × 2560, um 90° gedreht). Karten, Editor, Einblendung, Menü, Pins und Einstellungen dort in richtiger Größe und scharf, auch nach dem Ziehen auf den anderen; Bereich, Fenster, ganzer Bildschirm, „Letzter Bereich“, Scroll-Screenshot und Videos zeigen Punkt für Punkt, was dort steht. Bei 175 % passen alle Fenster (`klein-*.png`). Mit HDR stimmen alle Farben, auch wenn es während einer Aufnahme aus- und angeht. Abgesteckt: Aufnahme endet und ist gespeichert, Karten und Pins kommen auf den anderen, „Letzter Bereich“ fragt neu; wieder angesteckt geht alles weiter |
| `access` | Knips mit dem, was man in Windows unter „Barrierefreiheit“ einstellt (stellt es um und danach zurück). Text mit 150 % auf 1024 × 768, 1280 × 720 und 1080p: jedes Fenster im richtigen Maßstab, ganz auf dem Bildschirm, nichts abgeschnitten, Klicks auf Karten treffen, Pins bleiben so groß wie auf dem Bildschirm; ändert sich die Textgröße, folgen offene Fenster und Karten. Ein Kontrastdesign kommt in den Fenstern an, die durchsichtigen bleiben durchsichtig. Eine geschlossene Karte gleitet hinaus, ohne Animationseffekte ist sie gleich weg. Bilder `*-1024.png`, `*-1280.png`, `*-1920.png`, `kontrast-*.png` — nur für die CI |

Mit einem `+` dahinter läuft ein Test im Ordner `Jürgen O'Groß & Söhne [1] #2 100%20 日本`: Umlaute, Leerzeichen und Zeichen, die in
Adressen und Mustern etwas bedeuten. Der Benutzer auf den Rechnern von GitHub heißt schlicht `runneradmin`, auf echten steht so etwas im
Pfad. Immer dabei sind `output+`, `import+`, `video+`, `storage+`, `safety+`, `crash+` und `cards+`.

Aktualisierung von Ende zu Ende: `scripts/update-test.ps1` (nur CI, installiert wirklich; Schritt „Aktualisierung
(Ende zu Ende)“ in `windows.yml`, einzeln mit `-f selbsttests=update`).

Geräte, die es auf den Rechnern von GitHub nicht gibt, legen `scripts/sound-card.ps1` (VB-CABLE) und `scripts/second-screen.ps1`
(Virtual Display Driver) an, gemeinsamer Teil `scripts/ci-driver.ps1`: Pakete in festem Stand, Prüfsumme verglichen, nur mit
`GITHUB_ACTIONS`. Lässt sich eines nicht einrichten, steht im Lauf eine Warnung, und der Test prüft, was ohne geht.

Deinstallation: `scripts/uninstall-test.ps1 -Setup <…-setup.exe>` (nur CI, verändert das Benutzerprofil) —
installiert still, startet (Umzug, Aufräumen, Startseite, Start mit Windows; einmal zwei Starts zugleich), deinstalliert ohne und mit „App-Daten löschen“
(`/S`, `/S /DELETEAPPDATA`) und prüft Ordner, Registry und Druck-Taste. Ergebnis `<Out>\ergebnis.txt`.

## Nutzungsstatistik und Lizenz

Freie Software unter GPL-3.0-or-later (`LICENSE` = Text von gnu.org; Über Knips nennt © und Quellcode-Link).
Die Lizenzseite des NSIS-Installers zeigt `installer/datenschutz-und-lizenz.txt`: erst den
Datenschutzhinweis (verlangt die SignPath Foundation während der Installation), dann genau `LICENSE` — die CI
prüft, dass das Ende der Datei mit `LICENSE` übereinstimmt. Anonyme Nutzungsstatistik nach Vertrag v1 (gleich
auf dem Mac, Server `https://knips.velno.ai/v1/ping`): Regeln, Erlaubt-Liste (24 Ereignisse), Nutzlast in
`crates/core/src/telemetry.rs` (Kern-Tests), Senden/Fragen in `src-tauri/src/telemetry.rs` (ureq +
native-tls = SChannel, eigener Thread, 30 s nach Start und alle 6 h, höchstens 1× in 24 h, 10 s Zeitlimit).
Zustand in `settings.json` (`telemetryConsent`, `…InstallId`, `…Counts`, `…LastSent`; die Oberfläche
kann ihn über `set_settings` nicht ändern). Frage `#/consent` beim Start nach der Druck-Tasten-Frage,
Schalter unter Einstellungen → Datenschutz. Nie in Selbsttests, Sandbox oder CI (`CI`/`GITHUB_ACTIONS`);
Feature `dev` nur mit `KNIPS_TELEMETRY=1` (Kanal „dev“); nur dort ersetzt `KNIPS_TELEMETRY_URL` das Ziel, und
nur durch `https://…` oder `http://` auf 127.0.0.1/localhost (`knips_core::telemetry::endpoint_override_allowed`).
Weitergabe-Builds lesen die Variable nie. `telemetry_count` aus der Oberfläche nimmt nur `censor_manual`/`censor_smart`.
Gezählt wird, wo die Aktion fertig ist: `capture_*` (coordinator.rs, scroll.rs), `recording_start/saved`,
`editor_open`/`video_editor_open` (neues Fenster), `censor_auto` (Erkennung), `censor_manual`/`censor_smart`
(Editor über `telemetry_count`), `export_png/jpeg` (Speichern im Editor), `export_mp4` (Video-Export mit
Änderungen), `export_gif`, `copy_image`/`copy_text`/`pin`/`drag_out` (Karten, Editor, Pins),
`history_open`, `settings_open`, `app_launch`.

## Befehle per Link und Sicherheit

`knips://area|window|fullscreen|record|last|text|scroll|pin|menu|history|settings` kommen über Deep Link,
zweiten Start oder Startargument immer als „von außen“ (`app::handle_url` → `links.rs`, Regeln in
`knips_core::links`). Jeder Link läuft genau einmal: Zweiter Start → `single-instance` (OHNE sein Feature
`deep-link`) → `app::second_instance` → Deep-Link-Plugin (`handle_cli_arguments`: genau ein Argument, Schema
`knips`) → `on_open_url` → `handle_url`. Erststart: Das Plugin meldet das Argument in seinem eigenen Setup,
bevor `on_open_url` angemeldet ist (ungehört) — `app::first_start` führt es aus. Mit dem Feature `deep-link`
liefe jeder Link beim zweiten Start doppelt (Menü auf und zu, zwei Pins, zwei Aufnahmen).

Was sofort aufnimmt — `fullscreen`, `last`, `record` (nur Start) — fragt **immer** erst nach: Fenster „Aufnahme per
Link?“ (`#/link-confirm/<befehl>`, Label `link-confirm-<n>`, schwebend, Texte wie auf dem Mac), mit Aktion und
Absender. Schutzzeit 0,6 s ab Sichtbarkeit: Die Oberfläche fragt `link_confirm_shown`, bis Rust das Fenster als sichtbar
bestätigt; erst ab da zählen Rust (`LinkGate::shown`) und die Oberfläche. Vorher nimmt Rust kein „Aufnehmen“ an.
Oberfläche: jede getippte Taste (außer ⏎/Esc/Tab/Umschalttasten) startet die Schutzzeit neu; ⏎ zählt nur als
frischer Druck (keine Wiederholung, und war ⏎ vor Ablauf unten, erst nach dem Loslassen); der Browser löst
Knöpfe per ⏎ nie selbst aus; ⏎ auf „Abbrechen“ = Abbrechen. Esc/Schließen/„Abbrechen“ verwerfen immer. Höchstens eine
Rückfrage zur Zeit; weitere Links verfallen und holen sie NICHT erneut nach vorn. Kürzel, Menü-Panel, Taskleisten-Symbol
und Selbsttests rufen `Coordinator::perform` direkt auf, ohne Rückfrage; Stoppen einer Aufnahme läuft auch per Link direkt.

Abschalten lässt sich die Rückfrage bewusst nicht: Die Einstellung läge in `settings.json`, die jedes Programm umschreiben
kann (bis 1.0.2 `linkCaptureWithoutConfirm`; der Schlüssel zählt nicht mehr und verschwindet beim nächsten Speichern).

**Absender:** Den Link öffnet das Programm, das den zweiten Knips-Prozess startet. Dieser wartet, solange der erste
`second_instance` bearbeitet — `system::second_start_sender` sucht ihn so lange (gleiche Programmdatei, anderer Prozess), nimmt
dessen Elternprozess und liest die Beschreibung aus der Programmdatei („Google Chrome“), sonst den Dateinamen
(`links::describe_sender`). Vermittler von Windows (`svchost`, `RuntimeBroker` …) nennt Knips nicht. Der Name ist fälschbar
und nur Information.

**Quelle „Link“** (`links::CaptureSource`) geht mit jeder Aufnahme mit: Per Link geöffnete Overlays (`area`, `window`, `text`,
`scroll`, auch `last`/`record` nach der Rückfrage) nehmen ⏎ und Klicks erst nach der Schutzzeit an (`overlay::present(…, guard, …)`,
gemessen ab dem sichtbaren Overlay). Per Link aufgenommene Bilder und Videos kommen nie von selbst in die Zwischenablage;
per Link erfasster Text erst nach „Text kopieren?“ mit Vorschau (`Links::ask_text`). `knips://pin` nimmt aus der
Zwischenablage nur Bilddaten und Bilddateien.

**IPC nur so weit wie nötig.** `build.rs` listet alle eigenen Befehle (`AppManifest::commands` → Berechtigungen
`allow-<befehl>`, generiert in `src-tauri/permissions/autogenerated/`, nicht eingecheckt). Damit darf jedes
Fenster nur, was ihm `capabilities/windows.json` erlaubt (je Label: `settings`, `menu`, `cards`, `history`,
`pin-*`, Leisten, `consent`, `link-confirm-*`, `editor-*`, `video-*`; alle nur Ereignisse empfangen, nicht
senden). Plugins bekommen keine Rechte für Fenster, auch nicht der Updater (`update_check`/`update_install` sind eigene
Befehle). **Neuer Befehl = in `generate_handler!`, `build.rs` und der passenden Capability eintragen**, sonst
lehnt Tauri ihn ab. Test-Befehle (`selftest_probe`, `selftest_report`) erlaubt erst `selftest::after_setup`
zur Laufzeit. `set_settings`: nur Felder aus `SETTINGS_WINDOW_FIELDS` (Einstellungsfenster) bzw.
`EDITOR_WINDOW_FIELDS` (`redactStyle`, Editoren), geprüft von `Settings::patched` (Typen, Auswahlwerte,
Bereiche); Ablageordner nach `check_save_folder` (Laufwerkspfad, kein UNC-/Gerätepfad, kein `..`, keine
Gerätenamen) und muss als Ordner existieren — Fehler zeigt Einstellungen → Ablage an. `open_save_folder` öffnet
nur Ordner (`shell::open_folder`, Verb „explore“). Asset-Protokoll: `items` und `temp` ganz, aus dem
Ablageordner nur eine Aufnahme, die gerade im Editor offen ist und kein Original mehr hat (`Knips::editor_source`). Einstellungs-Bereich (`pane`) nur aus
`SETTINGS_PANES`, Werkzeug (`item_open`, `set_editor_prefs`) nur aus `EDITOR_TOOLS`.

`open_url` öffnet nur `https://github.com/patrickbirkholz0000/knips…`, `https://knips.velno.ai…` und
`ms-settings:…` (`knips_core::links::allowed_external_url`). CSP in `tauri.conf.json`: Skripte nur `'self'`,
Bilder/Videos zusätzlich Asset-Protokoll, `data:`, `blob:`; Verbindungen nur IPC. Testbild und simulierte
Eingaben (`sample`, `testinput`) gibt es unter Windows nur mit Feature `dev`.

## Zensur ist fertig, bevor etwas hinausgeht

Wie auf dem Mac: Auto-Zensur, ein Klick auf Text und das Anpassen gezogener Balken brauchen die Texterkennung. Solange davon
etwas läuft, warten Kopieren, Fertig, Schließen, Anpinnen, Speichern und „Text kopieren“; die Einblendung sagt, was danach
kommt („Suche nach sensiblen Daten … · wird danach gespeichert und geschlossen“). Scheitert die Texterkennung, steht da „Text nicht
lesbar — bitte von Hand zensieren“, und die wartende Aktion läuft nicht von allein. Früher galt ein Fehler als „nichts gefunden“,
und „Fertig“ speicherte das Bild ohne die gesuchten Stellen.

- **Bild-Editor** (`src/editor/model.ts`: `waitUntilCensored`, `Editor.tsx`): Vor dem Erkennen gezogene Balken rasten nach, sobald der
  Text da ist; ein Schritt ohne Änderung kommt nicht in „Widerrufen“.
- **Video-Editor** (`src/video/model.ts`: `job`, `saveWhenIdle`): ein Vorgang zur Zeit (Auto-Zensur, Folgen, Speichern, GIF), „Abbrechen“
  neben dem Fortschritt beendet ihn (`video_cancel`, `VideoJobs`). Scheitert er oder wird er abgebrochen, wird nichts
  kopiert und nichts geschlossen. Ohne Änderung schreibt „Fertig“ das Video nicht noch einmal. `store::save_video` schreibt erst neben
  die Datei und ersetzt sie dann, danach kommt der Bearbeitungsstand.
- **Auto-Zensur im Video** (`videodetect`, `signature.rs`): vergleicht aufeinanderfolgende Bilder Punkt für Punkt auf 512 × 288 und liest nur
  veränderte. Der frühere Mittelwert auf 32 × 18 übersah eine einzelne neue Zeile. Fehler der Texterkennung brechen ab.

## Verteilung

- **Release** (`.github/workflows/release.yml`, Einrichtung in `../RELEASING.md`): Jobs `windows` (baut,
  ohne Signatur-Zugang) → `sign-app` (SignPath signiert `knips.exe`) → `bundle` (`scripts/bundle-signed.ps1`:
  Installer um die signierte EXE, `tauri bundle --no-binary-patching`, sonst patcht Tauri die EXE und die
  Signatur bricht) → `sign-installer` → `updater` (`scripts/update-feed.ps1`: Updater-Signatur über den endgültigen
  Installer, `latest.json`) → `publish` (`scripts/check-signature.ps1 -Installer`, `latest.json` gegen den Installer,
  Prüfsumme, Release). Ohne `SIGNPATH_API_TOKEN`/`SIGNPATH_ORGANIZATION_ID` unsigniert wie früher; ohne
  `TAURI_SIGNING_PRIVATE_KEY` bricht der Lauf ab. Version setzt `scripts/set-version.mjs`. Den Ablauf prüft der Job
  `signatur` in `windows.yml` mit Wegwerf-Zertifikat und Wegwerf-Updater-Schlüssel.
- **PowerShell** (`install.ps1`, ausgeliefert vom Worker unter `https://knips.velno.ai/install.ps1`): neuestes
  Release, SHA-256, Signatur (nur SignPath Foundation), `/S`, Start; `-Version`, `-InstallerPath`, `-NoStart`.
  UTF-8 **mit** BOM (Windows PowerShell 5.1). CI-Test: `scripts/test-install.ps1` (installiert wirklich).
  Tauri-NSIS pro Benutzer: `%LOCALAPPDATA%\Knips\knips.exe`, Eintrag `HKCU\…\Uninstall\Knips`,
  Deinstaller `uninstall.exe /S` (kopiert sich nach %TEMP%, läuft dort weiter).
- **winget** (`winget/` Vorlagen, `../scripts/winget-manifest.sh X.Y.Z`): Paket `PatrickBirkholz.Knips`,
  erste Einreichung von Hand (RELEASING.md).
- **Aussehen des Installers:** Symbol `src-tauri/icons/icon.ico`, links auf der ersten und letzten Seite `installer/seitenbild.bmp`, beides aus
  `../scripts/make-icon.swift`. Das Bild hat doppelte Auflösung und weiche Kanten: Windows skaliert es, indem es Zeilen weglässt oder
  verdoppelt (geprüft bei 100, 125, 150 und 175 %). Die Texte dieser beiden Seiten stehen in `src-tauri/installer-hooks.nsh`. Die ersten
  Seiten fotografiert die CI (`scripts/installer-shots.ps1` → `shots/installer/`).

## Automatische Aktualisierung

Über `tauri-plugin-updater` (2.14, `native-tls` = SChannel wie die Statistik), ohne eigenen Server.
Feed `https://github.com/patrickbirkholz0000/knips/releases/latest/download/latest.json`, öffentlicher Schlüssel und
`requireSignedVersion` in `src-tauri/tauri.conf.json` (`plugins.updater`; Kern-Test `update::release_config`: nur
HTTPS, keine HTTP-Ausnahme, Installer passiv, Schlüssel im Minisign-Format). Regeln in `knips_core::update`
(Kern-Tests), Ablauf in `src-tauri/src/update.rs`:

- **Wann:** Hintergrund-Thread `knips-update`, erste Suche 4 Minuten nach dem Start, danach stündlich nachsehen, ob
  eine fällig ist — höchstens eine erfolgreiche Suche in 24 h (`updateLastCheck` in `settings.json`, Uhr zurück →
  fällig), nach einem Fehler 6 h Pause. Einstellung „Automatisch aktualisieren“ (`autoUpdate`, Standard an,
  Einstellungen → Über Knips) schaltet nur die automatische Suche ab; „Jetzt nach Updates suchen“ geht immer.
- **Nie** in Selbsttests, Test-Sandbox, CI (`CI`/`GITHUB_ACTIONS`) und Entwickler-Builds (Feature `dev`) —
  `knips_core::update::gate`. Ausnahme ist der Testkanal `KNIPS_UPDATE_FEED` (nur Feature `dev`; `https://…` oder
  `http://` auf 127.0.0.1/localhost, dann auch in Sandbox und CI). Nur dafür setzt `update::allow_test_feed` vor dem
  Start die HTTP-Ausnahme des Plugins (`dangerousInsecureTransportProtocol`) — Weitergabe-Builds enthalten den Code
  nicht. `KNIPS_UPDATE_DELAY` (Sekunden, Standard 5) ersetzt im Testkanal die 4 Minuten; Test-Befehle
  `knips://debug-update-check|debug-update-install|debug-quit` gibt es nur dort.
- **Laden:** Eine neuere Version (semver, nie gleich oder älter) lädt Knips im Hintergrund; das Plugin prüft die
  Minisign-Signatur über die Datei und dass sie genau die angekündigte Version nennt. Bereit liegt sie im Speicher
  und in `%LOCALAPPDATA%\de.birkgroup.knips\update\` (Installer + Feed): Nach einem Neustart von Windows steht sie
  ohne neuen Download wieder bereit (`restore_update` + `verify`; verändert → verworfen), nach der Installation räumt
  der Start den Ordner weg. Status für die Oberfläche: `Bootstrap.update` (`UpdateStatus`), Änderungen über
  `bootstrap-changed`.
- **Installieren:** Menü → „Beenden“ (`quit::leave`, ohne Neustart, siehe „Beenden und Herunterfahren“) oder
  „Neu starten und aktualisieren“ (`update_install`, Menü-Hinweis und Einstellungen → Über Knips; mit Neustart). Nie
  während einer Aufnahme, eines Scroll-Screenshots, offener Schreibvorgänge (`Store::writing`, `VideoJobs::busy`);
  der Knopf zusätzlich nicht bei offenen Editoren — er nennt den Grund statt eines Fensters. Der NSIS-Installer läuft
  passiv (`/P /UPDATE`, mit Neustart `/R`), pro Benutzer, ohne Administratorrechte; im Aktualisierungsmodus
  bleiben Einstellungen, Ablage, Verlauf, Druck-Taste (die Hooks in `installer-hooks.nsh` laufen nur beim
  Deinstallieren) und Verknüpfungen.
- **Bundle-Typ:** `tauri build` setzt ihn in die EXE (Updater sucht dann `windows-x86_64-nsis`, dann
  `windows-x86_64`); der SignPath-Weg baut mit `--no-binary-patching` und bekommt nur `windows-x86_64` — den einzigen
  Eintrag, den `release.yml` in `latest.json` schreibt.
- **Prüfen:** Selbsttest `update` (lokaler Feed, Wegwerf-Schlüssel A/B in `selftest_update.rs`), Ende-zu-Ende-Test
  `scripts/update-test.ps1` (CI: zwei Entwickler-Installer 0.0.1/0.0.2 mit Wegwerf-Schlüssel aus dem Lauf, Feed über
  `scripts/update-server.mjs`; Gegenproben, Neustart-Weg, Beenden-Weg, Zwischenspeicher), Feed-Werkzeug
  `scripts/update-feed.mjs` (erzeugt und prüft `latest.json` ohne Abhängigkeiten, gleiche Prüfung wie das Plugin).
  In der Oberfläche: `pnpm dev`, Adresse mit `?update` (Version bereit), `?updatefehler`, `?updateaus`.

## Beenden und Herunterfahren

`src-tauri/src/quit.rs`, Gegenstück zu `QuitGuard` auf dem Mac.

- **Menü → „Beenden“** (`quit::request`): Eine laufende Aufnahme und ein Scroll-Screenshot werden abgeschlossen, Bild-Editoren
  speichern und schließen sich, Video-Editoren fragen nacheinander nach ungespeicherten Änderungen. Dann wartet Knips auf offene
  Schreibvorgänge (höchstens 10 s, auf den Abschluss einer Aufnahme 60 s). Nach 1,5 s sagt eine Einblendung, warum Knips noch
  da ist. „Abbrechen“ in der Rückfrage, eine gescheiterte Zensur oder ein Speicherfehler brechen das Beenden ab (`quit_cancel`
  aus den Editoren, `Knips::alert`), sonst wäre die Meldung sofort wieder weg. Ein zweites „Beenden“ holt die Rückfrage
  nach vorn bzw. fragt „Trotzdem beenden?“. Solange Knips sich beendet, beginnt keine neue Aufnahme.
- **Abmelden und Herunterfahren:** tao behandelt `WM_QUERYENDSESSION` nicht, deshalb hört `knips_platform::session` mit einem
  eigenen verborgenen Fenster in einem eigenen Thread darauf. Knips speichert in den vier Sekunden, die Windows lässt, alles
  wie oben. Nur wenn sonst etwas verloren ginge (Rückfrage im Video-Editor, Export läuft), hält es das Herunterfahren auf und
  nennt den Grund in der Übersicht von Windows (`ShutdownBlockReasonCreate`).
- **Im letzten Moment** (`RunEvent::Exit`, auch wenn Windows Knips trotzdem beendet): Die Datei einer laufenden Aufnahme
  bekommt ihren Abschluss, und ein angekündigtes Bild kommt in die Zwischenablage. Den Rest legt der nächste Start ab
  (`recording::rescue_interrupted`, `Store::recover`).

## Bildschirmaufnahme: Grenzen und Fehler

- **Größe:** H.264 nimmt höchstens 4096 × 2304 Pixel an (Level 5.2), HEVC 4096 an der langen Kante. `knips_core::videosize::fit`
  verkleinert größere Bereiche gleichmäßig, wie auf dem Mac. Unter 48 Pixeln je Kante lehnt der H.264-Encoder von Windows ab
  (0xC00D36B4, in der CI gemessen): Flache Bereiche werden deshalb vergrößert, bis die kurze Kante 48 Pixel hat. Ist der
  Bereich dafür zu schmal (lange Kante über dem 85-Fachen der kurzen), sagt Knips „Bereich zu schmal für ein Video“.
- **Ungerade Maße:** Videos haben gerade Kanten. Aus 701 × 501 Pixeln nimmt Knips 700 × 500 auf (`VideoSize::source`), sonst
  würde das ganze Bild um ein Pixel gestaucht und jede Schrift weich. Beim Verkleinern (150 % → Bildschirmgröße) zählt jedes
  Quellpixel mit seinem Anteil (`pure::scale_rows`).
- **Auflösung ändert sich mittendrin** (Spiel, Beamer, Dock): Eine Vollbild-Aufnahme läuft weiter, das neue Bild kommt
  mittig auf Schwarz, falls das Seitenverhältnis anders ist. Passt ein aufgenommener Bereich nicht mehr auf den Bildschirm,
  endet die Aufnahme mit Meldung und ist gespeichert.
- **Export ohne Ton:** Kann der Export den Ton des Originals nicht lesen oder schreiben, meldet Knips „Video ohne Ton
  gespeichert“ mit dem Grund. Früher war das Video einfach stumm.
- **Platte fast voll:** Unter 300 MB beginnt keine Aufnahme, eine laufende endet von selbst und ist gespeichert. Endet eine
  Aufnahme ohne Zutun (Bildschirm abgesteckt, Encoder-Fehler, Platte), sagt eine Meldung, warum.
- **Encoder kommt nicht mit:** Der Sink Writer sammelt unbegrenzt, was der Encoder nicht schafft; bei 4K wären das Gigabytes.
  Ab einem Rückstau (`pure::max_backlog`) lässt der Recorder deshalb Bilder aus, der Export wartet.
- **Unterbrochen** (Absturz, Stromausfall): Der nächste Start legt die Aufnahme ab, es fehlen höchstens anderthalb Sekunden. Dafür
  steht sie beim Schreiben in Stücken auf der Platte (fragmentiertes MP4, `MFTranscodeContainerType_FMPEG4`). Ein gewöhnliches MP4
  hätte sein Verzeichnis erst am Ende und wäre ohne nicht lesbar.
  - **Umbau:** Fertig wird immer ein gewöhnliches Video daraus, beim Stopp wie nach einem Absturz (`media::settle` →
    `knips_core::mp4::flatten`). Bild und Ton bleiben, wo sie sind: Ein neues Verzeichnis kommt ans Ende, die alten Köpfe werden zu
    leeren Kästen. Das dauert auch bei Gigabytes nur Millisekunden. Liest Windows das Ergebnis nicht richtig, geht alles zurück.
  - **Wenn sich nichts bewegt:** Windows schließt ein Stück erst ab, wenn ein Bild kommt, und nimmt je Stück nur 0,32 s Ton mit. Im
    Stillstand blieb der Ton dadurch immer weiter zurück (gemessen 25.12.2026: nach 10 s Aufnahme 7,5 s Bild, 5,9 s Ton). Ohne Bild
    meldet der Schreiber deshalb alle 0,25 s eine Lücke (`IMFSinkWriter::SendStreamTick`, `writer::QUIET`), damit kamen 13,7 von 13,9 s
    Ton an. Ein stehendes Bild kommt außerdem jede Sekunde noch einmal ins Video (`recorder::BEAT`), denn geschrieben wird ein Bild
    erst mit dem nächsten. Mehr Bilder oder `MF_MPEG4SINK_MIN_FRAGMENT_DURATION` allein genügten nicht.
  - **Selbstprüfung:** Den Encoder bringt meist der Grafiktreiber mit. `media::pieces_available` schreibt deshalb nach dem Start ein
    winziges Video in Stücken und liest es zurück. Geht das schief, entstehen Aufnahmen auf diesem Rechner gleich als gewöhnliche
    Videos.
  - **Nicht zu retten** ist eine Aufnahme, solange ein anderes Programm die Datei festhält oder die Platte voll ist. Sie bleibt dann in
    `%TEMP%\Knips` liegen, und Knips versucht es alle 6 h wieder (`app::housekeeping`).

## Ton in Bildschirmvideos

Wie auf dem Mac: Computerton an („Computerton aufnehmen“, `recordingSystemAudio`), Mikrofon aus, beides unter Einstellungen →
Bildschirmaufnahme → Ton. Die Leiste zeigt je Quelle ein Symbol. Im Video steht am Ende eine Tonspur (AAC, 48 kHz), weil
Browser und die meisten Player nur die erste abspielen: mit Computerton Stereo (192 kbit/s), nur mit Mikrofon Mono (128 kbit/s).

- **Computerton** (`win/media/audio.rs`): Ab Build 20348, also unter Windows 11, liefert Windows alles, was andere Programme
  abspielen, egal auf welchem Gerät (WASAPI Process Loopback, Knips samt WebView2 ausgenommen). Unter Windows 10 nimmt Knips
  auf, was aus dem Standardgerät und dem Kommunikationsgerät kommt, und folgt ihnen, wenn jemand Kopfhörer ansteckt. Dort ist
  dann auch zu hören, was Knips selbst abspielt.
- **Mikrofon:** das Standardgerät mit allen Kanälen, die es hat; davon zählen die ersten beiden. Rechnet Windows selbst auf Mono
  um, summiert es alle Kanäle, und ein Audio-Interface käme um ein Vielfaches zu laut an.
- **Mischen** (`knips_core::audio`, Kern-Tests): Jeder Block trägt die Systemuhr, dieselbe wie die Bilder, und kommt an seine
  Stelle. Lücken werden zu Stille (Lautsprecher ohne Ton liefern gar keine Blöcke), Überlappungen fallen weg. Die Uhr eines
  Tongeräts geht nie genau wie die des Rechners; das gleicht der Mischer unhörbar aus, höchstens einen Wert je Block. Bis 0,8
  bleibt jeder Wert unverändert, darüber begrenzt er sanft auf höchstens 0,95.
- **Eine Quelle fehlt:** Die Aufnahme läuft ohne sie weiter, die Einblendung sagt es sofort, und nach dem Speichern erklärt ein
  Dialog den Grund (`Recorder::sound_problems`, „Im Video fehlt Ton“). Verschwindet ein Gerät unterwegs, sucht Knips es 3 s lang
  wieder: Bluetooth-Kopfhörer wechseln den Betrieb, sobald ihr Mikrofon angeht. Rechner ganz ohne Ausgabegerät nehmen still auf.
- **Encoder gewechselt:** Gibt der Hardware-Encoder bei den ersten Bildern auf, beginnt der Schreiber noch einmal ohne ihn. Der Ton
  vom Anfang ist dafür aufgehoben (`Mp4Writer::keep_audio`).
- **Export:** Beim Kürzen schneidet Knips den Ton auf den Wert genau (`export::Soundtrack`). Der AAC-Encoder übergeht Lücken in den
  Zeitstempeln, deshalb füllt `write_pcm` sie vorher mit Stille.

## Bildschirme kommen und gehen

Auflösung, Skalierung, Dock und Beamer ändern sich bei laufendem Knips, manchmal auch die Textgröße. `session::watch_screens` meldet das
(`WM_DISPLAYCHANGE`, `WM_DPICHANGED`, `WM_SETTINGCHANGE`, `UISettings`; 400 ms Ruhe abwarten), `app::screens_changed` richtet alles neu aus:

- Karten kommen wieder an ihre Ecke, auch die einer Aufnahme, die wegen des Wechsels endete (`Cards::show` fragt nach dem
  Bildschirm von jetzt, nicht nach dem vom Beginn). Pins und die Scroll-Leiste, die außerhalb lägen, rücken auf den nächsten Bildschirm
  (`IRect::pulled_in`, `wm::pull_in`).
- Ein offenes Auswahl-Overlay bricht ab, denn sein Standbild passt nicht mehr.
- „Letzter Bereich“ gilt nur, solange der ganze Bereich noch auf einen Bildschirm passt. Sonst sagt Knips das und öffnet die
  Auswahl.
- Bekommt ein Scroll-Screenshot 3 s lang kein Bild mehr (Bildschirm weg, gesperrt), speichert er, was er hat, mit Hinweis.
- Ist der Bildschirm weg, der gerade aufgenommen wird, endet die Aufnahme und ist gespeichert (`Recording::screens_changed`). Auf das
  Ereignis `Closed` von Graphics Capture ist dabei kein Verlass: Beim Abmelden („Nur PC-Bildschirm“, Win+P) kam es nicht, und die
  Aufnahme lief ohne neues Bild weiter.
- Gewöhnliche Fenster legt Windows 11 beim Abstecken selbst in die Taskleiste und holt sie beim Anstecken zurück.

## HDR

Auf einem Bildschirm mit HDR mischt Windows in linearem Licht (scRGB) und zeigt gewöhnliche Inhalte heller an als 1,0, je nach
Regler „Helligkeit von SDR-Inhalten“. Als 8-Bit-Bild fotografiert, schneidet Windows alles darüber ab: Helle Flächen laufen zu Weiß
zusammen, Farben verblassen. Knips nimmt dort deshalb in 16-Bit-Gleitkomma auf und rechnet selbst zurück (`knips_core::hdr`): Was ein
Programm in gewöhnlichen Farben gezeichnet hat, kommt mit denselben Zahlen heraus. Helleres als Weiß wird Weiß bzw. die hellste Farbe
mit demselben Ton.

Das gilt für Standbilder, Fenster, Scroll-Screenshots und Videos. `win/hdr.rs` fragt je Bildschirm, ob HDR an ist und wie hell
gewöhnliche Inhalte sind. Während einer Aufnahme behält `hdr::Watch` das im Blick: Spiele schalten HDR beim Start ein.

## Kürzel (Windows-Standard)

**Raw Input bleibt aus** (`device_event_filter(Always)` in `main.rs`): tao meldet sonst Tastatur und Maus für Raw Input
an (Geräte-Ereignisse, die Knips nicht braucht). Solange das besteht, ruft Windows die Low-Level-Hooks von Knips nicht
auf, während ein Knips-Fenster im Vordergrund ist — in der CI 0 Aufrufe, mit WebView2 wie mit einem schlichten
Win32-Fenster, für Tasten aus Knips wie aus einem anderen Prozess, mit und ohne Modul-Handle, beide Prozesse „Hoch“;
mit fremdem Fenster vorn oder ohne die Anmeldung 6 von 6. Bis 1.0.0 nahm deshalb „Kürzel festlegen“ keine Taste an
(die Tasten landeten in der Seite), und Hook-Kürzel (Druck, Win-Kombinationen) blieben über eigenen Fenstern stumm.

**Festlegen** (Einstellungen → Tastaturkürzel): Klick auf ein Kürzel → `hotkey_record` → der Hook-Thread hängt den
Tastatur-Hook frisch ein (einen still entfernten hielte `HOOK` sonst für aktiv), erneuert ihn während der Aufnahme
alle 2 s und schluckt bis zum Ergebnis jede Taste, in allen Apps. Im Hook-Thread läuft nichts, was hängen kann
(Signalton und Rückmeldung in eigenem Thread), sonst hängt Windows den Hook nach einer Zeitüberschreitung still aus.
Unter dem Kürzel steht solange der Hinweis „Taste oder Kombination drücken. Esc bricht ab, Rücktaste entfernt.“
Gültig ist jede Taste außer reinen Modifiern, mit und ohne Strg/Alt/Win/Umschalt (`KeyCombo::is_valid`): auch Pos1,
„A“, Umschalt+A, Entf. Nur Esc (bricht ab) und Rücktaste ohne Strg/Alt/Win (entfernt) lassen sich so nicht allein
belegen. Was keine Taste ist (Zeichen per Unicode-Eingabe von Bildschirmtastatur oder Passwortmanager = VK_PACKET,
Eingabemethoden), piept, meldet `hotkey-recorded` mit `result: "invalid"` („Keine Taste erkannt – …“, Zeile mit rotem
Punkt, der Knopf zuckt kurz) und die Aufnahme läuft weiter. Verliert das Einstellungsfenster den Fokus oder wird es
geschlossen, endet die Aufnahme (`blur` in `panes.tsx`, `app::on_window_destroyed`) — sonst schluckte der Hook weiter
Tasten in anderen Apps.

**Einzelne Tasten** (Pos1, „A“, Umschalt+A, F8) registriert Knips wie Kombinationen per `RegisterHotKey` (Modifier 0 bzw.
Umschalt, `MOD_NOREPEAT`). Den Hook brauchen sie nicht: Windows gibt den Tastendruck eines registrierten Kürzels nicht an
die App im Vordergrund weiter (in der CI geprüft: Pos1 kommt in der Seite nicht an, eine freie Taste schon), auch über
eigenen Fenstern, und `RegisterHotKey` hängt nicht wie der Hook an Zeitlimits. Nur das Loslassen kommt an, das bei
diesen Tasten nichts auslöst. Liegt eine Taste zum Tippen oder Navigieren allein auf einem Kürzel
(`KeyCombo::is_typing_key`: Buchstaben, Ziffern, Zeichen, Leertaste, Eingabe, Tab, Pos1, Ende, Bild↑/↓, Pfeile, Entf,
Ziffernblock; ohne Strg/Alt/Win, auch mit Umschalt), steht unter dem Kürzel als Hinweis (Info-Symbol in Königsblau, kein
Fehler) „Pos1 wirkt jetzt überall – in anderen Apps geht Pos1 dann nicht mehr.“ (`hotkeys::typing_note`, Bootstrap
`hotkeyNotes`). Hat ein anderes Programm eine solche Taste schon registriert, nimmt Knips sie ihm nicht per Hook weg (das
täte es in jeder App): Das Kürzel landet in `hotkey_failures`, darunter steht „Von einer anderen App belegt – wähl ein
anderes Kürzel.“, der Start-Bereich zählt es als offenen Schritt. Belegte Kombinationen, Druck und F-Tasten übernimmt
der Hook wie bisher.

Druck = Bereich (Leertaste: Fenster) · Alt+Druck = Fenster · Strg+Druck = Bildschirm · Umschalt+Druck =
Video starten/stoppen. „Mac-Belegung“ in den Einstellungen: Win+Umschalt+4/2/3/5. Windows 11 gibt Druck
dem Bildschirmausschnitt — Knips fragt beim ersten Start einmal, ob es die Taste übernehmen darf
(`HKCU\Control Panel\Keyboard\PrintScreenKeyForSnippingEnabled`), und fängt sie sonst per Hook ab.

Strg+Alt ist unter Windows dasselbe wie AltGr: Eine aufgenommene Kombination, die auf dem aktuellen oder einem
anderen installierten Layout ein Zeichen tippt (deutsch Strg+Alt+Q = „@“, +E = „€“), lehnt Knips ab
(`knips_platform::hotkeys::altgr_char` per `ToUnicodeEx`, Meldung in Einstellungen → Tastaturkürzel,
Ereignis `hotkey-recorded` mit `result: "rejected"`). Schon gespeicherte Kürzel bleiben. Tastennamen: Zeichentasten
(OEM 0xBA–0xE2) wie auf dem aktuellen Layout beschriftet (`hotkeys::key_name`, `MapVirtualKeyExW`; US „;“ statt
„Ü“), Buchstaben/Ziffern nach dem Virtual-Key, Sondertasten deutsch; die Attrappe nimmt die deutschen Namen
aus `knips_core::settings::key_name`.

## Ablage, Datenschutz, Deinstallation

Wie auf dem Mac: Ablage `Bilder\Knips` (immer die gerenderte, zensierte Fassung). Größe nach Einstellungen → Export
(`ExportSize` in knips-core, Regeln mit Kern-Tests in `settings.rs`), Standard **„Automatisch“**:

- Über 100 % Skalierung bleibt die volle Auflösung, die Farben werden auf höchstens 256 reduziert und als PNG mit
  Farbtabelle geschrieben (`imageops::encode_palette`: Rust-Paket `imagequant`, GPL-3.0-or-later, ohne `threads`;
  `png` direkt für Farbtabelle und Durchsicht).
- Reichen 256 Farben nicht, ohne dass man es sähe (`PALETTE_MIN_QUALITY` 85: Fotos, Videobilder), oder ist das Bild
  größer als 40 MP: verlustfrei — bei ganzzahliger Skalierung (200 %) in Bildschirmgröße, bei krummer (125 %, 150 %)
  in voller Auflösung (`Settings::fallback_factor`). „Automatisch“ rechnet nie um 0,8 oder 0,667 um: Das mischt
  Nachbarpixel und macht Schrift weich. Dasselbe gilt für JPEG.
- Bei 100 % ändert sich nichts. „Bildschirmgröße (1×)“ und „Volle Auflösung“ arbeiten wie bisher, verlustfrei.
- Was es wurde, steht erst nach dem Kodieren fest (`ImagePromise::adaptive`); die Maße des Eintrags zieht
  `Store::settle_output` nach. Das Original bleibt immer verlustfrei.
- Einstellungen bis 1.0.2 (`exportAtScreenSize`): ausgeschaltet → „Volle Auflösung“, sonst „Automatisch“
  (`Settings::migrate_export_size`).

**Auflösung in Datei und Zwischenablage** (`knips_core::dpi`): Bei 125 % und mehr steht die Skalierung in der Datei (PNG `pHYs`,
JPEG JFIF) und im Bild der Zwischenablage (`biXPelsPerMeter`), wie auf dem Mac. Word, Outlook und Paint zeigen das Bild dann so
groß wie auf dem Bildschirm, „Anpinnen“ ebenso. In Bildschirmgröße und bei 100 % steht nichts darin.

**Fremde Bilder** (`Store::import_image`): PNG, JPEG, WebP, GIF, BMP und TIFF liest das Rust-Paket `image`, alles andere
(HEIC, AVIF, JPEG XR) die Bildfunktionen von Windows (`knips_platform::images`). Fehlt dafür eine Erweiterung aus dem Microsoft Store,
nennt die Meldung sie. Hochkant fotografierte Bilder werden aufrecht gestellt (EXIF).

Die Datei im Ablageordner wird dichter gepackt als Original und Vorschaubild (`imageops::encode_compact`,
`ImagePromise::compact`): gleiche Pixel, rund 30 % kleiner (gemessen 13.11.2026 an 40 Aufnahmen: 54,6 → 38,0 MB),
dafür im Schnitt 0,14 s statt 0,01 s im Hintergrund.
Alles andere liegt in den Ordnern der App-Kennung (`paths.rs`), nie im Installationsordner
(`%LOCALAPPDATA%\Knips`): Originale + Bearbeitungsstand in `%LOCALAPPDATA%\de.birkgroup.knips\items\<id>\`,
daneben `EBWebView\` (WebView2) und `logs\`; Einstellungen in `%APPDATA%\de.birkgroup.knips\settings.json`.
Bis 1.0.0 lagen die Originale im Installationsordner und die Einstellungen in `%APPDATA%\Knips` —
`paths::migrate_legacy` holt sie beim Start (vor dem Laden) an den neuen Ort.

- **Ablauf:** Originale verfallen nach der Frist (Standard 30 Tage) beim Start und alle 6 h
  (`app::housekeeping`, offene Editoren ausgenommen). Dateien im Ablageordner bleiben.
- **Zwischendateien** `%TEMP%\Knips` (unzensierte Video-Einzelbilder `video-thumbs\<id>-<rev>-<i>.jpg`,
  laufende Aufnahmen/Exporte, Pins): beim Start ganz geleert, alle 6 h, was einen Tag unverändert ist
  (Pins und offene Video-Editoren ausgenommen). Unterbrochene Aufnahmen bleiben, bis sie gerettet sind. Ältere Vorschaubilder einer Aufnahme fallen beim Erzeugen
  neuer weg; Löschen und „Originale löschen“ nehmen sie mit.
- **Speichern:** Fehler bleiben nicht stumm. Der Editor wartet, bis die Datei im Ablageordner ersetzt
  ist (`store::Written`); sonst Dialog „Nicht gespeichert“ (Grund; die Datei hat noch den alten Stand),
  „Fertig“ schließt nur nach Erfolg. Fehler beim Speichern nach der Aufnahme und beim Löschen meldet
  `Store::set_on_error` als Dialog. Geschrieben wird immer erst daneben, dann ersetzt (`write_atomic`); hält ein Virenscanner
  die Datei kurz fest, versucht Knips es noch einmal.
- **Ablageordner nicht erreichbar** (Laufwerk abgezogen, keine Schreibrechte, „Überwachter Ordnerzugriff“): Die Datei kommt
  nach `Bilder\Knips`, mit Hinweis. Geht auch das nicht, bleibt sie unter ihrem Namen in Knips
  (`items\<id>\<Name>.png`, `Store::is_kept`); Kopieren, Ziehen und Bearbeiten gehen wie sonst. Solche Aufnahmen verfallen
  nicht, „Originale löschen“ verschont sie, und sobald ein Ordner wieder erreichbar ist, legt `place_kept` sie dort ab
  (beim Start, nach der nächsten geglückten Aufnahme, nach einem Ordnerwechsel). Knips weicht nur aus, wenn der ganze Ordner
  fehlt. Lässt sich bloß die Datei nicht ersetzen, bleibt es ein Fehler, sonst läge dort unbemerkt die alte Fassung.
- **Ablageordner antwortet nicht** (Netzlaufwerk, dessen Server fehlt oder schläft): Windows wartet dann 21 s auf die erste Anfrage
  und lehnt danach eine Weile sofort ab (gemessen 25.12.2026). Darauf wartet nur ein Hintergrund-Thread. Karte, Zwischenablage und Editor
  kommen nach spätestens 0,4 s (`Store::reserve_soon`, `Store::with_original`), die Datei folgt, sobald klar ist, wohin. Auch der Start
  fasst keine Datei im Ablageordner an. Bis 1.0.2 gab er jede einzeln für die Fenster frei, solange fehlten Symbol und Kürzel.
- **Datei verschoben oder gelöscht:** Karte, Verlauf und Editor sagen „Die Datei ist nicht mehr da – verschoben oder gelöscht“,
  statt „Kopiert“ zu melden oder nichts zu tun (`commands::on_disk`).
- **Absturz mittendrin:** Zuerst kommt das Original samt Eintrag auf die Platte, dann die Datei im Ablageordner. Der Start
  holt nach, was fehlt (`Store::recover`): Eintrag ohne Datei, Original ohne lesbaren Eintrag. War die Aufnahme schon
  bearbeitet, bleibt das Original in Knips, denn es ist unzensiert. Löschen legt vorher den Vermerk `geloescht` an, damit
  nichts zurückkommt.
- **Einstellungen:** `settings.json` wird Feld für Feld gelesen (`knips_core::lenient`): Ein unbekannter oder
  unlesbarer Wert kostet nur sich selbst. Eine abgeschnittene Datei bleibt als `settings.defekt.json` liegen.
- **Löschen:** in den Papierkorb (`FOF_WANTNUKEWARNING` als Netz). Laufwerke ohne Papierkorb
  (`shell::can_trash`: Netzlaufwerk, Wechseldatenträger, „sofort löschen“, Richtlinie) → erst Rückfrage
  „Endgültig löschen?“ (`store::delete_item`). Klappt der Papierkorb nicht, bleibt die Datei liegen.
- **Zwischenablage:** Das automatische Kopieren nach der Aufnahme (noch unzensiert) ist privat
  (`set_item_image(…, private)`: `ExcludeClipboardContentFromMonitorProcessing`,
  `CanIncludeInClipboardHistory = 0`, `CanUploadToCloudClipboard = 0`) — nicht in Win+V, nicht in der
  Cloud. Kopieren aus Karte, Editor und Pin bleibt normal. Knips merkt sich, welche Aufnahme es zuletzt hineingelegt hat
  (`clipboard::set_item_image`): Speichert der Editor sie und hat seitdem niemand etwas anderes kopiert, ersetzt
  `replace_image` das unzensierte Bild durch die neue Fassung. Geprüft wird bei geöffneter Zwischenablage, dazwischen kann
  also niemand etwas ablegen. Hält ein anderes Programm die Zwischenablage fest, meldet Knips das statt „Kopiert“. Bilder
  sind nur angekündigt und werden erst beim Einfügen erzeugt — vor dem Beenden liefert `flush` sie aus (`RunEvent::Exit`,
  vor einer Aktualisierung), sonst wäre die Zwischenablage danach leer.
- **Bildschirmübertragungen (Teams, Discord, OBS):** Knips-Fenster sind für andere Apps sichtbar wie jedes
  andere Fenster (bis 1.0.0 waren alle per `WDA_EXCLUDEFROMCAPTURE` aus jeder Aufnahme ausgeschlossen — Discord
  zeigte Knips nicht). Aus Knips' eigenen Bildern bleiben sie trotzdem heraus (Regeln in `wm.rs`):
  Standbild → `wm::conceal_for_still` schließt alle Knips-Fenster für die Dauer des Standbilds aus (nur für
  Aufnahmen, auf dem Bildschirm ändert sich nichts; wirkt sofort, CI: ~40 ms samt Standbild); Video und
  Scroll-Screenshot → `wm::set_capture_session`: Karten (`Cards::suspend`/`resume`) und Menü weg, alle Fenster ausgeschlossen, bis die
  Aufnahme endet. Immer ausgeschlossen ist, was zur Aufnahme gehört: Overlay, Rahmen (Plattform-Teil) und
  `wm::CAPTURE_CHROME` (Einblendung, Aufnahme-Leiste, Countdown, Scroll-Leiste). Einstellungen → Datenschutz →
  „In Bildschirmübertragungen verbergen“ (`hideFromScreenSharing`, Standard aus) schließt alle Knips-Fenster aus,
  sofort auch offene (`wm::apply_capture_policy_all`), etwa damit unzensierte Originale im Editor nicht im Stream
  landen. In der Test-Sandbox bleibt alles sichtbar (Selbsttests fotografieren die Fenster), außer im Test
  `sharing` (`wm::set_sandbox_exclusion`).
  Ein verborgenes Fenster bleibt ausgeschlossen, bis es erscheint: Hebt man das vorher auf, liegt es manchmal als weiße Fläche im
  Bildschirmbild. Deshalb zeigen `wm::show` und `wm::present` das Fenster zuerst und stellen dann ein, was gilt. Solange ein
  Standbild entsteht (`STILLS`), sind alle Fenster ausgeschlossen, auch eines, das genau dann erscheint.
- **WebView2:** Alle Fenster laufen InPrivate (`wm::Spec::incognito`) — Originale, Vorschaubilder und
  Videos, die über das Asset-Protokoll geladen werden (Tauri schickt kein `Cache-Control`), landen nicht
  im Festplatten-Cache von `EBWebView`. In der CI landete auch ohne InPrivate nichts davon im Cache;
  InPrivate bleibt als Absicherung. Folge: `localStorage` gilt nur bis zum Beenden.
- **Text kopieren:** immer Texterkennung auf der gerenderten Fassung — Karte: die gespeicherte Datei, Editor: das Bild,
  wie es gerade aussieht (`editor_copy_text`, mit Zuschnitt und Zensur). Was verdeckt oder weggeschnitten ist, sieht die
  Texterkennung nicht. Bis 1.0.2 filterte der Editor stattdessen die Zeilen des Originals nach der Lage der Balken.
- **Symbol in der Taskleiste** (`tray.rs`): Windows 11 legt neue Symbole hinter den Pfeil, und wer sie dort nicht sucht, findet Knips
  nicht. Deshalb zeigt der allererste Start nach den Fragen zur Druck-Taste und zur Statistik die Startseite, und wer Knips noch einmal
  öffnet, bekommt die Einstellungen (`app::second_instance`, wie auf dem Mac). Auf der Startseite führt „Immer zeigen …“ zu den
  Taskleisten-Einstellungen von Windows; ob das Symbol dort schon fest steht, liest `shell::tray_icon_pinned`
  (`HKCU\Control Panel\NotifyIconSettings`, nur Windows 11). Direkt nach dem Anmelden nimmt der Explorer ein Symbol manchmal nicht an, und
  das Paket `tray-icon` versucht es erst wieder, wenn der Explorer neu startet. Knips sieht deshalb selbst nach (`tray::lost`, in der
  ersten Minute alle 3 s, danach alle 30 s) und meldet es neu an.
- **Start mit Windows** (`win/autostart.rs`): Der erste Start trägt Knips unter `HKCU\…\Run` ein, für diesen Benutzer und mit
  dem Pfad in Anführungszeichen. Danach gilt, was bei Windows eingestellt ist: Wer den Autostart im Task-Manager abschaltet, bei dem
  bleibt er aus, und der Schalter in den Einstellungen zeigt es (abgeglichen beim Start und wenn das Fenster nach vorn kommt). Bis
  1.0.2 schaltete ihn jeder Start von Knips wieder ein. Einmal als Administrator gestartet, trug sich Knips außerdem für alle
  Benutzer ein; `Entry::repair` holt das zurück, sobald die Rechte dafür reichen. Bis dahin bleibt nur dieser eine Eintrag, sonst
  startete Knips bei jeder Anmeldung zweimal.
- **Deinstallation** (`src-tauri/installer-hooks.nsh` über `bundle.windows.nsis.installerHooks`): gibt
  die Druck-Taste immer an Windows zurück, wenn Knips sie übernommen hat (Vermerk `HKCU\Software\Knips`:
  `PrintScreenKeyTaken`, `PrintScreenKeyOriginal`, geschrieben von `hotkeys::set_snipping_key`; für
  Übernahmen aus 1.0.0 beim Start nachgeholt). Mit „App-Daten löschen“ entfernt Tauri
  `%APPDATA%`/`%LOCALAPPDATA%\de.birkgroup.knips`, der Hook zusätzlich die Orte bis 1.0.0 und `%TEMP%\Knips`.
  Still: `uninstall.exe /S /DELETEAPPDATA`. Beim Aktualisieren (`/UPDATE`) passiert nichts davon.

## Stand

Fertig und auf echtem Windows geprüft, zuletzt am 25.12.2026 mit Version 1.1.0. Die Rechner von GitHub sind Windows Server 2025,
Build 26100 wie Windows 11 24H2, ohne Grafikkarte. Dort laufen alle Selbsttests, dazu Installation, Deinstallation und eine
Aktualisierung von Ende zu Ende mit echten Installern. Auf dem Mac laufen die Kern-Tests, die Oberfläche im Browser, die
Ablage-Tests mit der Attrappe und der Windows-Cross-Check.

**Nur am Gerät prüfbar:**

- **Grafikkarte:** Hardware-Encoder für H.264 und HEVC (abgesichert durch die Selbstprüfung nach dem Start), das erste
  Standbild nach dem Start, ein echter HDR-Bildschirm.
- **Tastatur:** Kürzel neben Programmen, die dieselben Tasten wollen (AutoHotkey, Tools der Hersteller).
- **Andere Programme:** Ziehen aus den Karten nach Word, Outlook, Discord oder in den Browser (in den Explorer prüft es `cards`) und
  Einfügen dort. Übertragungen in Teams, Discord und OBS mit und ohne „In Bildschirmübertragungen verbergen“.
- **Ton:** Bluetooth-Kopfhörer, ein echtes Mikrofon, die Gegenseite in einem echten Videocall.
- **Andere Windows-Fassungen:** Windows 10, eine echte N-Edition, Windows auf ARM. Windows 10 vor 2004 und die N-Edition sind in
  den Selbsttests nur simuliert.
- **Aktualisierung** von einem veröffentlichten Release zum nächsten, auch über Proxys und in Firmennetzen.

## Windows-Ausgaben und ältere Versionen

- **N/KN ohne Media Feature Pack:** Media Foundation fehlt. `knips.exe` lädt `mfplat.dll` und `mfreadwrite.dll`
  deshalb verzögert (`src-tauri/build.rs`: `/DELAYLOAD` + `delayimp.lib`), `mf.dll` gar nicht; `media::available()`
  prüft sie per `LoadLibraryExW` im Systemordner, `util::enter()` vor jeder MF-Funktion (ein Aufruf ohne DLL
  würde den Prozess beenden). Ohne MF: Video-Kürzel/Menü zeigen den Hinweis „Media Feature Pack“ mit Knopf
  `ms-settings:optionalfeatures`, Einstellungen → Bildschirmaufnahme ebenso, Video-Editor/Export melden ihn
  als Fehler; Screenshots, Texterkennung, Zwischenablage laufen normal. Neue MF-Funktionen nur hinter `enter()`.
- **HEVC** wird nur angeboten (`hevcAvailable`), wenn ein kurzes Testvideo sich schreiben **und** lesen lässt —
  Grafiktreiber bringen oft nur den Encoder mit, ohne „HEVC-Videoerweiterung“ wäre die Aufnahme unlesbar.
  Lässt sich eine Aufnahme trotzdem nicht übernehmen, landet sie unbearbeitet im Ablageordner (Meldung nennt den Pfad).
- **Variable Bildrate:** Aufnahmen schreiben nur Bilder bei Änderungen, sonst jede Sekunde eines; die MP4-Angabe ist der
  Durchschnitt (CI: 30 fps eingestellt → 2,4 fps). `probe` liefert deshalb die wirksame Rate aus den Bildabständen
  (`pure::effective_fps`), der Export nimmt sie (unter 24 → 30) und wiederholt stehende Bilder zeitgenau.
- **Vor Windows 10 2004 (Build 19041):** `WDA_EXCLUDEFROMCAPTURE` wirkt wie `WDA_MONITOR` (Fenster schwarz,
  beim Aufnahmerahmen das ganze Video) → wird nie gesetzt (`capture::exclusion_supported`); stattdessen verhüllt
  `wm::conceal_for_still` sichtbare Knips-Fenster für Standbilder kurz (`DWMWA_CLOAK`, bis die Auswahl vorbei ist).
  In Videos und Scroll-Aufnahmen können dort eigene Fenster und Leisten erscheinen, wenn sie im Bereich liegen
  (Stopp-Leiste bei Vollbild; Karten und Menü verschwinden beim Start). „In Bildschirmübertragungen verbergen“ ist
  dort gesperrt (`captureExclusionSupported`).
  `SetIsCursorCaptureEnabled` (ab 2004) und `SetIsBorderRequired` (ab Windows 11) sind optional.
- **Mikrofon:** Windows fragt bei Desktop-Apps nicht nach. Ist der Zugriff aus, sagt es die Einblendung beim Start, und der
  Dialog nach dem Speichern führt mit einem Knopf zu den Datenschutz-Schaltern (`ms-settings:privacy-microphone`). Ein Nein gilt, bis
  das Programm neu startet (in der CI gemessen), deshalb rät der Dialog dazu, Knips nach dem Erlauben neu zu öffnen.
- **Abstürze:** Panic-Hook (`crash.rs`) schreibt Thread, Stelle und Rückverfolgung ins Log; Wächter setzen
  „Overlay aktiv“, „Overlay wird vorbereitet“ und den Aufnahme-Zustand auch nach einem Panic zurück.

## Abläufe mit mehreren Threads

- **Scroll-Screenshot:** Der Aufnahme-Thread nimmt den Stitcher für jedes Bild heraus (Vergleichen und Anhängen, bei
  4K ~0,1 s). Kam „Fertig“ genau dann, fand `finish` nichts und der ganze Screenshot ging still verloren (bis 1.0.2).
  `knips_core::stitch::Handoff` (Kern-Tests) merkt sich das: Der Aufnahme-Thread bekommt beim Zurückgeben
  `Returned::Save` und speichert selbst. Sitzungsnummern halten Nachzügler aus der nächsten Sitzung heraus.
- **Aufnahme in der Liste = Schreiben angemeldet:** `Store::add_image` ruft `begin_write`, bevor der Eintrag in die Liste kommt.
  Andersherum fand, wer gleich danach „Kopieren“, „Öffnen“ oder „Ziehen“ wählte, nichts, worauf er warten könnte, und griff nach
  einer Datei, die es noch nicht gab (`selftest_safety::listed_and_written`).
- **Originale im Speicher:** Die letzten vier behält Knips eine Minute lang, damit der Editor sofort da ist, danach gibt ein eigener
  Thread sie frei (`Store::remember`). Bis 1.0.2 räumte erst das nächste Öffnen auf, und nach vier Aufnahmen eines 4K-Bildschirms
  blieben 130 MB belegt.
- **Dateinamen:** `Store::reserve_in` reserviert den Namen erst und sieht dann nach, ob es die Datei schon gibt. Andersherum bekämen
  zwei Aufnahmen in derselben Sekunde (zwei Threads) denselben Namen. Nachgesehen wird ohne Sperre, sonst wartete auf ein
  Netzlaufwerk jeder, der nur die Liste braucht.
- **Ziehen, bevor die Datei fertig ist:** Knips wartet auf sie. Ist die Maustaste dann schon los, zieht es nicht mehr und sagt das. Windows
  ließe die Datei sonst fallen, wo der Zeiger inzwischen steht, etwa in einem Chat (`commands::item_start_drag`).
- **Ein Standbild zur Zeit:** „Ganzer Bildschirm“ und „Letzter Bereich“ laufen ohne Overlay; ein zweiter Auslöser
  während der Aufnahme (Taste prellt, doppelt gedrückt) wird verworfen (`Coordinator::still_in_flight`).
- **Bild-Editor:** Solange ein Speichern oder Kopieren unterwegs ist (Bild wird gerendert oder an Rust geschickt),
  geht das Fenster nicht zu — weder über „Fertig“ noch über das Schließen-Kreuz (`inFlight` in `Editor.tsx`). Ein
  Doppelklick auf „Fertig“ schloss sonst das Fenster, bevor die Pixel bei Rust ankamen; die Datei im Ablageordner blieb
  ohne die neuen Zensuren.
- **Gehaltene Tasten:** Wiederholungen zählen nicht, wo eine Taste umschaltet oder beendet — Leertaste im Video-Editor,
  Esc und Eingabe im Bild-Editor, Strg+C/S/Eingabe. Der Tastatur-Hook hält eine verschluckte Taste höchstens 2,5 s ohne
  neue Meldung für gehalten (`STALE_SWALLOW_MS`): Bleibt ihr Loslassen aus (Hook von Windows still ausgehängt,
  Sperrbildschirm), reagierte das Kürzel sonst erst beim zweiten Druck. Neu belegen (`clear_slots`) löscht die
  Markierungen nicht mehr — die eben aufgenommene, noch gehaltene Taste löste sonst ihr neues Kürzel gleich aus.
- **Auswahl-Overlay:** Rechtsklick bricht beim Loslassen ab (beim Drücken bekäme das Fenster darunter das Loslassen
  allein und öffnete sein Kontextmenü); Esc, Leertaste und Eingabe gelten auch mit gehaltenem Alt (`WM_SYSKEYDOWN`).

## Windows-Eigenheiten (gefunden in der CI)

- Texterkennung: Bildschirmfotos wie auf dem Mac als Ganzes auf ≤ 2048 px. Hohe/breite Bilder
  (Scroll-Screenshots) würden dabei unlesbar klein — `knips_core::ocrtiles` zerlegt sie in überlappende
  Kacheln (≤ 2048 px, nie stärker als 0,5 verkleinert, Überlappung 384 px); jedes Wort zählt in der
  Kachel seiner Mitte, über Kachelgrenzen laufende Zeilen werden wieder eine.
- Scroll-Screenshots höchstens `stitch::MAX_HEIGHT` = 30 000 px (Canvas des Editors); dann endet die
  Aufnahme von selbst mit Hinweis. Behalten werden nur die neuen Zeilen, nicht jedes Einzelbild.

- H.264 speichert Blöcke von 16 × 16 Pixeln. Der Decoder von Windows gibt deshalb aufgefüllte Bilder heraus (704 × 512 für 700 × 500,
  1920 × 1088 für 1080p) und sagt das oft erst mit dem ersten Bild. Was davon zu sehen ist, steht in
  `MF_MT_MINIMUM_DISPLAY_APERTURE` (`pure::visible_part`). Bis 1.0.2 stauchte der Export solche Videos um ein paar Pixel.
- Media-Foundation-H.264 schreibt sonst B-Bilder ohne Edit-Liste → alle Zeitstempel ein Bild zu spät.
  Encoder deshalb mit `CODECAPI_AVEncMPVDefaultBPictureCount = 0`; der Leser zählt das erste Bild als 0.
- Erstes Bild: Desktop Duplication kann als Meldung nur den Mauszeiger liefern (`LastPresentTime` = 0) — die
  Textur ist dann direkt nach `DuplicateOutput` noch leer, also schwarz. `capture::dda_still` nimmt nur Meldungen
  mit Desktop-Bild (`DdaFrame::has_image`, auch `Dda::grab` für Scroll-Screenshots), wartet höchstens 300 ms und
  nimmt sonst Graphics Capture; ein ganz schwarzes Bild (`Brightness::is_blank`) gilt nur, wenn auch Graphics
  Capture nichts anderes zeigt. `capture::freeze_notes` hält fest, was geschah (Selbsttest `firstshot`). Auf den Rechnern von
  GitHub kam die leere erste Meldung nie vor (0 von 12 frischen Sitzungen, auch bei bewegtem Zeiger), der Test simuliert sie.
- `SetWindowDisplayAffinity(WDA_NONE)` auf ein verborgenes Web-Fenster (vorgewärmtes Menü, Leisten) lässt es manchmal als weiße
  Fläche oben links im Bildschirmbild erscheinen, für alle, die gerade zusehen (CI, Selbsttest `sharing`, etwa in jedem vierten
  Lauf). `capture::exclude_from_capture` hebt den Ausschluss deshalb nur bei sichtbaren Fenstern auf und setzt den Wert nur, wenn er
  sich ändert.
- Dass ein Fenster den Fokus verloren hat, meldet WebView2 aus einem anderen Prozess, also verspätet. Schloss jemand das Menü und
  öffnete es gleich wieder, kam die Meldung vom ersten Mal erst jetzt an, und das Menü ging sofort zu (CI, Selbsttest
  `soak`). `menu::close_if_left` fragt deshalb Windows, welches Fenster wirklich vorn ist.
- Verschwindet ein Fenster unter der Maus, hält seine Seite sie danach noch für da, auch wenn sie längst woanders ist: `:hover` und
  `mouseenter` gelten, sobald dort wieder etwas liegt, nur `mousemove` kommt nicht. Nach „Alle schließen“ war die nächste Karte deshalb
  bis 1.0.2 abgedunkelt und ging nicht von selbst (CI, Selbsttest `cards`). Jetzt zählt die Maus dort erst, wenn sie sich bewegt
  (`awake` in `Cards.tsx`), und vor dem Ausblenden fragt Knips Windows, wo sie steht (`Cards::under_mouse`).
- Auswahl-Overlay: Was in ein noch nie gezeigtes Fenster gezeichnet wird, kann verloren gehen, und bis zum ersten
  `WM_PAINT` wäre es schwarz. `create_overlay` zeigt die Fenster deshalb verhüllt (`DWMWA_CLOAK`), zeichnet das
  erste Bild und enthüllt sie dann.
- Graphics Capture lehnt die rahmenlosen, nicht aktivierbaren Leisten (`WS_EX_NOACTIVATE`) mit
  E_INVALIDARG ab — `capture::own_window_image` schneidet sie dann aus dem Bildschirmbild.
- Windows-Texterkennung verliert bei „sk_live_…“-Schlüsseln gern den Anfang (erst 3× vergrößert vollständig);
  „…-Key:“/„Schlüssel:“ zählen deshalb als Bezeichner, der Balken deckt den ganzen Schlüssel.
  Testbild-Geheimnisse sind erfunden; den Stripe-Schlüssel (`sample::STRIPE_KEY`) nie als ein Literal
  `sk_` + `live_…` schreiben, sondern zusammengesetzt (`concat!`, in TS `"sk_" + "live_…"`) — sonst schlagen
  Secret-Scanner (GitHub-Push-Schutz) an.
- Editor ist auf 90 % des Arbeitsbereichs begrenzt (Mac: ≥ 1140 pt) → Werkzeugleiste wird unter
  1480/1400/1250/1180/1000/940/820 px schrittweise kompakter (Stufen in `src/editor/editor.css`, ab 1250 Farben als
  Popover; passt mit Auto-Zensur bis ~760 px). Video-Editor (mind. 900 px): unter 1020 px nur Symbole für Zensur-Stil
  und Auto-Zensur. Menü 360 statt 340 px breit (Kürzel sind Wörter).
