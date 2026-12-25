//! knips://-Befehle (`LinkCommands.swift`) und die Regeln für Adressen, die Knips nach außen öffnet.
//!
//! Jede App und jede Webseite kann einen knips://-Link öffnen. Was ohne weitere Nutzeraktion sofort
//! aufnimmt — ganzer Bildschirm, letzter Bereich, Start eines Videos — fragt deshalb immer erst nach.
//! Befehle, die nur Oberfläche öffnen (Auswahl-Overlay, Anpinnen, Menü, Verlauf, Einstellungen), und das
//! Stoppen einer laufenden Aufnahme laufen direkt; das Overlay nimmt ⏎ und Klicks dann erst nach der
//! Schutzzeit an. Was über einen Link aufgenommen wurde (`CaptureSource::Link`), kommt nie von selbst in die
//! Zwischenablage, per Link erfasster Text erst nach der Rückfrage „Text kopieren?“. Kürzel, Menü und
//! Taskleisten-Symbol kommen hier nie vorbei.
//!
//! Abschalten lässt sich die Rückfrage bewusst nicht: Eine Einstellung läge in `settings.json`, die jedes
//! Programm umschreiben kann (bis 1.0.2 `linkCaptureWithoutConfirm`; der Schlüssel zählt nicht mehr und
//! verschwindet beim nächsten Speichern).
//!
//! `LinkGate` ist nur die Entscheidungslogik (ohne Fenster, ohne Uhr): höchstens eine Rückfrage zur
//! Zeit, bestätigen erst `ARM_DELAY` nachdem die Rückfrage sichtbar ist (`shown`).

use std::time::{Duration, Instant};

use crate::settings::HotkeyAction;

/// „Aufnehmen“ bzw. „Kopieren“ wirkt erst nach dieser Schutzzeit, gemessen ab dem Moment, in dem die
/// Rückfrage sichtbar ist: ein Klick oder ⏎, der gerade für eine andere App gedacht war, als das Fenster
/// aufging, bestätigt nichts. Dieselbe Zeit gilt für das Auswahl-Overlay, wenn ein Link es geöffnet hat.
pub const ARM_DELAY: Duration = Duration::from_millis(600);

/// Wer eine Aufnahme ausgelöst hat.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum CaptureSource {
    /// Kürzel, Menü, Taskleisten-Symbol, Karte.
    #[default]
    User,
    /// knips://-Link von außen — auch nach der Rückfrage.
    Link,
}

impl CaptureSource {
    /// Schutzzeit, bevor das Auswahl-Overlay ⏎ und Klicks annimmt.
    pub fn arm_delay(self) -> Duration {
        match self {
            CaptureSource::User => Duration::ZERO,
            CaptureSource::Link => ARM_DELAY,
        }
    }
}

/// Befehle, die ohne Rückfrage sofort aufnehmen würden.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Immediate {
    Fullscreen,
    Last,
    Record,
}

impl Immediate {
    pub const ALL: [Immediate; 3] = [Immediate::Fullscreen, Immediate::Last, Immediate::Record];

    /// Name im Link (`knips://<name>`) und in der Route des Rückfrage-Fensters.
    pub fn name(self) -> &'static str {
        match self {
            Immediate::Fullscreen => "fullscreen",
            Immediate::Last => "last",
            Immediate::Record => "record",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.name() == name)
    }

    pub fn action(self) -> HotkeyAction {
        match self {
            Immediate::Fullscreen => HotkeyAction::CaptureFullscreen,
            Immediate::Last => HotkeyAction::CaptureLastArea,
            Immediate::Record => HotkeyAction::ToggleRecording,
        }
    }
}

/// Wonach Knips bei einem Link fragt.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Prompt {
    /// „Aufnahme per Link?“
    Capture(Immediate),
    /// „Text kopieren?“ — per Link erfasster Text, bevor er in die Zwischenablage kommt.
    Text,
}

impl Prompt {
    /// Name in der Route des Rückfrage-Fensters (`#/link-confirm/<name>`).
    pub fn name(self) -> &'static str {
        match self {
            Prompt::Capture(kind) => kind.name(),
            Prompt::Text => "text",
        }
    }
}

/// Ein knips://-Befehl.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LinkCommand {
    /// Öffnet nur Oberfläche (Auswahl-Overlay, Anpinnen) — läuft direkt.
    Direct(HotkeyAction),
    /// Nimmt sofort auf — fragt bei Links von außen erst nach.
    Immediate(Immediate),
    Settings,
    Menu,
    History,
}

impl LinkCommand {
    /// `knips://area`, `knips://record/`, `knips://text?x=1` → Befehl; unbekannt → `None`.
    pub fn parse(url: &str) -> Option<Self> {
        let command = url.trim_start_matches("knips://").trim_matches('/').split(['/', '?', '#']).next().unwrap_or("");
        Some(match command {
            "area" => LinkCommand::Direct(HotkeyAction::CaptureArea),
            "window" => LinkCommand::Direct(HotkeyAction::CaptureWindow),
            "text" => LinkCommand::Direct(HotkeyAction::CaptureText),
            "scroll" => LinkCommand::Direct(HotkeyAction::CaptureScrolling),
            "pin" => LinkCommand::Direct(HotkeyAction::PinClipboard),
            "settings" => LinkCommand::Settings,
            "menu" => LinkCommand::Menu,
            "history" => LinkCommand::History,
            other => LinkCommand::Immediate(Immediate::from_name(other)?),
        })
    }
}

/// Was mit einer Anfrage geschieht.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Request {
    /// Direkt ausführen (eigener Weg oder Stoppen einer laufenden Aufnahme).
    Perform(HotkeyAction),
    /// Rückfrage `id` öffnen.
    Ask { id: u32, prompt: Prompt },
    /// Verworfen: Rückfrage `open` ist noch offen. Sie bleibt, wie sie ist — ein weiterer Link holt sie
    /// nicht nach vorn (sonst bekäme sie bei jedem Link den Fokus, mitten ins Tippen hinein).
    Dropped { open: u32, open_prompt: Prompt },
}

/// Antwort aus der Rückfrage.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Decision {
    /// Keine offene Rückfrage mit dieser Kennung (schon beantwortet oder geschlossen).
    Stale,
    /// Bestätigt, bevor die Rückfrage sichtbar war oder vor Ablauf der Schutzzeit danach — nichts
    /// passiert, die Rückfrage bleibt offen.
    NotArmed,
    Cancelled(Prompt),
    Approved(Prompt),
}

#[derive(Clone, Copy, Debug)]
struct Pending {
    id: u32,
    prompt: Prompt,
    /// Seit wann die Rückfrage sichtbar ist (`None`: noch nicht gemeldet).
    shown: Option<Instant>,
}

#[derive(Default, Debug)]
pub struct LinkGate {
    pending: Option<Pending>,
    next_id: u32,
}

impl LinkGate {
    /// `source`: `Link` = über einen knips://-Link von außen (nur eigene Wege übergeben `User`).
    pub fn request(&mut self, kind: Immediate, source: CaptureSource, recording_busy: bool) -> Request {
        // Stoppen nimmt nichts Neues auf — ohne Rückfrage.
        if kind == Immediate::Record && recording_busy {
            return Request::Perform(HotkeyAction::ToggleRecording);
        }
        if source == CaptureSource::User {
            return Request::Perform(kind.action());
        }
        self.ask(Prompt::Capture(kind))
    }

    /// Rückfrage öffnen — höchstens eine zur Zeit, gleich welcher Art (nie `Perform`).
    pub fn ask(&mut self, prompt: Prompt) -> Request {
        if let Some(open) = self.pending {
            return Request::Dropped { open: open.id, open_prompt: open.prompt };
        }
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let id = self.next_id;
        self.pending = Some(Pending { id, prompt, shown: None });
        Request::Ask { id, prompt }
    }

    /// Rückfrage `id` ist jetzt sichtbar (Fenster gezeigt, Oberfläche bereit): Ab hier läuft die
    /// Schutzzeit. Gilt nur beim ersten Mal; `false`, wenn es keine offene Rückfrage `id` gibt.
    pub fn shown(&mut self, id: u32, now: Instant) -> bool {
        match self.pending.as_mut().filter(|p| p.id == id) {
            Some(open) => {
                open.shown.get_or_insert(now);
                true
            }
            None => false,
        }
    }

    /// „Aufnehmen“/„Kopieren“ (`approved`) oder „Abbrechen“/Esc aus der Rückfrage `id`. Bestätigen erst,
    /// wenn die Rückfrage seit mindestens `ARM_DELAY` sichtbar ist.
    pub fn decide(&mut self, id: u32, approved: bool, now: Instant) -> Decision {
        let Some(open) = self.pending.filter(|p| p.id == id) else { return Decision::Stale };
        let armed = open.shown.is_some_and(|shown| now.saturating_duration_since(shown) >= ARM_DELAY);
        if approved && !armed {
            return Decision::NotArmed;
        }
        self.pending = None;
        if approved {
            Decision::Approved(open.prompt)
        } else {
            Decision::Cancelled(open.prompt)
        }
    }

    /// Fenster der Rückfrage `id` wurde geschlossen = Abbrechen. Liefert, was verworfen wurde.
    pub fn closed(&mut self, id: u32) -> Option<Prompt> {
        let open = self.pending.filter(|p| p.id == id)?;
        self.pending = None;
        Some(open.prompt)
    }

    /// Offene Rückfrage (Kennung, Art).
    pub fn pending(&self) -> Option<(u32, Prompt)> {
        self.pending.map(|p| (p.id, p.prompt))
    }
}

/// Absender eines Links als Satzanfang für die Rückfrage: „Google Chrome“ aus der Beschreibung der Programmdatei,
/// sonst „Das Programm „tool.exe““. `None`: unbekannt — oder ein Vermittler von Windows, der selbst nichts will.
/// Nur Information: Jedes Programm kann sich nennen, wie es will. Steuerzeichen fallen deshalb weg, Überlanges wird
/// gekürzt — der Name soll den Satz nicht umbauen können.
pub fn describe_sender(exe: &str, description: Option<&str>) -> Option<String> {
    const BROKERS: [&str; 7] =
        ["svchost.exe", "runtimebroker.exe", "sihost.exe", "dllhost.exe", "applicationframehost.exe", "backgroundtaskhost.exe", "openwith.exe"];
    let clean = |s: &str| {
        let visible: String = s.chars().map(|c| if c.is_whitespace() { ' ' } else { c }).filter(|c| !c.is_control() && !is_format_char(*c)).collect();
        let text = visible.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
        if text.chars().count() > 48 {
            format!("{}…", text.chars().take(47).collect::<String>().trim_end())
        } else {
            text
        }
    };
    if exe.is_empty() || BROKERS.contains(&exe.to_ascii_lowercase().as_str()) {
        return None;
    }
    match description.map(clean).filter(|d| !d.is_empty()) {
        Some(name) => Some(format!("„{name}“")),
        None => Some(clean(exe)).filter(|e| !e.is_empty()).map(|e| format!("Das Programm „{e}“")),
    }
}

/// Unsichtbare Zeichen, die die Schreibrichtung umkehren oder Text verstecken.
fn is_format_char(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

/// Darf `open_url` diese Adresse öffnen? Nur die Projektseite (Quellcode, Datenschutz-Abschnitt),
/// der Statistik-Server und Seiten der Windows-Einstellungen (`ms-settings:…`). Alles andere würde
/// eine beliebige Oberfläche zum Starten beliebiger Programme/Protokolle machen.
pub fn allowed_external_url(url: &str) -> bool {
    const SITES: [&str; 2] = ["https://github.com/patrickbirkholz0000/knips", "https://knips.velno.ai"];
    if let Some(page) = url.strip_prefix("ms-settings:") {
        return !page.is_empty() && page.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control() || c == '\\') {
        return false;
    }
    SITES.iter().any(|site| match url.strip_prefix(site) {
        Some(rest) => rest.is_empty() || rest.starts_with(['/', '#', '?']),
        None => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn later(t: Instant, ms: u64) -> Instant {
        t + Duration::from_millis(ms)
    }

    #[test]
    fn parse_commands() {
        use LinkCommand::*;
        assert_eq!(LinkCommand::parse("knips://area"), Some(Direct(HotkeyAction::CaptureArea)));
        assert_eq!(LinkCommand::parse("knips://pin/"), Some(Direct(HotkeyAction::PinClipboard)));
        assert_eq!(LinkCommand::parse("knips://fullscreen"), Some(Immediate(super::Immediate::Fullscreen)));
        assert_eq!(LinkCommand::parse("knips://last?x=1"), Some(Immediate(super::Immediate::Last)));
        assert_eq!(LinkCommand::parse("knips://record/"), Some(Immediate(super::Immediate::Record)));
        assert_eq!(LinkCommand::parse("knips://menu"), Some(Menu));
        assert_eq!(LinkCommand::parse("knips://settings"), Some(Settings));
        assert_eq!(LinkCommand::parse("knips://history"), Some(History));
        assert_eq!(LinkCommand::parse("knips://debug-sample"), None);
        assert_eq!(LinkCommand::parse("knips://"), None);
        for kind in super::Immediate::ALL {
            assert_eq!(super::Immediate::from_name(kind.name()), Some(kind));
        }
    }

    const FULLSCREEN: Prompt = Prompt::Capture(Immediate::Fullscreen);
    const LAST: Prompt = Prompt::Capture(Immediate::Last);

    fn ask(gate: &mut LinkGate, kind: Immediate) -> u32 {
        match gate.request(kind, CaptureSource::Link, false) {
            Request::Ask { id, prompt } => {
                assert_eq!(prompt, Prompt::Capture(kind));
                id
            }
            other => panic!("keine Rückfrage: {other:?}"),
        }
    }

    #[test]
    fn asks_once_and_drops_further_links() {
        let mut gate = LinkGate::default();
        let t = Instant::now();
        let id = ask(&mut gate, Immediate::Fullscreen);
        assert_eq!(gate.request(Immediate::Last, CaptureSource::Link, false), Request::Dropped { open: id, open_prompt: FULLSCREEN });
        // Auch die Rückfrage „Text kopieren?“ wartet nicht dahinter.
        assert_eq!(gate.ask(Prompt::Text), Request::Dropped { open: id, open_prompt: FULLSCREEN });
        assert_eq!(gate.pending(), Some((id, FULLSCREEN)));
        // Abbrechen geht immer, auch bevor die Rückfrage sichtbar war.
        assert_eq!(gate.decide(id, false, t), Decision::Cancelled(FULLSCREEN));
        assert_eq!(gate.pending(), None);
        assert_eq!(gate.decide(id, true, later(t, 900)), Decision::Stale);
    }

    #[test]
    fn approve_only_after_arm_delay() {
        let mut gate = LinkGate::default();
        let t = Instant::now();
        let id = ask(&mut gate, Immediate::Last);
        assert!(gate.shown(id, t));
        assert_eq!(gate.decide(id, true, t), Decision::NotArmed);
        assert_eq!(gate.decide(id, true, later(t, 599)), Decision::NotArmed);
        assert_eq!(gate.pending(), Some((id, LAST)));
        assert_eq!(gate.decide(id + 1, true, later(t, 700)), Decision::Stale);
        assert_eq!(gate.decide(id, true, later(t, 600)), Decision::Approved(LAST));
        // neue Rückfrage, neue Kennung
        let id2 = ask(&mut gate, Immediate::Fullscreen);
        assert_ne!(id, id2);
        assert!(gate.shown(id2, t));
        assert_eq!(gate.decide(id2, true, later(t, 800)), Decision::Approved(FULLSCREEN));
    }

    #[test]
    fn arm_delay_counts_from_shown() {
        let mut gate = LinkGate::default();
        let t = Instant::now();
        let id = ask(&mut gate, Immediate::Fullscreen);
        // Noch nie sichtbar: Aufnehmen wirkt nie, egal wie lange die Anfrage her ist.
        assert_eq!(gate.decide(id, true, later(t, 10_000)), Decision::NotArmed);
        // Erst nach 5 s sichtbar (langsamer Start): Schutzzeit ab da, nicht ab der Anfrage.
        assert!(gate.shown(id, later(t, 5_000)));
        assert_eq!(gate.decide(id, true, later(t, 5_400)), Decision::NotArmed);
        // Eine zweite Meldung „sichtbar“ verschiebt nichts (und verkürzt nichts).
        assert!(gate.shown(id, later(t, 5_500)));
        assert_eq!(gate.decide(id, true, later(t, 5_600)), Decision::Approved(FULLSCREEN));
        // Meldungen für erledigte oder fremde Rückfragen zählen nicht.
        assert!(!gate.shown(id, later(t, 6_000)));
        let id2 = ask(&mut gate, Immediate::Last);
        assert!(!gate.shown(id2 + 1, t));
        assert_eq!(gate.decide(id2, true, later(t, 9_000)), Decision::NotArmed);
    }

    #[test]
    fn close_cancels() {
        let mut gate = LinkGate::default();
        let id = ask(&mut gate, Immediate::Record);
        assert_eq!(gate.closed(id + 7), None);
        assert_eq!(gate.closed(id), Some(Prompt::Capture(Immediate::Record)));
        assert_eq!(gate.closed(id), None);
        ask(&mut gate, Immediate::Record);
    }

    #[test]
    fn text_prompt_has_the_same_rules() {
        let mut gate = LinkGate::default();
        let t = Instant::now();
        let Request::Ask { id, prompt: Prompt::Text } = gate.ask(Prompt::Text) else { panic!("keine Rückfrage") };
        // Solange sie offen ist, verfallen Aufnahme-Links.
        assert_eq!(gate.request(Immediate::Fullscreen, CaptureSource::Link, false), Request::Dropped { open: id, open_prompt: Prompt::Text });
        assert!(gate.shown(id, t));
        assert_eq!(gate.decide(id, true, later(t, 300)), Decision::NotArmed);
        assert_eq!(gate.decide(id, true, later(t, 700)), Decision::Approved(Prompt::Text));
        assert_eq!(gate.pending(), None);
    }

    #[test]
    fn direct_paths() {
        let mut gate = LinkGate::default();
        // Stoppen einer laufenden Aufnahme: immer direkt
        assert_eq!(gate.request(Immediate::Record, CaptureSource::Link, true), Request::Perform(HotkeyAction::ToggleRecording));
        // eigener Weg (kein Link von außen)
        for kind in Immediate::ALL {
            assert_eq!(gate.request(kind, CaptureSource::User, false), Request::Perform(kind.action()));
        }
        assert_eq!(gate.pending(), None);
    }

    #[test]
    fn overlay_guard_only_for_links() {
        assert_eq!(CaptureSource::default(), CaptureSource::User);
        assert_eq!(CaptureSource::User.arm_delay(), Duration::ZERO);
        assert_eq!(CaptureSource::Link.arm_delay(), ARM_DELAY);
    }

    #[test]
    fn senders() {
        assert_eq!(describe_sender("chrome.exe", Some("Google Chrome")).as_deref(), Some("„Google Chrome“"));
        assert_eq!(describe_sender("tool.exe", None).as_deref(), Some("Das Programm „tool.exe“"));
        assert_eq!(describe_sender("tool.exe", Some("  ")).as_deref(), Some("Das Programm „tool.exe“"));
        // Vermittler von Windows (Apps aus dem Store starten Links über sie) sagen nichts über den Absender.
        assert_eq!(describe_sender("RuntimeBroker.exe", Some("Runtime Broker")), None);
        assert_eq!(describe_sender("svchost.exe", Some("Hostprozess für Windows-Dienste")), None);
        assert_eq!(describe_sender("", None), None);
        // Zeilenumbrüche, umgekehrte Schreibrichtung und Überlänge bringen den Satz nicht durcheinander.
        assert_eq!(describe_sender("x.exe", Some("Knips\r\n  selbst\u{202E}")).as_deref(), Some("„Knips selbst“"));
        let long = describe_sender("x.exe", Some(&"Sehr langer Name ".repeat(10))).unwrap();
        assert!(long.chars().count() <= 50 && long.ends_with("…“"), "{long}");
    }

    #[test]
    fn external_urls() {
        for ok in [
            "https://github.com/patrickbirkholz0000/knips",
            "https://github.com/patrickbirkholz0000/knips#datenschutz",
            "https://github.com/patrickbirkholz0000/knips/releases",
            "https://knips.velno.ai",
            "https://knips.velno.ai/v1/health",
            "ms-settings:privacy-microphone",
            "ms-settings:easeofaccess-keyboard",
        ] {
            assert!(allowed_external_url(ok), "{ok}");
        }
        for bad in [
            "",
            "https://github.com/patrickbirkholz0000/knips.evil.example",
            "https://github.com/patrickbirkholz0000/knipsx",
            "https://github.com/patrickbirkholz0000/knips\\..\\x",
            "https://knips.velno.ai.evil.example",
            "https://knips.velno.ai@evil.example",
            "http://knips.velno.ai",
            "https://example.com",
            "file:///C:/Windows/System32/calc.exe",
            "C:\\Windows\\System32\\calc.exe",
            "ms-settings:",
            "ms-settings:privacy microphone",
            "ms-settings:x&calc",
            "ms-settings-other:abc",
            "javascript:alert(1)",
        ] {
            assert!(!allowed_external_url(bad), "{bad}");
        }
    }
}
