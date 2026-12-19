//! pd-midi: controller MIDI per PulseDeck.
//!
//! Il flusso è: byte MIDI grezzi -> [`parse`] -> [`MidiMessage`] -> [`translate`]
//! (usando una [`Mapping`]) -> [`MidiEvent`] da inviare all'engine.
//! [`Learn`] serve a costruire la mappatura: l'utente "arma" un'azione a schermo,
//! muove un controllo fisico e il primo messaggio utile crea il binding.
//! [`MidiInput`] riceve i byte dalla porta (thread di midir) e li inoltra su un canale.

use crossbeam_channel::Receiver;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum MidiError {
    #[error("errore di I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("file di mappatura non valido: {0}")]
    TomlParse(#[from] toml::de::Error),
    #[error("impossibile scrivere la mappatura: {0}")]
    TomlWrite(#[from] toml::ser::Error),
    #[error("MIDI non inizializzato: {0}")]
    Init(String),
    #[error("porta MIDI non trovata: {0}")]
    PortNotFound(String),
    #[error("connessione alla porta MIDI fallita: {0}")]
    Connect(String),
}

// ------------------------------------------------------------------ messaggi

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MsgKind {
    Note,
    Cc,
    PitchBend,
}

/// Identifica un controllo fisico del controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MidiKey {
    /// 0..15
    pub channel: u8,
    pub kind: MsgKind,
    /// numero di nota / CC; 0 per PitchBend
    pub number: u8,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MidiMessage {
    pub key: MidiKey,
    /// 0..127; pitch bend 0..16383
    pub value: u16,
    /// true solo per NoteOn con velocity > 0
    pub note_on: bool,
}

/// Decodifica un messaggio MIDI. Ignora (None) SysEx, clock, program change,
/// messaggi troncati o con byte dati non validi.
///
/// NoteOn con velocity 0 equivale a NoteOff (convenzione MIDI "running" molto diffusa).
pub fn parse(bytes: &[u8]) -> Option<MidiMessage> {
    let (&status, data) = bytes.split_first()?;
    if !(0x80..0xF0).contains(&status) {
        return None; // dati senza status, oppure messaggi di sistema (SysEx, clock...)
    }
    let channel = status & 0x0F;
    let (&d1, &d2) = (data.first()?, data.get(1)?);
    if d1 >= 0x80 || d2 >= 0x80 {
        return None;
    }
    let mk = |kind, number, value: u16, note_on| MidiMessage {
        key: MidiKey { channel, kind, number },
        value,
        note_on,
    };
    match status & 0xF0 {
        0x80 => Some(mk(MsgKind::Note, d1, d2 as u16, false)),
        0x90 => Some(mk(MsgKind::Note, d1, d2 as u16, d2 > 0)),
        0xB0 => Some(mk(MsgKind::Cc, d1, d2 as u16, false)),
        // Pitch bend: 14 bit, LSB prima e MSB dopo.
        0xE0 => Some(mk(MsgKind::PitchBend, 0, d1 as u16 | ((d2 as u16) << 7), false)),
        _ => None,
    }
}

// ------------------------------------------------------------------ mappatura

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ControlKind {
    Button,
    /// valore assoluto 0..127
    Knob,
    /// relativo: 1..63 = +, 65..127 = - (complemento a due a 7 bit)
    Encoder,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Binding {
    pub key: MidiKey,
    pub action: String,
    pub kind: ControlKind,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Mapping {
    pub name: String,
    #[serde(default)]
    pub bindings: Vec<Binding>,
}

impl Mapping {
    pub fn load(path: &Path) -> Result<Mapping, MidiError> {
        let text = std::fs::read_to_string(path)?;
        Ok(toml::from_str(&text)?)
    }

    /// Scrive un TOML leggibile, creando le cartelle mancanti.
    pub fn save(&self, path: &Path) -> Result<(), MidiError> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, toml::to_string_pretty(self)?)?;
        Ok(())
    }

    pub fn find(&self, key: &MidiKey) -> Option<&Binding> {
        self.bindings.iter().find(|b| &b.key == key)
    }

    /// Aggiunge un binding togliendo prima quelli con la stessa key o la stessa
    /// azione: un controllo fisico fa una cosa sola e un'azione ha un solo controllo.
    pub fn bind(&mut self, key: MidiKey, action: &str, kind: ControlKind) {
        self.bindings.retain(|b| b.key != key && b.action != action);
        self.bindings.push(Binding { key, action: action.to_string(), kind });
    }

    pub fn unbind_action(&mut self, action: &str) {
        self.bindings.retain(|b| b.action != action);
    }
}

/// `dirs::config_dir()/PulseDeck/midi`
pub fn mappings_dir() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("PulseDeck").join("midi")
}

// ------------------------------------------------------------------ traduzione

#[derive(Debug, Clone, PartialEq)]
pub enum MidiEvent {
    Button { action: String, pressed: bool },
    /// 0..1
    Value { action: String, value: f32 },
    /// passi relativi, con segno
    Delta { action: String, delta: f32 },
}

/// Traduce un messaggio nell'evento dell'azione associata (None se non mappato).
pub fn translate(msg: &MidiMessage, mapping: &Mapping) -> Option<MidiEvent> {
    let b = mapping.find(&msg.key)?;
    let action = b.action.clone();
    match b.kind {
        ControlKind::Button => {
            let pressed = match msg.key.kind {
                MsgKind::Note => msg.note_on,
                MsgKind::Cc => msg.value >= 64,
                MsgKind::PitchBend => msg.value >= 8192,
            };
            Some(MidiEvent::Button { action, pressed })
        }
        ControlKind::Knob => {
            let max = if msg.key.kind == MsgKind::PitchBend { 16383.0 } else { 127.0 };
            Some(MidiEvent::Value { action, value: (msg.value as f32 / max).clamp(0.0, 1.0) })
        }
        ControlKind::Encoder => {
            // Complemento a due a 7 bit: 1..63 = +1..+63; 65..127 = -63..-1.
            let delta = match msg.value {
                v @ 1..=63 => v as f32,
                v @ 65..=127 => v as f32 - 128.0,
                _ => return None, // 0 e 64 = nessun movimento
            };
            Some(MidiEvent::Delta { action, delta })
        }
    }
}

// ------------------------------------------------------------------ MIDI learn

/// MIDI learn. Regola di riconoscimento del tipo di controllo:
/// - Note (NoteOn) -> `Button`; i NoteOff sono ignorati.
/// - Armato come `Button` o `Encoder`: il primo CC/PitchBend crea subito quel tipo.
/// - Armato come `Knob` (caso ambiguo): un CC con valore diverso da 1, 63, 65, 127
///   crea subito un `Knob`. Un valore "da encoder" (1/63/65/127) viene memorizzato e
///   il binding nasce al messaggio seguente: se arriva di nuovo lo stesso controllo
///   con lo stesso valore (due messaggi uguali consecutivi, tipico di un encoder
///   relativo) -> `Encoder`; se il valore cambia (un potenziometro vero in movimento)
///   -> `Knob`. Un messaggio di un altro controllo ricomincia da capo.
#[derive(Debug, Default)]
pub struct Learn {
    armed: Option<(String, ControlKind)>,
    pending: Option<(MidiKey, u16)>,
}

impl Learn {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn arm(&mut self, action: &str, kind: ControlKind) {
        self.armed = Some((action.to_string(), kind));
        self.pending = None;
    }

    pub fn disarm(&mut self) {
        self.armed = None;
        self.pending = None;
    }

    pub fn armed(&self) -> Option<&str> {
        self.armed.as_ref().map(|(a, _)| a.as_str())
    }

    /// true = binding creato (e learn disarmato).
    pub fn feed(&mut self, msg: &MidiMessage, mapping: &mut Mapping) -> bool {
        let Some((action, suggested)) = self.armed.clone() else {
            return false;
        };
        let kind = match msg.key.kind {
            MsgKind::Note => {
                if !msg.note_on {
                    return false;
                }
                ControlKind::Button
            }
            _ => match suggested {
                ControlKind::Button | ControlKind::Encoder => suggested,
                ControlKind::Knob => {
                    let encoder_like =
                        msg.key.kind == MsgKind::Cc && matches!(msg.value, 1 | 63 | 65 | 127);
                    if !encoder_like {
                        ControlKind::Knob
                    } else if self.pending == Some((msg.key, msg.value)) {
                        ControlKind::Encoder
                    } else if self.pending.is_some_and(|(k, _)| k == msg.key) {
                        ControlKind::Knob // stesso controllo ma valore diverso: è un pot
                    } else {
                        self.pending = Some((msg.key, msg.value));
                        return false; // serve un secondo messaggio per decidere
                    }
                }
            },
        };
        mapping.bind(msg.key, &action, kind);
        self.disarm();
        true
    }
}

// ------------------------------------------------------------------ ingresso MIDI

/// Connessione a una porta d'ingresso: drop = disconnessione.
pub struct MidiInput {
    _conn: midir::MidiInputConnection<()>,
    name: String,
}

impl MidiInput {
    /// Nomi delle porte d'ingresso disponibili (vuoto se MIDI non disponibile).
    pub fn list_ports() -> Vec<String> {
        let Ok(input) = midir::MidiInput::new("PulseDeck list") else {
            return Vec::new();
        };
        input.ports().iter().filter_map(|p| input.port_name(p).ok()).collect()
    }

    /// Collega la porta `port_name`. Il callback gira nel thread di midir: decodifica e
    /// manda su un canale limitato (`try_send`: se l'app è in ritardo si scarta, mai bloccare).
    pub fn connect(port_name: &str) -> Result<(MidiInput, Receiver<MidiMessage>), MidiError> {
        let mut input =
            midir::MidiInput::new("PulseDeck").map_err(|e| MidiError::Init(e.to_string()))?;
        // Ignora SysEx, clock e active sensing: arrivano a raffica e non servono.
        input.ignore(midir::Ignore::All);
        let port = input
            .ports()
            .into_iter()
            .find(|p| input.port_name(p).is_ok_and(|n| n == port_name))
            .ok_or_else(|| MidiError::PortNotFound(port_name.to_string()))?;
        let (tx, rx) = crossbeam_channel::bounded(4096);
        let conn = input
            .connect(
                &port,
                "pulsedeck-in",
                move |_ts, bytes, _| {
                    if let Some(m) = parse(bytes) {
                        let _ = tx.try_send(m);
                    }
                },
                (),
            )
            .map_err(|e| MidiError::Connect(e.to_string()))?;
        log::info!("MIDI collegato a '{port_name}'");
        Ok((MidiInput { _conn: conn, name: port_name.to_string() }, rx))
    }

    pub fn port_name(&self) -> &str {
        &self.name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(kind: MsgKind, number: u8) -> MidiKey {
        MidiKey { channel: 0, kind, number }
    }
    fn msg(kind: MsgKind, number: u8, value: u16, note_on: bool) -> MidiMessage {
        MidiMessage { key: key(kind, number), value, note_on }
    }

    #[test]
    fn parse_messaggi_validi() {
        let m = parse(&[0x93, 60, 100]).unwrap();
        assert_eq!(m.key, MidiKey { channel: 3, kind: MsgKind::Note, number: 60 });
        assert!(m.note_on && m.value == 100);
        let m = parse(&[0x83, 60, 40]).unwrap();
        assert!(!m.note_on && m.value == 40);
        let m = parse(&[0x90, 60, 0]).unwrap(); // NoteOn vel 0 = NoteOff
        assert!(!m.note_on);
        let m = parse(&[0xB1, 7, 99]).unwrap();
        assert_eq!(m.key, MidiKey { channel: 1, kind: MsgKind::Cc, number: 7 });
        assert_eq!(m.value, 99);
        let m = parse(&[0xE0, 0x00, 0x40]).unwrap(); // centro = 8192
        assert_eq!(m.value, 8192);
        assert_eq!(parse(&[0xE0, 0x7F, 0x7F]).unwrap().value, 16383);
    }

    #[test]
    fn parse_ignora_il_resto() {
        assert!(parse(&[]).is_none());
        assert!(parse(&[0xF0, 1, 2, 0xF7]).is_none()); // SysEx
        assert!(parse(&[0xF8]).is_none()); // clock
        assert!(parse(&[0xC0, 5]).is_none()); // program change
        assert!(parse(&[0x90, 60]).is_none()); // troncato
        assert!(parse(&[0x90]).is_none());
        assert!(parse(&[60, 1, 2]).is_none()); // senza status
        assert!(parse(&[0xB0, 200, 1]).is_none()); // dato non valido
    }

    fn mapping_con(kind: MsgKind, k: ControlKind) -> Mapping {
        let mut m = Mapping { name: "t".into(), ..Default::default() };
        m.bind(key(kind, 5), "az", k);
        m
    }

    #[test]
    fn translate_button_knob_encoder() {
        let m = mapping_con(MsgKind::Note, ControlKind::Button);
        assert_eq!(
            translate(&msg(MsgKind::Note, 5, 90, true), &m),
            Some(MidiEvent::Button { action: "az".into(), pressed: true })
        );
        assert_eq!(
            translate(&msg(MsgKind::Note, 5, 0, false), &m),
            Some(MidiEvent::Button { action: "az".into(), pressed: false })
        );
        assert!(translate(&msg(MsgKind::Note, 6, 90, true), &m).is_none());

        let m = mapping_con(MsgKind::Cc, ControlKind::Button);
        let p = |v| translate(&msg(MsgKind::Cc, 5, v, false), &m);
        assert_eq!(p(64), Some(MidiEvent::Button { action: "az".into(), pressed: true }));
        assert_eq!(p(63), Some(MidiEvent::Button { action: "az".into(), pressed: false }));

        let m = mapping_con(MsgKind::Cc, ControlKind::Knob);
        match translate(&msg(MsgKind::Cc, 5, 127, false), &m) {
            Some(MidiEvent::Value { value, .. }) => assert_eq!(value, 1.0),
            e => panic!("{e:?}"),
        }
        let m = mapping_con(MsgKind::PitchBend, ControlKind::Knob);
        let mut pb = msg(MsgKind::PitchBend, 5, 8192, false);
        pb.key.number = 5;
        match translate(&pb, &m) {
            Some(MidiEvent::Value { value, .. }) => assert!((value - 0.5).abs() < 1e-3),
            e => panic!("{e:?}"),
        }

        let m = mapping_con(MsgKind::Cc, ControlKind::Encoder);
        let d = |v| match translate(&msg(MsgKind::Cc, 5, v, false), &m) {
            Some(MidiEvent::Delta { delta, .. }) => Some(delta),
            _ => None,
        };
        assert_eq!(d(1), Some(1.0));
        assert_eq!(d(127), Some(-1.0));
        assert_eq!(d(65), Some(-63.0));
        assert_eq!(d(63), Some(63.0));
        assert_eq!(d(0), None);
        assert_eq!(d(64), None);
    }

    #[test]
    fn mapping_roundtrip_toml_e_bind() {
        let dir = std::env::temp_dir().join(format!("pd-midi-test-{}", std::process::id()));
        let path = dir.join("sotto").join("m.toml");
        let mut m = Mapping { name: "Test".into(), ..Default::default() };
        m.bind(key(MsgKind::Note, 36), "deck1.play", ControlKind::Button);
        m.bind(key(MsgKind::Cc, 7), "deck1.volume", ControlKind::Knob);
        m.bind(key(MsgKind::Cc, 20), "browse", ControlKind::Encoder);
        m.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("deck1.play"));
        assert_eq!(Mapping::load(&path).unwrap(), m);
        let _ = std::fs::remove_dir_all(&dir);

        // stessa action -> sostituisce il vecchio binding
        m.bind(key(MsgKind::Note, 40), "deck1.play", ControlKind::Button);
        assert_eq!(m.bindings.len(), 3);
        assert!(m.find(&key(MsgKind::Note, 36)).is_none());
        // stessa key -> sostituisce l'azione
        m.bind(key(MsgKind::Note, 40), "deck2.play", ControlKind::Button);
        assert_eq!(m.bindings.len(), 3);
        assert_eq!(m.find(&key(MsgKind::Note, 40)).unwrap().action, "deck2.play");
        m.unbind_action("deck2.play");
        assert_eq!(m.bindings.len(), 2);
    }

    #[test]
    fn learn_note_e_cc() {
        let mut m = Mapping::default();
        let mut l = Learn::new();
        assert!(!l.feed(&msg(MsgKind::Note, 1, 100, true), &mut m)); // non armato
        l.arm("deck1.play", ControlKind::Knob);
        assert_eq!(l.armed(), Some("deck1.play"));
        assert!(!l.feed(&msg(MsgKind::Note, 1, 0, false), &mut m)); // note-off ignorato
        assert!(l.feed(&msg(MsgKind::Note, 1, 100, true), &mut m));
        assert_eq!(m.bindings[0].kind, ControlKind::Button);
        assert!(l.armed().is_none());

        l.arm("deck1.volume", ControlKind::Knob);
        assert!(l.feed(&msg(MsgKind::Cc, 7, 50, false), &mut m));
        assert_eq!(m.find(&key(MsgKind::Cc, 7)).unwrap().kind, ControlKind::Knob);
    }

    #[test]
    fn learn_encoder_dopo_due_messaggi_uguali() {
        let mut m = Mapping::default();
        let mut l = Learn::new();
        l.arm("browse", ControlKind::Knob);
        assert!(!l.feed(&msg(MsgKind::Cc, 9, 1, false), &mut m));
        assert!(l.feed(&msg(MsgKind::Cc, 9, 1, false), &mut m));
        assert_eq!(m.bindings[0].kind, ControlKind::Encoder);
        // pot che parte da 127 e scende: Knob
        l.arm("vol", ControlKind::Knob);
        assert!(!l.feed(&msg(MsgKind::Cc, 10, 127, false), &mut m));
        assert!(l.feed(&msg(MsgKind::Cc, 10, 120, false), &mut m));
        assert_eq!(m.find(&key(MsgKind::Cc, 10)).unwrap().kind, ControlKind::Knob);
    }

    #[test]
    fn list_ports_non_va_in_panic() {
        let _ = MidiInput::list_ports();
    }

    #[test]
    fn porta_inesistente_da_errore() {
        assert!(MidiInput::connect("porta-che-non-esiste-xyz").is_err());
    }
}
