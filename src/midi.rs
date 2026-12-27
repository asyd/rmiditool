//! MIDI side: an ALSA sequencer client that subscribes to every readable MIDI
//! port (and to ports that appear later), then forwards each event to the UI.
//! The ALSA sequencer tags every event with its source client:port, which
//! gives us the name of the source device.

use std::collections::HashMap;
use std::ffi::CString;
use std::sync::mpsc::Sender;
use std::time::Instant;

pub use alsa::seq::EventType;
use alsa::seq::{
    Addr, ClientIter, EvCtrl, EvNote, PortCap, PortIter, PortSubscribe, PortType, Seq,
};

pub const CLIENT_NAME: &str = "rmiditool";

/// Event category, used for colours and filtering.
#[derive(
    Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, serde::Serialize, serde::Deserialize,
)]
pub enum Kind {
    NoteOn,
    NoteOff,
    Aftertouch,
    Control,
    Program,
    Pitch,
    SysEx,
    Clock,
    Transport,
    Other,
}

impl Kind {
    pub const ALL: [Kind; 10] = [
        Kind::NoteOn,
        Kind::NoteOff,
        Kind::Aftertouch,
        Kind::Control,
        Kind::Program,
        Kind::Pitch,
        Kind::SysEx,
        Kind::Clock,
        Kind::Transport,
        Kind::Other,
    ];

    /// Localized name, shown in the settings window.
    pub fn name(self) -> String {
        match self {
            Kind::NoteOn => t!("kind.note_on"),
            Kind::NoteOff => t!("kind.note_off"),
            Kind::Aftertouch => t!("kind.aftertouch"),
            Kind::Control => t!("kind.control"),
            Kind::Program => t!("kind.program"),
            Kind::Pitch => t!("kind.pitch"),
            Kind::SysEx => t!("kind.sysex"),
            Kind::Clock => t!("kind.clock"),
            Kind::Transport => t!("kind.transport"),
            Kind::Other => t!("kind.other"),
        }
        .to_string()
    }
}

/// A MIDI event ready to display.
#[derive(Clone, Debug)]
pub struct MidiEvent {
    /// Seconds since start.
    pub time: f64,
    pub source: String,
    /// Raw ALSA event type (used for tempo detection).
    pub ty: EventType,
    pub kind: Kind,
    /// Localized event name.
    pub label: String,
    /// Channel 1 to 16.
    pub channel: Option<u8>,
    pub data1: String,
    pub data2: String,
    pub detail: String,
}

/// Messages sent to the UI thread.
pub enum Message {
    Event(MidiEvent),
    /// Up-to-date list of the ports we listen to.
    Sources(Vec<String>),
    Error(String),
}

pub fn spawn(tx: Sender<Message>) {
    std::thread::Builder::new()
        .name("alsa-seq".into())
        .spawn(move || {
            if let Err(e) = run(&tx) {
                let _ = tx.send(Message::Error(
                    t!("error.alsa", error = e.to_string()).to_string(),
                ));
            }
        })
        .expect("failed to start the ALSA thread");
}

struct Ports {
    me: Addr,
    /// Ports we are subscribed to, with their display name.
    subscribed: HashMap<Addr, String>,
}

impl Ports {
    fn try_subscribe(&mut self, seq: &Seq, addr: Addr) {
        if addr.client == self.me.client
            || addr.client == 0 // System (Timer / Announce)
            || self.subscribed.contains_key(&addr)
        {
            return;
        }
        let Ok(port) = seq.get_any_port_info(addr) else {
            return;
        };
        let caps = port.get_capability();
        if !caps.contains(PortCap::READ | PortCap::SUBS_READ) || caps.contains(PortCap::NO_EXPORT) {
            return;
        }
        let Ok(client) = seq.get_any_client_info(addr.client) else {
            return;
        };
        let client_name = client.get_name().unwrap_or("?").trim().to_string();
        if client_name == CLIENT_NAME {
            return; // another instance of rmiditool
        }
        let port_name = port.get_name().unwrap_or("?").trim().to_string();
        let Ok(sub) = PortSubscribe::empty() else {
            return;
        };
        sub.set_sender(addr);
        sub.set_dest(self.me);
        if seq.subscribe_port(&sub).is_ok() {
            self.subscribed.insert(
                addr,
                display_name(seq, addr.client, &client_name, &port_name),
            );
        }
    }

    fn sources(&self) -> Vec<String> {
        let mut v: Vec<String> = self.subscribed.values().cloned().collect();
        v.sort();
        v.dedup();
        v
    }
}

/// Client name, followed by the port name only when the client has several
/// readable ports (e.g. "Ardour / MIDI clock out").
fn display_name(seq: &Seq, client: i32, client_name: &str, port_name: &str) -> String {
    let readable = PortIter::new(seq, client)
        .filter(|p| {
            p.get_capability()
                .contains(PortCap::READ | PortCap::SUBS_READ)
        })
        .count();
    if readable > 1 {
        format!("{client_name} / {port_name}")
    } else {
        client_name.to_string()
    }
}

fn run(tx: &Sender<Message>) -> alsa::Result<()> {
    let seq = Seq::open(None, Some(alsa::Direction::Capture), false)?;
    seq.set_client_name(&CString::new(CLIENT_NAME).unwrap())?;
    let port = seq.create_simple_port(
        &CString::new("input").unwrap(),
        PortCap::WRITE | PortCap::SUBS_WRITE,
        PortType::MIDI_GENERIC | PortType::APPLICATION,
    )?;
    let me = Addr {
        client: seq.client_id()?,
        port,
    };

    // System announcements: clients and ports appearing / disappearing.
    let sub = PortSubscribe::empty()?;
    sub.set_sender(Addr::system_announce());
    sub.set_dest(me);
    seq.subscribe_port(&sub)?;

    let mut ports = Ports {
        me,
        subscribed: HashMap::new(),
    };
    let all: Vec<Addr> = ClientIter::new(&seq)
        .flat_map(|c| {
            PortIter::new(&seq, c.get_client())
                .map(|p| p.addr())
                .collect::<Vec<_>>()
        })
        .collect();
    for addr in all {
        ports.try_subscribe(&seq, addr);
    }
    let _ = tx.send(Message::Sources(ports.sources()));

    let start = Instant::now();
    let mut input = seq.input();
    loop {
        // Copy what we need before releasing the event: it borrows the
        // sequencer's input buffer.
        let (ty, src, note, ctrl, addr, ext) = {
            let ev = input.event_input()?;
            (
                ev.get_type(),
                ev.get_source(),
                ev.get_data::<EvNote>(),
                ev.get_data::<EvCtrl>(),
                ev.get_data::<Addr>(),
                ev.get_ext().map(|b| b.to_vec()),
            )
        };

        // System events (from the Announce port).
        if src == Addr::system_announce() {
            match ty {
                EventType::PortStart => {
                    if let Some(a) = addr {
                        ports.try_subscribe(&seq, a);
                    }
                }
                EventType::PortExit => {
                    if let Some(a) = addr {
                        ports.subscribed.remove(&a);
                    }
                }
                EventType::ClientExit => {
                    if let Some(a) = addr {
                        ports.subscribed.retain(|k, _| k.client != a.client);
                    }
                }
                _ => continue,
            }
            let _ = tx.send(Message::Sources(ports.sources()));
            continue;
        }

        let source = ports
            .subscribed
            .get(&src)
            .cloned()
            .unwrap_or_else(|| lookup_name(&seq, src));
        let time = start.elapsed().as_secs_f64();
        if let Some(event) = decode(ty, note, ctrl, ext.as_deref(), time, source)
            && tx.send(Message::Event(event)).is_err()
        {
            return Ok(()); // window closed
        }
    }
}

/// Name of a sender we are not subscribed to (e.g. a connection made by hand
/// to our port).
fn lookup_name(seq: &Seq, a: Addr) -> String {
    let client = seq
        .get_any_client_info(a.client)
        .ok()
        .and_then(|c| c.get_name().ok().map(|s| s.trim().to_string()))
        .unwrap_or_else(|| format!("client {}", a.client));
    let port = seq
        .get_any_port_info(a)
        .ok()
        .and_then(|p| p.get_name().ok().map(|s| s.trim().to_string()))
        .unwrap_or_default();
    display_name(seq, a.client, &client, &port)
}

fn decode(
    ty: EventType,
    note: Option<EvNote>,
    ctrl: Option<EvCtrl>,
    ext: Option<&[u8]>,
    time: f64,
    source: String,
) -> Option<MidiEvent> {
    let mut e = MidiEvent {
        time,
        source,
        ty,
        kind: Kind::Other,
        label: String::new(),
        channel: None,
        data1: String::new(),
        data2: String::new(),
        detail: String::new(),
    };
    let label = |s: &str| s.to_string();
    match ty {
        EventType::Noteon | EventType::Noteoff | EventType::Keypress | EventType::Note => {
            let n = note?;
            e.channel = Some(n.channel + 1);
            e.data1 = note_name(n.note);
            e.data2 = n.velocity.to_string();
            (e.kind, e.label) = match ty {
                // Note On with velocity 0 means Note Off (MIDI convention).
                EventType::Noteon if n.velocity == 0 => (Kind::NoteOff, label("Note Off")),
                EventType::Noteon => (Kind::NoteOn, label("Note On")),
                EventType::Noteoff => (Kind::NoteOff, label("Note Off")),
                EventType::Keypress => (Kind::Aftertouch, t!("event.aftertouch_note").into()),
                _ => (Kind::NoteOn, label("Note")),
            };
            e.detail = format!("note {}", n.note);
        }
        EventType::Controller | EventType::Control14 => {
            let c = ctrl?;
            e.kind = Kind::Control;
            e.label = if ty == EventType::Control14 {
                t!("event.cc14").into()
            } else {
                label("Control Change")
            };
            e.channel = Some(c.channel + 1);
            e.data1 = format!("CC {}", c.param);
            e.data2 = c.value.to_string();
            e.detail = cc_name(c.param);
        }
        EventType::Pgmchange => {
            let c = ctrl?;
            e.kind = Kind::Program;
            e.label = label("Program Change");
            e.channel = Some(c.channel + 1);
            e.data1 = c.value.to_string();
            e.detail = t!("detail.program", n = c.value + 1).into();
        }
        EventType::Chanpress => {
            let c = ctrl?;
            e.kind = Kind::Aftertouch;
            e.label = t!("event.aftertouch_channel").into();
            e.channel = Some(c.channel + 1);
            e.data2 = c.value.to_string();
        }
        EventType::Pitchbend => {
            let c = ctrl?;
            e.kind = Kind::Pitch;
            e.label = label("Pitch Bend");
            e.channel = Some(c.channel + 1);
            e.data2 = c.value.to_string();
            e.detail = t!("detail.pitch_bend").into();
        }
        EventType::Regparam | EventType::Nonregparam => {
            let c = ctrl?;
            e.kind = Kind::Control;
            e.label = label(if ty == EventType::Regparam {
                "RPN"
            } else {
                "NRPN"
            });
            e.channel = Some(c.channel + 1);
            e.data1 = c.param.to_string();
            e.data2 = c.value.to_string();
        }
        EventType::Sysex => {
            let b = ext.unwrap_or_default();
            e.kind = Kind::SysEx;
            e.label = label("SysEx");
            e.data1 = t!("detail.bytes", n = b.len()).into();
            let hex: Vec<String> = b.iter().take(24).map(|x| format!("{x:02X}")).collect();
            e.detail = hex.join(" ") + if b.len() > 24 { " …" } else { "" };
        }
        EventType::Clock => {
            e.kind = Kind::Clock;
            e.label = label("Clock");
            e.detail = t!("detail.clock").into();
        }
        EventType::Start | EventType::Stop | EventType::Continue => {
            e.kind = Kind::Transport;
            e.label = label(match ty {
                EventType::Start => "Start",
                EventType::Stop => "Stop",
                _ => "Continue",
            });
        }
        EventType::Songpos => {
            let c = ctrl?;
            e.kind = Kind::Transport;
            e.label = label("Song Position");
            e.data1 = c.value.to_string();
            e.detail = t!("detail.song_position", n = c.value).into();
        }
        EventType::Songsel => {
            let c = ctrl?;
            e.kind = Kind::Transport;
            e.label = label("Song Select");
            e.data1 = c.value.to_string();
        }
        EventType::Qframe => {
            e.kind = Kind::Clock;
            e.label = label("MTC Quarter Frame");
        }
        EventType::Sensing => {
            e.kind = Kind::Clock;
            e.label = label("Active Sensing");
        }
        EventType::Reset => e.label = label("Reset"),
        EventType::TuneRequest => e.label = label("Tune Request"),
        // Subscriptions and the like: not interesting here.
        _ => return None,
    }
    Some(e)
}

/// Note name, Yamaha / Ardour convention: 60 = C4 (middle C).
pub fn note_name(n: u8) -> String {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    format!("{}{}", NAMES[(n % 12) as usize], n as i32 / 12 - 1)
}

fn cc_name(cc: u32) -> String {
    match cc {
        0 => "Bank Select (MSB)",
        1 => "Modulation",
        2 => "Breath",
        4 => return t!("cc.4").into(),
        5 => "Portamento Time",
        6 => "Data Entry",
        7 => "Volume",
        8 => "Balance",
        10 => "Pan",
        11 => "Expression",
        32 => "Bank Select (LSB)",
        64 => "Sustain",
        65 => "Portamento",
        66 => "Sostenuto",
        67 => "Soft",
        71 => return t!("cc.71").into(),
        72 => "Release",
        73 => "Attack",
        74 => "Cutoff",
        91 => "Reverb",
        93 => "Chorus",
        120 => "All Sound Off",
        121 => "Reset All Controllers",
        123 => "All Notes Off",
        _ => "",
    }
    .to_string()
}
