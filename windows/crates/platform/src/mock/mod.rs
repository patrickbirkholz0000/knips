//! Attrappe für macOS/Linux: gleiche Schnittstelle wie `win/`, damit die App zum Entwickeln der
//! Oberfläche startet. Aufnahmen liefern ein Beispielbild, Video gibt es nicht.
//! **Diese Datei ist die Referenz für die Signaturen** — `win/` muss exakt dieselben anbieten.

pub mod monitors {
    use crate::types::{IRect, Monitor};

    pub fn list() -> Vec<Monitor> {
        vec![Monitor {
            id: 1,
            name: "MOCK1".into(),
            rect: IRect::new(0, 0, 2880, 1800),
            work: IRect::new(0, 0, 2880, 1720),
            scale: 2.0,
            primary: true,
        }]
    }

    /// Derselbe Bildschirm, wie er jetzt ist (Auflösung, Skalierung, Lage). `None`: Es gibt ihn nicht mehr.
    pub fn current(before: &Monitor) -> Option<Monitor> {
        list().into_iter().find(|m| m.id == before.id || m.name == before.name)
    }

    /// Monitor unter einem globalen Punkt (sonst der primäre).
    pub fn at_point(x: i32, y: i32) -> Monitor {
        list().into_iter().find(|m| m.rect.contains(x, y)).unwrap_or_else(primary)
    }

    pub fn at_cursor() -> Monitor {
        let (x, y) = cursor_pos();
        at_point(x, y)
    }

    pub fn primary() -> Monitor {
        list().remove(0)
    }

    pub fn cursor_pos() -> (i32, i32) {
        (1440, 900)
    }
}

pub mod capture {
    use anyhow::Result;
    use knips_core::RgbaImage;

    use crate::types::{Frozen, IRect, Monitor, WindowInfo};

    /// Standbild aller angegebenen Monitore; eigene Fenster (mit `exclude_from_capture`) fehlen darin.
    pub fn freeze(monitors: &[Monitor]) -> Result<Vec<Frozen>> {
        Ok(monitors
            .iter()
            .map(|m| Frozen {
                monitor: m.clone(),
                image: crate::sample::sample_image(m.rect.width as u32, m.rect.height as u32, m.scale),
            })
            .collect())
    }

    /// Notizen zum letzten Standbild (`freeze`): Weg, Meldungen der Desktop Duplication, Helligkeit.
    pub fn freeze_notes() -> Vec<String> {
        Vec::new()
    }

    /// Selbsttest: neue Desktop-Duplication-Sitzung öffnen und die ersten `n` Meldungen beschreiben.
    pub fn probe_duplication(m: &Monitor, n: usize) -> Result<Vec<(String, RgbaImage)>> {
        let _ = (m, n);
        anyhow::bail!("nur unter Windows")
    }

    /// Sichtbare Fenster anderer Programme, von vorn nach hinten.
    pub fn windows() -> Vec<WindowInfo> {
        vec![WindowInfo {
            hwnd: 42,
            rect: IRect::new(840, 600, 1400, 840),
            title: "Fenster".into(),
            owner: "test.exe".into(),
        }]
    }

    /// Einzelnes Fenster freigestellt (auch verdeckte Teile), physische Pixel.
    pub fn window_image(w: &WindowInfo) -> Result<RgbaImage> {
        Ok(crate::sample::sample_image(w.rect.width as u32, w.rect.height as u32, 2.0))
    }

    /// Wiederholte Aufnahme eines festen Bereichs (Scroll-Screenshot): eine Sitzung, viele Bilder.
    pub struct RegionCapturer {
        rect: IRect,
    }

    impl RegionCapturer {
        /// `rect`: monitor-lokal, physische Pixel.
        pub fn new(monitor: &Monitor, rect: IRect) -> Result<Self> {
            let _ = monitor;
            Ok(Self { rect })
        }
        /// Aktuelles Bild des Bereichs (eigene Fenster ausgeschlossen, ohne Mauszeiger).
        pub fn grab(&mut self) -> Result<RgbaImage> {
            Ok(crate::sample::sample_image(self.rect.width as u32, self.rect.height as u32, 2.0))
        }
    }

    /// Fenster aus allen Aufnahmen ausschließen (`WDA_EXCLUDEFROMCAPTURE`) bzw. wieder zulassen. Vor
    /// Windows 10 2004 ohne Wirkung (siehe `exclusion_supported`). Ein verborgenes Fenster bleibt ausgeschlossen, bis es
    /// erscheint.
    pub fn exclude_from_capture(hwnd: isize, exclude: bool) {
        let _ = (hwnd, exclude);
    }

    /// Kann Windows eigene Fenster aus Aufnahmen herausnehmen? (ab Windows 10 2004)
    pub fn exclusion_supported() -> bool {
        true
    }

    /// Ist das Fenster gerade aus Aufnahmen ausgeschlossen (`WDA_EXCLUDEFROMCAPTURE`)?
    pub fn is_excluded(hwnd: isize) -> bool {
        let _ = hwnd;
        false
    }

    /// Würde eine Aufnahme (eigene, Teams, Discord, OBS …) das Fenster gerade zeigen? (Selbsttests)
    pub fn capturable(hwnd: isize) -> bool {
        let _ = hwnd;
        true
    }

    /// Eigene Fenster für ein Standbild aus dem Bild nehmen: ab Windows 10 2004 per `WDA_EXCLUDEFROMCAPTURE`
    /// (auf dem Bildschirm ändert sich nichts; alle), davor per `DWMWA_CLOAK` (nur sichtbare, dann warten, bis der
    /// Bildschirm ohne sie gezeichnet ist). Liefert die verhüllten für `reveal_after_capture`.
    pub fn conceal_for_capture(handles: &[isize]) -> Vec<isize> {
        let _ = handles;
        Vec::new()
    }

    /// Mit `conceal_for_capture` verhüllte Fenster wieder enthüllen (ohne sie zu aktivieren).
    pub fn reveal_after_capture(handles: &[isize]) {
        let _ = handles;
    }

    /// Eigenes Fenster fotografieren (Selbsttests). Darf nicht ausgeschlossen sein.
    pub fn own_window_image(hwnd: isize) -> Result<RgbaImage> {
        let _ = hwnd;
        anyhow::bail!("nur unter Windows")
    }
}

pub mod overlay {
    use anyhow::Result;
    use knips_core::RgbaImage;

    use crate::types::{Frozen, IRect, Monitor, WindowInfo};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Purpose {
        Screenshot,
        Recording,
        Text,
        Scroll,
    }

    #[derive(Clone, Debug)]
    pub enum Selection {
        /// Rechteck monitor-lokal, physische Pixel.
        Area { monitor: Monitor, rect: IRect },
        Window { window: WindowInfo, monitor: Monitor },
        FullScreen { monitor: Monitor },
        Cancelled,
    }

    /// Auswahl-Overlay über allen Monitoren mit Standbild. Kehrt sofort zurück; `on_done` kommt
    /// genau einmal aus dem Overlay-Thread. Ziehen = Bereich (Umschalt = Quadrat), Leertaste =
    /// Fenstermodus, Eingabe = ganzer Bildschirm, Esc/Rechtsklick = Abbruch. `guard`: So lange nach dem
    /// Erscheinen wirken Klick und Eingabe noch nicht (Overlay per Link, `CaptureSource::arm_delay`).
    pub fn present(
        frozen: Vec<Frozen>,
        windows: Vec<WindowInfo>,
        purpose: Purpose,
        window_mode: bool,
        guard: std::time::Duration,
        on_done: Box<dyn FnOnce(Selection) + Send>,
    ) -> Result<()> {
        let _ = (windows, purpose, window_mode, guard);
        let monitor = frozen.first().map(|f| f.monitor.clone()).ok_or_else(|| anyhow::anyhow!("kein Bildschirm"))?;
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(150));
            on_done(Selection::Area { monitor, rect: IRect::new(400, 300, 1200, 700) });
        });
        Ok(())
    }

    pub fn is_active() -> bool {
        false
    }

    /// Selbsttests: Overlay nicht aus Aufnahmen ausschließen.
    pub fn set_capturable_for_tests(on: bool) {
        let _ = on;
    }

    /// Bricht eine laufende Auswahl ab (`on_done(Cancelled)`).
    pub fn cancel() {}

    /// Overlay eines Monitors in ein Bild rendern (Selbsttest `selection`). `mouse` monitor-lokal.
    pub fn render_offscreen(
        frozen: &Frozen,
        windows: &[WindowInfo],
        purpose: Purpose,
        window_mode: bool,
        mouse: (i32, i32),
        selection: Option<IRect>,
    ) -> Result<RgbaImage> {
        let _ = (windows, purpose, window_mode, mouse, selection);
        Ok(frozen.image.clone())
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum FrameColor {
        /// Aufnahme-Rot (#E8523F) — Bildschirmaufnahme.
        Recording,
        /// Königsblau hell (#9AA6FF) — Scroll-Screenshot.
        Scroll,
    }

    /// Aufnahmerahmen in ein Bild rendern (Selbsttest `selection`): Fenster um einen Bereich von `area`
    /// Pixeln bei Skalierung `scale`, transparent bis auf den Rahmen. Die Attrappe liefert nur die leere Fläche.
    pub fn render_frame_offscreen(area: (i32, i32), scale: f64, color: FrameColor) -> Result<RgbaImage> {
        let _ = color;
        let o = (3.0 * scale).round().max(1.0) as u32;
        Ok(RgbaImage::new(area.0.max(1) as u32 + 2 * o, area.1.max(1) as u32 + 2 * o))
    }

    /// Gestrichelter Rahmen (2 px, Strich 6/Lücke 4) 3 px außerhalb des Bereichs. Klicks gehen
    /// hindurch, nicht in Aufnahmen. Schließt beim Drop.
    pub struct FrameWindow {
        _private: (),
    }

    impl FrameWindow {
        /// `rect`: aufgenommener Bereich, global, physische Pixel.
        pub fn show(rect: IRect, color: FrameColor) -> Result<FrameWindow> {
            let _ = (rect, color);
            Ok(FrameWindow { _private: () })
        }
    }
}

pub mod ocr {
    use anyhow::Result;
    use knips_core::model::TextLine;
    use knips_core::RgbaImage;

    /// Texterkennung (lokal). Bildschirmfotos werden als Ganzes auf ≤ 2048 px verkleinert; hohe oder
    /// breite Bilder in überlappenden Kacheln erkannt (nie stärker als auf die Hälfte verkleinert,
    /// `knips_core::ocrtiles`). Zeilen in Bildpixeln und Lesereihenfolge, `TextLine.text` = Wörter
    /// mit Leerzeichen.
    pub fn recognize(img: &RgbaImage) -> Result<Vec<TextLine>> {
        let _ = img;
        Ok(vec![])
    }

    pub fn available() -> bool {
        false
    }
}

pub mod clipboard {
    use std::path::PathBuf;
    use std::sync::Arc;

    use anyhow::Result;
    use knips_core::model::ImageFormat;
    use knips_core::RgbaImage;
    use parking_lot::Mutex;

    /// Was die Attrappe „enthält“ — nur im Speicher, damit Selbsttests den Ablauf prüfen können. Die echte
    /// Zwischenablage des Rechners fasst sie nie an.
    #[derive(Default)]
    struct Content {
        image: Option<(Arc<dyn ImageProvider>, Option<String>, bool)>,
        disabled: bool,
    }

    static CONTENT: Mutex<Content> = Mutex::new(Content { image: None, disabled: false });

    fn put(image: Option<(Arc<dyn ImageProvider>, Option<String>, bool)>) {
        let mut content = CONTENT.lock();
        if !content.disabled {
            content.image = image;
        }
    }

    /// Bild, das erst beim Einfügen geliefert wird (Rendern/Kodieren läuft im Hintergrund).
    /// Die Methoden dürfen blockieren, bis die Arbeit fertig ist.
    pub trait ImageProvider: Send + Sync {
        fn format(&self) -> ImageFormat;
        /// Kodierte Daten im Format `format()`.
        fn encoded(&self) -> Option<Vec<u8>>;
        fn image(&self) -> Option<Arc<RgbaImage>>;
        /// Pixel je Punkt: So groß ist das Bild gemeint (2 = Bildschirm mit 200 %).
        fn scale(&self) -> f64;
    }

    /// Sofort zurück; PNG, DIBV5 (und JFIF bei JPEG) werden erst bei Anfrage erzeugt (verzögertes Rendern,
    /// `WM_RENDERFORMAT`). Damit das Bild das Programmende überlebt, vorher `flush` aufrufen.
    pub fn set_image(provider: Arc<dyn ImageProvider>) -> Result<()> {
        put(Some((provider, None, false)));
        Ok(())
    }

    /// Bild einer Aufnahme (`item` = ihre Kennung): Solange es darin liegt, ersetzt `replace_image` es durch
    /// eine neuere Fassung. `private`: nicht im Zwischenablageverlauf (Win+V), nicht in der Cloud-
    /// Zwischenablage, von Verlaufsprogrammen übergangen — für das automatische Kopieren direkt nach der
    /// Aufnahme, das Bild ist dann noch unzensiert.
    pub fn set_item_image(item: &str, provider: Arc<dyn ImageProvider>, private: bool) -> Result<()> {
        put(Some((provider, Some(item.to_string()), private)));
        Ok(())
    }

    /// Liegt noch das Bild der Aufnahme `item` in der Zwischenablage, das Knips hineingelegt hat? Dann durch
    /// die neue Fassung ersetzen (der Ausschluss vom Verlauf bleibt, wie er war). `false`: Inzwischen liegt
    /// etwas anderes darin — das bleibt unberührt.
    pub fn replace_image(item: &str, provider: Arc<dyn ImageProvider>) -> Result<bool> {
        let mut content = CONTENT.lock();
        match content.image.as_mut().filter(|(_, tag, _)| tag.as_deref() == Some(item)) {
            Some(image) => {
                image.0 = provider;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// Angekündigte Bilder jetzt ausliefern (vor dem Beenden), höchstens 3 s.
    pub fn flush() {}

    /// Ist der aktuelle Inhalt vom Verlauf und der Cloud ausgeschlossen? (Selbsttest `clipboard`)
    pub fn is_private() -> bool {
        CONTENT.lock().image.as_ref().is_some_and(|(_, _, private)| *private)
    }

    pub fn set_text(text: &str) -> Result<()> {
        log::info!("Zwischenablage (Attrappe): {} Zeichen", text.len());
        put(None);
        Ok(())
    }

    /// Dateien zum Einfügen (CF_HDROP, „Kopieren“).
    pub fn set_files(paths: &[PathBuf]) -> Result<()> {
        let _ = paths;
        put(None);
        Ok(())
    }

    /// Bild aus der Zwischenablage: PNG, sonst DIB(V5), sonst erste Bilddatei aus CF_HDROP. Dazu die Pixel je
    /// Punkt, wenn sie bekannt sind: bei eigenen Bildern immer, bei fremden aus der Auflösung in den Daten
    /// (`knips_core::dpi`).
    pub fn get_image() -> Option<(RgbaImage, Option<f64>)> {
        let provider = CONTENT.lock().image.as_ref().map(|(p, _, _)| p.clone())?;
        provider.image().map(|image| (image.as_ref().clone(), Some(provider.scale())))
    }

    /// Selbsttests: Zwischenablage nie anfassen.
    pub fn set_disabled(disabled: bool) {
        CONTENT.lock().disabled = disabled;
    }
}

pub mod images {
    use std::path::Path;

    use anyhow::Result;
    use knips_core::RgbaImage;

    /// Bilddatei öffnen, aufrecht und in sRGB.
    pub fn load(path: &Path) -> Result<RgbaImage> {
        knips_core::imageops::load(path)
    }

    /// Bilddaten lesen: erst Windows, sonst die eigenen Leser (PNG, JPEG, GIF, BMP, WebP).
    pub fn decode(data: &[u8]) -> Result<RgbaImage> {
        knips_core::imageops::decode(data)
    }

    /// Selbsttest: ein TIFF, wie es andere Programme schreiben (die eigenen Leser können keins).
    pub fn encode_tiff(image: &RgbaImage) -> Result<Vec<u8>> {
        anyhow::bail!("TIFF ({}×{}) gibt es nur unter Windows", image.width(), image.height())
    }
}

pub mod hotkeys {
    use anyhow::Result;
    use knips_core::settings::KeyCombo;

    pub enum RecordResult {
        Combo(KeyCombo),
        /// Rücktaste ohne Strg/Alt/Win: Kürzel entfernen.
        Remove,
        /// Esc.
        Cancel,
        /// Keine echte Taste (Zeichen per Unicode-Eingabe, Eingabemethode, siehe `KeyCombo::is_valid`): die Aufnahme
        /// läuft weiter.
        Invalid(KeyCombo),
    }

    /// Startet den Kürzel-Thread. `on_fire(id)` kommt aus diesem Thread.
    pub fn start(on_fire: Box<dyn Fn(u32) + Send + Sync>) {
        let _ = on_fire;
    }

    /// Ersetzt alle Kürzel. `RegisterHotKey`, wo möglich; Win-Kombinationen, belegte Kürzel (außer Tasten zum
    /// Tippen) und Druck (solange Windows sie dem Bildschirmausschnitt gibt) über den Tastatur-Hook, der die
    /// Taste dann verschluckt. Liefert die IDs, die gar nicht funktionieren.
    pub fn apply(bindings: &[(u32, KeyCombo)]) -> Vec<u32> {
        let _ = bindings;
        vec![]
    }

    /// Nächste Tastenkombination aufnehmen (Einstellungen). Solange ruhen alle Kürzel; die Tasten
    /// werden verschluckt (auch Druck und Win-Kombinationen). Ungültige Kombination → Signalton und
    /// `RecordResult::Invalid`, weiter warten. `on_result` kommt aus einem eigenen Thread, nie aus dem Hook.
    pub fn record(on_result: Box<dyn Fn(RecordResult) + Send + Sync>) {
        std::thread::spawn(move || on_result(RecordResult::Cancel));
    }

    pub fn cancel_record() {}

    /// Wartet der Hook gerade auf die nächste Kombination?
    pub fn is_recording() -> bool {
        false
    }

    /// Bisherige Aufrufe des Tastatur-Hooks.
    pub fn hook_calls() -> u32 {
        0
    }

    /// Ist der Tastatur-Hook eingehängt?
    pub fn hook_installed() -> bool {
        false
    }

    /// Tastenkombination simulieren wie von der Tastatur (Selbsttest `hotkeys`).
    pub fn simulate(combo: KeyCombo) {
        let _ = combo;
    }

    /// Ein Zeichen per Unicode-Eingabe senden (Selbsttest `hotkeyrecord`).
    pub fn simulate_char(c: char) {
        let _ = c;
    }

    /// Selbsttest: `vk` als verschluckt markieren, zuletzt gemeldet vor `age_ms`.
    pub fn debug_mark_swallowed(vk: u32, age_ms: u32) {
        let _ = (vk, age_ms);
    }

    /// Selbsttest: Gilt `vk` gerade als verschluckt (gehalten)?
    pub fn debug_is_swallowed(vk: u32) -> bool {
        let _ = vk;
        false
    }

    /// Selbsttest: `combo` belegen wie ein anderes Programm, solange der Rückgabewert lebt.
    pub fn occupy(combo: KeyCombo) -> Option<Occupied> {
        let _ = combo;
        Some(Occupied)
    }

    /// Von `occupy` belegtes Kürzel; wird beim Fallenlassen wieder frei.
    pub struct Occupied;

    /// Name der Taste `vk` auf dem aktuellen Layout — die Attrappe tut so, als wäre es das deutsche.
    pub fn key_name(vk: u32) -> String {
        knips_core::settings::key_name(vk)
    }

    /// Zeichen, das `combo` als AltGr-Kombination tippt — die Attrappe kennt das deutsche Layout.
    pub fn altgr_char(combo: KeyCombo) -> Option<String> {
        use knips_core::settings::{MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN};
        if combo.mods & (MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_WIN) != (MOD_CONTROL | MOD_ALT) {
            return None;
        }
        let c = match combo.vk {
            0x51 => "@",
            0x45 => "€",
            0x4D => "µ",
            0x32 => "²",
            0x33 => "³",
            0x37 => "{",
            0x38 => "[",
            0x39 => "]",
            0x30 => "}",
            0xDB => "\\",
            0xBB => "~",
            0xE2 => "|",
            _ => return None,
        };
        Some(c.into())
    }

    /// Selbsttest: Tastennamen und AltGr-Zeichen auf dem Layout `klid` (Attrappe: immer deutsch).
    pub fn probe_layout(klid: &str, vks: &[u32], combos: &[KeyCombo]) -> Result<(Vec<String>, Vec<Option<String>>)> {
        let _ = klid;
        Ok((vks.iter().map(|vk| key_name(*vk)).collect(), combos.iter().map(|c| altgr_char(*c)).collect()))
    }

    /// „Druck-Taste zum Öffnen der Bildschirmausschnitterstellung verwenden“ (Windows 11).
    pub fn snipping_key_enabled() -> bool {
        false
    }

    /// Schreibt `HKCU\Control Panel\Keyboard\PrintScreenKeyForSnippingEnabled` und vermerkt eine
    /// Übernahme für das Deinstallationsprogramm (`HKCU\Software\Knips`).
    pub fn set_snipping_key(enabled: bool) -> Result<()> {
        let _ = enabled;
        Ok(())
    }

    /// Vermerk der Übernahme (Selbsttest `storage`): `None` = nicht übernommen, sonst der Wert von
    /// davor (`Some(None)`: es gab keinen).
    pub fn snipping_takeover_marker() -> Option<Option<u32>> {
        None
    }
}

pub mod shell {
    use std::path::Path;

    use anyhow::Result;

    /// Datei/Ordner mit der Standard-App öffnen.
    pub fn open_path(path: &Path) -> Result<()> {
        std::process::Command::new("open").arg(path).spawn()?;
        Ok(())
    }

    /// Ordner im Explorer öffnen — nur Ordner; Dateien und Programme werden nie gestartet.
    pub fn open_folder(path: &Path) -> Result<()> {
        if !path.is_dir() {
            anyhow::bail!("Kein Ordner: {}", path.display());
        }
        std::process::Command::new("open").arg(path).spawn()?;
        Ok(())
    }

    /// Im Explorer zeigen und markieren.
    pub fn reveal(path: &Path) -> Result<()> {
        std::process::Command::new("open").arg("-R").arg(path).spawn()?;
        Ok(())
    }

    /// Taskleiste im hellen Modus? Die Attrappe nimmt die dunkle (Standard unter Windows 10 und 11).
    pub fn taskbar_light() -> bool {
        false
    }

    /// Ist die Taskleiste da und antwortet? Auf dem Mac gibt es keine.
    pub fn taskbar_answers() -> bool {
        false
    }

    /// Meldet das Symbol noch einmal an, das an diesem verborgenen Fenster hängt.
    pub fn readd_tray_icon(window: isize) {
        let _ = window;
    }

    /// Liegt das Symbol fest in der Taskleiste oder hinter dem Pfeil? `None`: nicht festzustellen.
    pub fn tray_icon_pinned() -> Option<bool> {
        None
    }

    /// Landet `path` beim Löschen im Papierkorb? Nein auf Netzlaufwerken, Wechseldatenträgern,
    /// Laufwerken ohne Papierkorb und bei „Dateien sofort löschen“ — dann fragt die App vorher.
    pub fn can_trash(path: &Path) -> bool {
        let _ = path;
        true
    }

    /// In den Papierkorb. Würde Windows die Datei doch endgültig löschen, fragt es vorher selbst nach.
    pub fn trash(path: &Path) -> Result<()> {
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        Ok(())
    }

    pub fn open_url(url: &str) -> Result<()> {
        std::process::Command::new("open").arg(url).spawn()?;
        Ok(())
    }

    /// Fenster nach vorn holen (auch wenn Knips gerade nicht im Vordergrund ist).
    pub fn activate(hwnd: isize) {
        let _ = hwnd;
    }

    /// Aktuelles Vordergrundfenster (um den Fokus nach dem Overlay zurückzugeben).
    pub fn foreground() -> isize {
        0
    }

    pub fn beep() {}
}

pub mod sound {
    /// Auslöser-Geräusch (asynchron).
    pub fn play_shutter() {}

    /// Nur Selbsttests: Dauerton über das Standardgerät, `None` = aus. `false`: Windows gibt ihn nicht aus.
    pub fn play_tone(freq: Option<u32>) -> bool {
        let _ = freq;
        false
    }
}

pub mod sample {
    use knips_core::RgbaImage;

    /// Erfundener Stripe-Schlüssel im Testbild (zusammengesetzt, siehe `win/sample.rs`).
    pub const STRIPE_KEY: &str = concat!("sk_", "live_KnipsBeispiel42");

    /// Testbild wie `SelfTest.sampleImage`: helles App-Fenster mit Seitenleiste und Kundendaten
    /// (Name, E-Mail, Telefon, IBAN, Stripe-Key, Bestellnummer, Hinweis, Knopf) — mit echter
    /// Schrift, damit Texterkennung und Auto-Zensur etwas finden. `scale`: Pixel pro Punkt.
    pub fn sample_image(width: u32, height: u32, scale: f64) -> RgbaImage {
        let _ = scale;
        RgbaImage::from_fn(width.max(1), height.max(1), |x, y| {
            let sidebar = x < width / 5;
            let top = y < height / 14;
            if top {
                image::Rgba([210, 214, 222, 255])
            } else if sidebar {
                image::Rgba([46, 50, 62, 255])
            } else if y % 64 < 18 && x > width / 4 && x < width * 3 / 4 {
                image::Rgba([40, 40, 48, 255])
            } else {
                image::Rgba([235, 237, 242, 255])
            }
        })
    }
}

pub mod media {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;

    use anyhow::{bail, Result};
    use knips_core::model::VideoDocument;
    use knips_core::RgbaImage;

    use crate::types::{IRect, Monitor, SoundProblem, SoundSources};

    #[derive(Clone, Debug, PartialEq, serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct VideoInfo {
        pub duration: f64,
        pub width: u32,
        pub height: u32,
        pub fps: f64,
        pub hevc: bool,
        pub has_audio: bool,
    }

    /// Fehlermeldung, wenn Media Foundation fehlt (Windows N/KN ohne Media Feature Pack).
    pub const MISSING_HINT: &str = "Für Videos braucht Windows das „Media Feature Pack“. Diese Windows-Ausgabe (N/KN) enthält es nicht. \
Installieren unter Einstellungen → Apps → Optionale Features → Feature hinzufügen → „Media Feature Pack“, danach neu starten. \
Screenshots funktionieren auch ohne.";

    /// Media Foundation vorhanden? Ohne sind Aufnahme, Video-Editor und Video-/GIF-Export gesperrt.
    /// In der Attrappe mit `KNIPS_TEST_NO_MEDIA` abschaltbar.
    pub fn available() -> bool {
        std::env::var_os("KNIPS_TEST_NO_MEDIA").is_none()
    }

    pub fn probe(path: &Path) -> Result<VideoInfo> {
        let _ = path;
        bail!("Video nur unter Windows")
    }

    pub fn hevc_encoder_available() -> bool {
        false
    }

    /// HEVC nutzbar: Encoder vorhanden **und** das Ergebnis lässt sich wieder lesen.
    pub fn hevc_available() -> bool {
        false
    }

    /// Überstehen Aufnahmen auf diesem Rechner einen Absturz? Einmal pro Prozess und Codec geprüft.
    pub fn pieces_available(_hevc: bool) -> bool {
        false
    }

    /// Bilder aus einem Video lesen, optional verkleinert (längste Kante ≤ `max_size`).
    pub struct FrameReader {
        _private: (),
    }

    impl FrameReader {
        pub fn open(path: &Path, max_size: Option<u32>) -> Result<Self> {
            let _ = (path, max_size);
            bail!("Video nur unter Windows")
        }
        /// Bild, das zum Zeitpunkt `t` (Sekunden) zu sehen ist — genau, nicht das nächste Schlüsselbild.
        pub fn frame_at(&mut self, t: f64) -> Result<Option<RgbaImage>> {
            let _ = t;
            Ok(None)
        }
    }

    pub fn thumbnail(path: &Path, max_pixel: u32) -> Result<RgbaImage> {
        let _ = (path, max_pixel);
        bail!("Video nur unter Windows")
    }

    /// Die ganze Tonspur eines Videos (Selbsttests).
    pub struct DecodedSound {
        pub rate: u32,
        pub channels: u32,
        /// Wann der erste Wert im Video kommt (Werte je Kanal).
        pub start: i64,
        /// Verschränkt.
        pub pcm: Vec<i16>,
    }

    /// `None`: Das Video hat keine Tonspur.
    pub fn read_sound(path: &Path) -> Result<Option<DecodedSound>> {
        let _ = path;
        bail!("Video nur unter Windows")
    }

    /// Nur Selbsttests: Beim so vielten Bild scheitert der Hardware-Encoder (0 = nie).
    pub static TEST_ENCODER_FAILS_AT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    /// Nur Selbsttests: Zeit des ersten Bildes der letzten Aufnahme auf der Systemuhr (100 ns).
    pub static TEST_FIRST_FRAME: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

    /// Woher der Ton der nächsten Aufnahmen kommt (Selbsttests).
    pub mod test_sound {
        use anyhow::{bail, Result};

        #[derive(Clone, Copy, PartialEq, Debug)]
        pub enum Mode {
            /// Wie bei Nutzern.
            Devices,
            /// Erzeugte Töne, ohne Soundkarte.
            Tones,
            /// Computerton vom Ausgabegerät, wie unter Windows 10.
            OutputDevice,
        }
        pub fn set_mode(mode: Mode) {
            let _ = mode;
        }
        /// Spielt über das Standardgerät einen Dauerton und zu jeder vollen Sekunde einen Schlag, bis der Prozess endet.
        pub fn play(freq: f64, beat: f64) -> Result<()> {
            let _ = (freq, beat);
            bail!("Ton nur unter Windows")
        }
        /// Gibt es ein Gerät, das Ton ausgibt?
        pub fn has_output() -> bool {
            false
        }
        /// Was die erzeugten Quellen `t` Sekunden nach dem ersten Bild liefern.
        pub fn tone_at(microphone: bool, t: f64) -> f32 {
            let _ = (microphone, t);
            0.0
        }
    }

    pub struct RecordOptions {
        pub monitor: Monitor,
        /// Aufgenommener Bereich, monitor-lokal, physische Pixel.
        pub rect: IRect,
        /// Ausgabegröße (gerade Zahlen).
        pub width: u32,
        pub height: u32,
        pub fps: u32,
        pub show_cursor: bool,
        pub show_clicks: bool,
        pub microphone: bool,
        /// Computerton: was andere Programme abspielen.
        pub system_audio: bool,
        pub hevc: bool,
        pub path: PathBuf,
    }

    /// Bildschirmaufnahme (Windows.Graphics.Capture → Media Foundation, H.264/HEVC-MP4, Ton als eine AAC-Spur).
    pub struct Recorder {
        _private: (),
    }

    impl Recorder {
        /// `on_error` kommt, wenn die Aufnahme von selbst abbricht (Monitor weg, Encoder-Fehler).
        pub fn start(opts: RecordOptions, on_error: Box<dyn Fn(String) + Send + Sync>) -> Result<Recorder> {
            let _ = (opts, on_error);
            bail!("Bildschirmaufnahme nur unter Windows")
        }
        /// Beendet und schreibt die Datei fertig; liefert die Dauer in Sekunden.
        pub fn stop(self) -> Result<f64> {
            bail!("Bildschirmaufnahme nur unter Windows")
        }
        /// Verwirft die Aufnahme und löscht die Datei.
        pub fn cancel(self) {}
        /// Was gerade mit aufnimmt.
        pub fn sound_sources(&self) -> SoundSources {
            SoundSources::default()
        }
        /// Was am Ton fehlt (seit dem Start oder unterwegs ausgefallen). Die Aufnahme läuft weiter.
        pub fn sound_problems(&self) -> Vec<SoundProblem> {
            vec![]
        }
    }

    /// Zensiertes, gekürztes MP4 (H.264; HEVC-Quellen bleiben HEVC). Ton wird mitgenommen. `Some(Grund)`: geschrieben,
    /// aber ohne den Ton der Quelle.
    pub fn export_mp4(
        src: &Path,
        dst: &Path,
        doc: &VideoDocument,
        scale: f64,
        progress: &mut dyn FnMut(f64),
        cancel: &AtomicBool,
    ) -> Result<Option<String>> {
        let _ = (src, dst, doc, scale, progress, cancel);
        bail!("Video nur unter Windows")
    }

    /// GIF mit `fps` Bildern pro Sekunde, Breite ≤ `width`. Liefert die Bildgröße.
    pub fn export_gif(
        src: &Path,
        dst: &Path,
        doc: &VideoDocument,
        scale: f64,
        fps: u32,
        width: u32,
        progress: &mut dyn FnMut(f64),
        cancel: &AtomicBool,
    ) -> Result<(u32, u32)> {
        let _ = (src, dst, doc, scale, fps, width, progress, cancel);
        bail!("Video nur unter Windows")
    }

    /// Testvideo aus erzeugten Bildern schreiben (Selbsttests `track`, `video`).
    pub fn write_test_video(
        path: &Path,
        width: u32,
        height: u32,
        fps: u32,
        count: usize,
        hevc: bool,
        frame: &mut dyn FnMut(usize) -> RgbaImage,
    ) -> Result<()> {
        let _ = (path, width, height, fps, count, hevc, frame);
        bail!("Video nur unter Windows")
    }

    /// Eine Aufnahme, die nie fertig wurde (Absturz, Stromausfall), zu einem gewöhnlichen Video machen, soweit sie auf der Platte
    /// steht. Nach einem Fehler ist die Datei, wie sie war.
    pub fn settle(_path: &Path) -> Result<()> {
        Ok(())
    }

    /// Testvideo mit variabler Bildrate (wie eine Bildschirmaufnahme): Bild `i` ab `times[i]` Sekunden,
    /// das letzte bis `duration` (Selbsttest `video`).
    pub fn write_test_video_vfr(
        path: &Path,
        width: u32,
        height: u32,
        times: &[f64],
        duration: f64,
        frame: &mut dyn FnMut(usize) -> RgbaImage,
    ) -> Result<()> {
        let _ = (path, width, height, times, duration, frame);
        bail!("Video nur unter Windows")
    }
}

pub mod testinput {
    //! Simulierte Maus und Tastatur für Selbsttests (wie von der Hardware).

    pub fn move_to(x: i32, y: i32) {
        let _ = (x, y);
    }
    /// Linke Maustaste von `from` nach `to` ziehen (globale physische Pixel), in Schritten.
    pub fn drag(from: (i32, i32), to: (i32, i32), shift: bool) {
        let _ = (from, to, shift);
    }
    /// Ziehen wie von Hand in ein anderes Fenster: ein kleines Stück, bis es losgeht, dann hinüber und dort loslassen.
    pub fn drag_across(from: (i32, i32), to: (i32, i32)) {
        let _ = (from, to);
    }
    /// Schließt ein Fenster eines anderen Programms, wie über sein Kreuz.
    pub fn close_window(hwnd: isize) {
        let _ = hwnd;
    }
    pub fn click(x: i32, y: i32) {
        let _ = (x, y);
    }
    /// Taste (Virtual-Key) mit Modifier-Bits drücken und loslassen.
    pub fn key(vk: u32, mods: u32) {
        let _ = (vk, mods);
    }
    /// Taste nur drücken (`down`) oder nur loslassen. Mehrmals drücken ohne Loslassen = gehaltene Taste.
    pub fn hold(vk: u32, down: bool) {
        let _ = (vk, down);
    }
    /// Nimmt das Symbol dieses Fensters aus dem Infobereich, als hätte Windows es nie angenommen. `false`: Es gab keines.
    pub fn drop_tray_icon(window: isize) -> bool {
        let _ = window;
        false
    }

    /// Farben der Balken der Testfläche (`show_pattern`), von links nach rechts.
    pub const PATTERN_COLORS: [[u8; 3]; 8] = [
        [235, 235, 235],
        [235, 235, 16],
        [16, 235, 235],
        [16, 235, 16],
        [235, 16, 235],
        [235, 16, 16],
        [16, 16, 235],
        [128, 128, 128],
    ];

    /// Testfläche mit Farbbalken. Schließt beim Drop.
    pub struct Pattern {
        _private: (),
    }

    impl Pattern {
        pub fn hwnd(&self) -> isize {
            0
        }
    }

    /// Testfläche über `rect` (global, physische Pixel) zeigen, ohne den Fokus zu nehmen. Sie schwebt über allem und ist
    /// kein Fenster, das man auswählen könnte.
    pub fn show_pattern(rect: crate::types::IRect) -> anyhow::Result<Pattern> {
        let _ = rect;
        Ok(Pattern { _private: () })
    }
    /// Dieselbe Fläche als Fenster einer App: Der Fenstermodus bietet es an, solange es einem anderen Prozess gehört.
    pub fn show_pattern_window(rect: crate::types::IRect) -> anyhow::Result<Pattern> {
        let _ = rect;
        Ok(Pattern { _private: () })
    }
}

pub mod testdisplay {
    //! Bildschirme umstellen (nur Selbsttests unter Windows). `name` wie in `Monitor::name`.

    use anyhow::{bail, Result};

    /// Auflösungen, die der Bildschirm beherrscht, nach Fläche.
    pub fn resolutions(name: &str) -> Vec<(i32, i32)> {
        let _ = name;
        vec![]
    }
    /// Auflösung des Hauptbildschirms ändern, ohne sie zu merken (`restore` stellt die gespeicherte wieder her).
    pub fn set_resolution((w, h): (i32, i32)) -> Result<()> {
        bail!("Auflösung {w}×{h} gibt es nur unter Windows")
    }
    pub fn restore() {}
    /// Arbeitsfläche auf alle angeschlossenen Bildschirme erweitern.
    pub fn extend() -> Result<()> {
        Ok(())
    }
    /// Bildschirm an diese Stelle legen, in dieser Auflösung. Ein abgesteckter (`unplug`) ist damit wieder da.
    pub fn place(name: &str, rect: crate::types::IRect) -> Result<()> {
        bail!("Bildschirm {name} an {rect:?} gibt es nur unter Windows")
    }
    /// Bildschirm aus der Arbeitsfläche nehmen: Für Programme ist er dann weg wie ohne Kabel.
    pub fn unplug(name: &str) -> Result<()> {
        bail!("Bildschirm {name} abstecken geht nur unter Windows")
    }
    /// Helligkeit gewöhnlicher Inhalte bei eingeschaltetem HDR (1,0 = 80 cd/m²). `None`: HDR ist aus.
    pub fn hdr(name: &str) -> Option<f32> {
        let _ = name;
        None
    }
    /// HDR ein- oder ausschalten.
    pub fn set_hdr(name: &str, on: bool) -> Result<()> {
        bail!("HDR {on} auf {name} gibt es nur unter Windows")
    }
    /// Helligkeit gewöhnlicher Inhalte bei eingeschaltetem HDR in cd/m² (80 bis 480).
    pub fn set_white(name: &str, nits: f32) -> Result<()> {
        bail!("{nits} cd/m² auf {name} gibt es nur unter Windows")
    }
    /// Standbild, wie es ohne Rücksicht auf HDR aussähe.
    pub fn still_in_8_bit(monitor: &crate::types::Monitor) -> Result<knips_core::RgbaImage> {
        bail!("Standbild von {} gibt es nur unter Windows", monitor.name)
    }
    /// Skalierungen in Prozent, die der Bildschirm bei seiner Auflösung zulässt.
    pub fn scales(name: &str) -> Result<Vec<u32>> {
        let _ = name;
        Ok(vec![])
    }
    pub fn set_scale(name: &str, percent: u32) -> Result<()> {
        bail!("Skalierung {percent} % auf {name} gibt es nur unter Windows")
    }
    pub fn set_text_scale(percent: u32) -> Result<()> {
        bail!("Textgröße {percent} % gibt es nur unter Windows")
    }
    pub fn set_contrast_theme(on: bool) -> Result<()> {
        bail!("Kontrastdesign ({on}) gibt es nur unter Windows")
    }
    pub fn animations() -> bool {
        true
    }
    pub fn set_animations(on: bool) -> Result<()> {
        bail!("Animationseffekte ({on}) gibt es nur unter Windows")
    }
}

pub mod testusage {
    //! Was Knips gerade belegt (nur Selbsttest `soak` unter Windows).

    pub fn now() -> crate::types::Usage {
        crate::types::Usage::default()
    }

    /// Rechenzeit von Knips und seinen WebView2-Prozessen bis jetzt.
    pub fn busy() -> std::time::Duration {
        std::time::Duration::ZERO
    }
}

pub mod session {
    //! Abmelden, Neustart und Herunterfahren; Änderungen an den Bildschirmen und an der Textgröße.

    /// Ruft `on_change` auf, wenn sich Bildschirme, Auflösung, Skalierung, der Arbeitsbereich (Taskleiste) oder die Textgröße
    /// geändert haben, einmal je Umbau. Braucht das Fenster von `watch_end`; die Funktion läuft in dessen Thread und darf
    /// ihn nicht aufhalten.
    pub fn watch_screens(on_change: impl Fn() + Send + Sync + 'static) {
        let _ = on_change;
    }

    /// Ruft `on_end` auf, wenn Windows die Sitzung beenden will (eigener Thread). Die Funktion speichert, was offen ist,
    /// und darf dafür höchstens etwa 4 s brauchen. `Some(Grund)` hält das Herunterfahren auf.
    pub fn watch_end(on_end: impl Fn() -> Option<String> + Send + 'static) {
        let _ = on_end;
    }

    /// Selbsttest: dieselbe Frage stellen wie Windows und die Antwort lesen.
    pub mod test {
        use anyhow::{bail, Result};

        /// „Darf die Sitzung enden?“ — Antwort und Dauer.
        pub fn query() -> Result<(bool, std::time::Duration)> {
            bail!("nur unter Windows")
        }

        /// Grund, den Windows gerade anzeigen würde.
        pub fn reason() -> Option<String> {
            None
        }
    }
}

pub mod autostart {
    //! Start mit Windows. Maßgeblich ist, was bei Windows eingestellt ist.
    use std::path::Path;

    use anyhow::Result;

    use crate::types::Autostart;

    /// Eintrag, mit dem ein Programm mit Windows startet.
    pub struct Entry;

    impl Entry {
        pub fn new(name: &str, exe: &Path) -> Self {
            let _ = (name, exe);
            Self
        }

        /// Was bei Windows eingestellt ist.
        pub fn state(&self) -> Autostart {
            Autostart::Missing
        }

        /// Trägt das Programm für diesen Benutzer ein. Ist der Autostart bei Windows abgeschaltet, bleibt er aus.
        pub fn add(&self) -> Result<()> {
            Ok(())
        }

        /// Einschalten, auch wenn er bei Windows abgeschaltet ist.
        pub fn enable(&self) -> Result<()> {
            Ok(())
        }

        /// Austragen, samt dem Eintrag für alle Benutzer.
        pub fn remove(&self) -> Result<()> {
            Ok(())
        }

        /// Bringt einen Eintrag früherer Fassungen in Ordnung: Pfad in Anführungszeichen, nur für diesen Benutzer.
        /// Ein- oder ausgeschaltet bleibt er, wie er war.
        pub fn repair(&self) -> Result<()> {
            Ok(())
        }
    }
}

pub mod system {
    //! Angaben für die Nutzungsstatistik, wer Knips gestartet hat, freier Speicherplatz, gedrückte Maustasten, eingestellte
    //! Textgröße.

    /// Textgröße aus den Einstellungen von Windows (Barrierefreiheit), 1,0 bis 2,25.
    pub fn text_scale() -> f64 {
        1.0
    }

    /// Hält jemand gerade eine Maustaste gedrückt?
    pub fn mouse_down() -> bool {
        false
    }

    /// Freier Speicherplatz (für diesen Benutzer) auf dem Laufwerk von `folder`, in Bytes.
    pub fn free_space(folder: &std::path::Path) -> Option<u64> {
        let _ = folder;
        None
    }

    /// Windows-Version wie „10.0.26100“ (Haupt.Neben.Build).
    pub fn os_version() -> String {
        "0.0.0".into()
    }

    /// Anzeigesprache des Benutzers, z. B. „de-DE“.
    pub fn ui_language() -> String {
        ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
            .unwrap_or_else(|| "de-DE".into())
    }

    /// Programm, das den gerade laufenden zweiten Start von Knips ausgelöst hat (knips://-Link), als Satzanfang.
    /// Nur Information — wie sich ein Programm nennt, ist seine Sache.
    pub fn second_start_sender() -> Option<String> {
        None
    }

    /// Programm, das diesen Knips-Prozess gestartet hat (erster Start mit einem knips://-Link).
    pub fn own_sender() -> Option<String> {
        None
    }
}
