//! MIDI monitor: shows the events received from every ALSA MIDI port
//! (source, channel, type, values), with the tempo derived from MIDI clock.

#[macro_use]
extern crate rust_i18n;

i18n!("locales", fallback = "en");

mod i18n;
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

use midi::{EventType, Kind, Message, MidiEvent};
use settings::{Filters, SettingsView};

const MAX_EVENTS: usize = 20_000;
pub const MONO: &str = "DejaVu Sans Mono";

// Column widths (px).
const W_TIME: f32 = 90.;
const W_SOURCE: f32 = 220.;
const W_CHAN: f32 = 50.;
const W_TYPE: f32 = 190.;
const W_D1: f32 = 90.;
const W_D2: f32 = 70.;

/// Tempo derived from a source's Clock messages (24 per quarter note).
#[derive(Default)]
struct ClockStats {
    last: Option<f64>,
    /// Smoothed average interval between two Clock messages (s).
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
        // No Clock for 1 s: the clock has stopped.
        if now - self.last? > 1. {
            return None;
        }
        self.interval.map(|i| 60. / (i * 24.))
    }
}

pub struct Monitor {
    events: Vec<MidiEvent>,
    /// Ports currently listened to.
    pub sources: Vec<String>,
    /// Every source seen since start.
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
        // Regularly collect the messages from the ALSA thread.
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
                        // Also refreshes the tempo display.
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        // Closing the main window quits the app (settings window included).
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
        // Already open: bring it to the front.
        if let Some(h) = self.settings_window
            && h.update(cx, |_, window, _| window.activate_window())
                .is_ok()
        {
            return;
        }
        let monitor = cx.entity();
        let bounds = Bounds::centered(None, size(px(520.), px(820.)), cx);
        let task = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some(t!("settings.window_title").to_string().into()),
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
                    match ev.ty {
                        EventType::Clock => self
                            .clocks
                            .entry(ev.source.clone())
                            .or_default()
                            .tick(ev.time),
                        EventType::Start | EventType::Continue => {
                            self.clocks.entry(ev.source.clone()).or_default().running = true
                        }
                        EventType::Stop => {
                            self.clocks.entry(ev.source.clone()).or_default().running = false
                        }
                        _ => {}
                    }
                    if !self.known_sources.contains(&ev.source) {
                        self.known_sources.insert(ev.source.clone());
                    }
                    // Ignored events are dropped so they do not fill the history.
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

    /// Also filter at display time, so a changed setting applies to existing rows.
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
                Some(
                    t!(
                        "toolbar.tempo",
                        source = src,
                        bpm = format!("{bpm:.1}"),
                        state = state
                    )
                    .to_string(),
                )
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
        .whitespace_nowrap()
        .text_ellipsis()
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
                    if self.paused {
                        t!("toolbar.resume")
                    } else {
                        t!("toolbar.pause")
                    }
                    .to_string(),
                    self.paused,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.paused = !this.paused;
                    cx.notify();
                })),
            )
            .child(
                button("clear", t!("toolbar.clear").to_string(), false).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.events.clear();
                        cx.notify();
                    },
                )),
            )
            .child(
                button("follow", t!("toolbar.follow").to_string(), self.follow).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.follow = !this.follow;
                        cx.notify();
                    }),
                ),
            )
            .child(
                button(
                    "clock",
                    t!("toolbar.show_clock").to_string(),
                    !self.filters.ignored_kinds.contains(&Kind::Clock),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_kind(Kind::Clock);
                    cx.notify();
                })),
            )
            .child(
                button("settings", t!("toolbar.settings").to_string(), false)
                    .on_click(cx.listener(|this, _, _, cx| this.open_settings(cx))),
            )
            .child(
                div()
                    .ml_4()
                    .text_color(rgb(0x8b949e))
                    .child(i18n::events_count(rows.len())),
            )
            .child(
                div()
                    .ml_auto()
                    .text_color(kind_color(Kind::Transport))
                    .child(self.clock_summary().unwrap_or_default()),
            );

        // Sources: click to hide / show.
        let mut source_bar = div().flex().flex_wrap().gap_2().items_center().child(
            div()
                .text_color(rgb(0x8b949e))
                .child(t!("sources.label").to_string()),
        );
        if self.sources.is_empty() {
            source_bar = source_bar.child(t!("sources.none").to_string());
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
            .child(cell(W_TIME, t!("col.time").to_string()))
            .child(cell(W_SOURCE, t!("col.source").to_string()))
            .child(cell(W_CHAN, t!("col.channel").to_string()))
            .child(cell(W_TYPE, t!("col.event").to_string()))
            .child(cell(W_D1, t!("col.data1").to_string()))
            .child(cell(W_D2, t!("col.value").to_string()))
            .child(div().flex_1().child(t!("col.detail").to_string()));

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
                            .child(cell(W_TYPE, e.label.clone()))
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
    i18n::init();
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
