//! Moniteur MIDI : affiche les événements reçus de tous les ports MIDI ALSA
//! (source, canal, type, valeurs), avec le tempo déduit de l'horloge MIDI.

mod midi;
mod settings;

use std::collections::{BTreeSet, HashMap};
use std::sync::mpsc;
use std::time::Duration;

use gpui::{
    App, Bounds, Context, FontWeight, Hsla, SharedString, UniformListScrollHandle, Window,
    WindowBounds, WindowHandle, WindowOptions, div, prelude::*, px, rgb, size, uniform_list,
};
use gpui_platform::application;

use midi::{Kind, Message, MidiEvent};
use settings::{Filters, SettingsView};

const MAX_EVENTS: usize = 20_000;
pub const MONO: &str = "DejaVu Sans Mono";

// Largeurs des colonnes (px).
const W_TIME: f32 = 90.;
const W_SOURCE: f32 = 220.;
const W_CHAN: f32 = 50.;
const W_TYPE: f32 = 160.;
const W_D1: f32 = 90.;
const W_D2: f32 = 70.;

/// Tempo déduit des messages Clock (24 par noire) d'une source.
#[derive(Default)]
struct ClockStats {
    last: Option<f64>,
    /// Intervalle moyen entre deux Clock (s), lissé.
    interval: Option<f64>,
    running: bool,
}

impl ClockStats {
    fn tick(&mut self, t: f64) {
        if let Some(last) = self.last {
            let dt = t - last;
            if dt > 0. && dt < 0.25 {
                self.interval = Some(match self.interval {
                    Some(i) => i * 0.9 + dt * 0.1,
                    None => dt,
                });
            }
        }
        self.last = Some(t);
    }

    fn bpm(&self, now: f64) -> Option<f64> {
        // Plus de Clock depuis 1 s : l'horloge s'est arrêtée.
        if now - self.last? > 1. {
            return None;
        }
        self.interval.map(|i| 60. / (i * 24.))
    }
}

pub struct Monitor {
    events: Vec<MidiEvent>,
    /// Ports actuellement écoutés.
    pub sources: Vec<String>,
    /// Toutes les sources vues depuis le lancement.
    pub known_sources: BTreeSet<String>,
    pub filters: Filters,
    clocks: HashMap<String, ClockStats>,
    now: f64,
    paused: bool,
    follow: bool,
    error: Option<String>,
    scroll: UniformListScrollHandle,
    settings_window: Option<WindowHandle<SettingsView>>,
}

impl Monitor {
    fn new(rx: mpsc::Receiver<Message>, cx: &mut Context<Self>) -> Self {
        // Relève régulièrement les messages du thread ALSA.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(30))
                    .await;
                let msgs: Vec<Message> = rx.try_iter().collect();
                if this
                    .update(cx, |this, cx| {
                        if !msgs.is_empty() {
                            this.receive(msgs);
                        }
                        // Rafraîchit aussi l'affichage du tempo.
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        // Fermer la fenêtre principale quitte l'application (réglages compris).
        cx.on_release(|_, cx| cx.quit()).detach();

        Self {
            events: Vec::new(),
            sources: Vec::new(),
            known_sources: BTreeSet::new(),
            filters: Filters::load(),
            clocks: HashMap::new(),
            now: 0.,
            paused: false,
            follow: true,
            error: None,
            scroll: UniformListScrollHandle::new(),
            settings_window: None,
        }
    }

    fn open_settings(&mut self, cx: &mut Context<Self>) {
        // Déjà ouverte : on la remet au premier plan.
        if let Some(h) = self.settings_window
            && h.update(cx, |_, window, _| window.activate_window())
                .is_ok()
        {
            return;
        }
        let monitor = cx.entity();
        let bounds = Bounds::centered(None, size(px(520.), px(760.)), cx);
        let task = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("rmiditool : réglages".into()),
                    ..Default::default()
                }),
                app_id: Some("rmiditool".into()),
                ..Default::default()
            },
            move |_, cx| cx.new(|cx| SettingsView::new(monitor, cx)),
        );
        cx.spawn(async move |this, cx| {
            let handle = task.await?;
            this.update(cx, |this, _| this.settings_window = Some(handle))
        })
        .detach_and_log_err(cx);
    }

    fn toggle_kind(&mut self, kind: Kind) {
        if !self.filters.ignored_kinds.remove(&kind) {
            self.filters.ignored_kinds.insert(kind);
        }
        self.filters.save();
    }

    fn receive(&mut self, msgs: Vec<Message>) {
        for msg in msgs {
            match msg {
                Message::Sources(s) => {
                    self.known_sources.extend(s.iter().cloned());
                    self.sources = s;
                }
                Message::Error(e) => self.error = Some(e),
                Message::Event(ev) => {
                    self.now = ev.time;
                    match ev.label {
                        "Clock" => self
                            .clocks
                            .entry(ev.source.clone())
                            .or_default()
                            .tick(ev.time),
                        "Start" | "Continue" => {
                            self.clocks.entry(ev.source.clone()).or_default().running = true
                        }
                        "Stop" => self.clocks.entry(ev.source.clone()).or_default().running = false,
                        _ => {}
                    }
                    if !self.known_sources.contains(&ev.source) {
                        self.known_sources.insert(ev.source.clone());
                    }
                    // Événement ignoré : jeté, il n'encombre pas l'historique.
                    if !self.paused && self.filters.accepts(&ev) {
                        self.events.push(ev);
                    }
                }
            }
        }
        if self.events.len() > MAX_EVENTS {
            self.events.drain(..self.events.len() - MAX_EVENTS);
        }
    }

    /// Filtre aussi à l'affichage : un réglage changé s'applique aux lignes déjà là.
    fn visible(&self, e: &MidiEvent) -> bool {
        self.filters.accepts(e)
    }

    fn clock_summary(&self) -> Option<String> {
        let parts: Vec<String> = self
            .clocks
            .iter()
            .filter_map(|(src, c)| {
                let bpm = c.bpm(self.now)?;
                let state = if c.running { "▶" } else { "■" };
                Some(format!("{src} : {bpm:.1} BPM {state}"))
            })
            .collect();
        (!parts.is_empty()).then(|| parts.join("   "))
    }
}

pub fn kind_color(k: Kind) -> Hsla {
    rgb(match k {
        Kind::NoteOn => 0x7ee787,
        Kind::NoteOff => 0x4e8a55,
        Kind::Aftertouch => 0xd2a8ff,
        Kind::Control => 0x79c0ff,
        Kind::Program => 0xffa657,
        Kind::Pitch => 0xf778ba,
        Kind::SysEx => 0xe3b341,
        Kind::Clock => 0x6e7681,
        Kind::Transport => 0xff7b72,
        Kind::Other => 0xc9d1d9,
    })
    .into()
}

fn cell(w: f32, text: impl Into<SharedString>) -> gpui::Div {
    div()
        .w(px(w))
        .flex_none()
        .overflow_hidden()
        .child(text.into())
}

fn button(
    id: &'static str,
    label: impl Into<SharedString>,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .bg(rgb(if active { 0x1f6feb } else { 0x30363d }))
        .hover(|s| s.bg(rgb(0x388bfd)))
        .child(label.into())
}

impl Render for Monitor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<usize> = (0..self.events.len())
            .filter(|&i| self.visible(&self.events[i]))
            .collect();
        if self.follow && !rows.is_empty() {
            self.scroll.scroll_to_bottom();
        }

        let toolbar = div()
            .flex()
            .gap_2()
            .items_center()
            .child(
                button(
                    "pause",
                    if self.paused { "Reprendre" } else { "Pause" },
                    self.paused,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.paused = !this.paused;
                    cx.notify();
                })),
            )
            .child(
                button("clear", "Effacer", false).on_click(cx.listener(|this, _, _, cx| {
                    this.events.clear();
                    cx.notify();
                })),
            )
            .child(
                button("follow", "Suivre", self.follow).on_click(cx.listener(|this, _, _, cx| {
                    this.follow = !this.follow;
                    cx.notify();
                })),
            )
            .child(
                button(
                    "clock",
                    "Afficher Clock",
                    !self.filters.ignored_kinds.contains(&Kind::Clock),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_kind(Kind::Clock);
                    cx.notify();
                })),
            )
            .child(
                button("settings", "Réglages…", false)
                    .on_click(cx.listener(|this, _, _, cx| this.open_settings(cx))),
            )
            .child(
                div()
                    .ml_4()
                    .text_color(rgb(0x8b949e))
                    .child(format!("{} événements", rows.len())),
            )
            .child(
                div()
                    .ml_auto()
                    .text_color(kind_color(Kind::Transport))
                    .child(self.clock_summary().unwrap_or_default()),
            );

        // Sources : clic = masquer / afficher.
        let mut source_bar = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .items_center()
            .child(div().text_color(rgb(0x8b949e)).child("Sources :"));
        if self.sources.is_empty() {
            source_bar = source_bar.child("aucun port MIDI trouvé");
        }
        for (i, src) in self.sources.iter().enumerate() {
            let hidden = self.filters.ignored_sources.contains(src);
            let name = src.clone();
            source_bar = source_bar.child(
                div()
                    .id(("src", i))
                    .px_2()
                    .rounded_md()
                    .cursor_pointer()
                    .border_1()
                    .border_color(rgb(0x30363d))
                    .when(hidden, |d| d.line_through().text_color(rgb(0x6e7681)))
                    .child(src.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let ignored = &mut this.filters.ignored_sources;
                        if !ignored.remove(&name) {
                            ignored.insert(name.clone());
                        }
                        this.filters.save();
                        cx.notify();
                    })),
            );
        }

        let header = div()
            .flex()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(rgb(0x30363d))
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(0x8b949e))
            .child(cell(W_TIME, "Temps (s)"))
            .child(cell(W_SOURCE, "Source"))
            .child(cell(W_CHAN, "Canal"))
            .child(cell(W_TYPE, "Événement"))
            .child(cell(W_D1, "Note / n°"))
            .child(cell(W_D2, "Valeur"))
            .child(div().flex_1().child("Détail"));

        let list = uniform_list(
            "events",
            rows.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _window, _cx| {
                range
                    .map(|ix| {
                        let e = &this.events[rows[ix]];
                        div()
                            .id(ix)
                            .w_full()
                            .flex()
                            .px_2()
                            .h(px(22.))
                            .items_center()
                            .when(ix % 2 == 1, |d| d.bg(rgb(0x161b22)))
                            .text_color(kind_color(e.kind))
                            .child(cell(W_TIME, format!("{:.3}", e.time)))
                            .child(cell(W_SOURCE, e.source.clone()).text_color(rgb(0xc9d1d9)))
                            .child(cell(
                                W_CHAN,
                                e.channel
                                    .map(|c| c.to_string())
                                    .unwrap_or_else(|| "—".into()),
                            ))
                            .child(cell(W_TYPE, e.label))
                            .child(cell(W_D1, e.data1.clone()))
                            .child(cell(W_D2, e.data2.clone()))
                            .child(
                                div()
                                    .flex_1()
                                    .overflow_hidden()
                                    .text_color(rgb(0x8b949e))
                                    .child(e.detail.clone()),
                            )
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .min_h_0();

        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .bg(rgb(0x0d1117))
            .text_color(rgb(0xc9d1d9))
            .font_family(MONO)
            .text_sm()
            .child(toolbar)
            .child(source_bar)
            .when_some(self.error.clone(), |d, err| {
                d.child(div().text_color(rgb(0xff7b72)).child(err))
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .border_1()
                    .border_color(rgb(0x30363d))
                    .rounded_md()
                    .child(header)
                    .child(list),
            )
    }
}

fn main() {
    let (tx, rx) = mpsc::channel();
    midi::spawn(tx);

    application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1100.), px(700.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("rmiditool".into()),
                    ..Default::default()
                }),
                app_id: Some("rmiditool".into()),
                ..Default::default()
            },
            move |_, cx| cx.new(|cx| Monitor::new(rx, cx)),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
