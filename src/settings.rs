//! Filters (sources, channels, event types) and the settings window.
//! Filters are saved to ~/.config/rmiditool/settings.json.

use std::collections::BTreeSet;
use std::path::PathBuf;

use gpui::{
    Context, Entity, FontWeight, SharedString, Subscription, Window, div, prelude::*, px, rgb,
};
use serde::{Deserialize, Serialize};

use crate::midi::{Kind, MidiEvent};
use crate::{MONO, Monitor, kind_color};

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Filters {
    pub ignored_sources: BTreeSet<String>,
    /// Channels 1 to 16.
    pub ignored_channels: BTreeSet<u8>,
    pub ignored_kinds: BTreeSet<Kind>,
}

impl Default for Filters {
    fn default() -> Self {
        Self {
            ignored_sources: BTreeSet::new(),
            ignored_channels: BTreeSet::new(),
            // MIDI clock (24 messages per quarter note) would drown everything else.
            ignored_kinds: BTreeSet::from([Kind::Clock]),
        }
    }
}

impl Filters {
    pub fn accepts(&self, e: &MidiEvent) -> bool {
        !self.ignored_kinds.contains(&e.kind)
            && !self.ignored_sources.contains(&e.source)
            && e.channel
                .is_none_or(|c| !self.ignored_channels.contains(&c))
    }

    fn path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("rmiditool").join("settings.json"))
    }

    pub fn load() -> Self {
        Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(p) = Self::path() else { return };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(p, json);
        }
    }
}

fn toggle<T: Ord>(set: &mut BTreeSet<T>, v: T) {
    if !set.remove(&v) {
        set.insert(v);
    }
}

/// Drawn checkbox (does not depend on font glyphs).
fn checkbox(checked: bool) -> gpui::Div {
    div()
        .size(px(14.))
        .flex_none()
        .rounded_sm()
        .border_1()
        .border_color(rgb(if checked { 0x1f6feb } else { 0x6e7681 }))
        .when(checked, |d| d.bg(rgb(0x1f6feb)))
}

fn small_button(id: impl Into<gpui::ElementId>, label: String) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_2()
        .rounded_md()
        .cursor_pointer()
        .bg(rgb(0x30363d))
        .hover(|s| s.bg(rgb(0x388bfd)))
        .text_xs()
        .child(label)
}

fn section(title: String) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .p_3()
        .border_1()
        .border_color(rgb(0x30363d))
        .rounded_md()
        .child(div().font_weight(FontWeight::BOLD).child(title))
}

pub struct SettingsView {
    monitor: Entity<Monitor>,
    _observe: Subscription,
}

impl SettingsView {
    pub fn new(monitor: Entity<Monitor>, cx: &mut Context<Self>) -> Self {
        // Redraw when the source list or the filters change.
        let _observe = cx.observe(&monitor, |_, _, cx| cx.notify());
        Self { monitor, _observe }
    }

    /// Edit the monitor's filters, then save them.
    fn edit(&self, cx: &mut gpui::App, f: impl FnOnce(&mut Filters)) {
        self.monitor.update(cx, |m, cx| {
            f(&mut m.filters);
            m.filters.save();
            cx.notify();
        });
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.monitor.read(cx);
        let filters = m.filters.clone();
        let connected = m.sources.clone();
        // Known sources: connected, already seen, or ignored (even if offline).
        let mut all_sources: BTreeSet<String> = m.known_sources.clone();
        all_sources.extend(connected.iter().cloned());
        all_sources.extend(filters.ignored_sources.iter().cloned());

        // --- Sources ---
        let mut sources = section(t!("settings.sources.title").to_string()).child(
            div()
                .text_xs()
                .text_color(rgb(0x8b949e))
                .child(t!("settings.sources.hint").to_string()),
        );
        for (i, name) in all_sources.iter().enumerate() {
            let shown = !filters.ignored_sources.contains(name);
            let online = connected.contains(name);
            let n = name.clone();
            sources = sources.child(
                div()
                    .id(("source", i))
                    .flex()
                    .gap_2()
                    .items_center()
                    .cursor_pointer()
                    .child(checkbox(shown))
                    .child(div().flex_1().child(name.clone()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(if online { 0x7ee787 } else { 0x6e7681 }))
                            .child(if online {
                                t!("settings.sources.connected").to_string()
                            } else {
                                t!("settings.sources.absent").to_string()
                            }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let n = n.clone();
                        this.edit(cx, |f| toggle(&mut f.ignored_sources, n));
                    })),
            );
        }

        // --- Channels ---
        let mut grid = div().flex().flex_wrap().gap_2();
        for ch in 1..=16u8 {
            let shown = !filters.ignored_channels.contains(&ch);
            grid = grid.child(
                div()
                    .id(("chan", ch as usize))
                    .w(px(56.))
                    .flex()
                    .gap_1()
                    .items_center()
                    .cursor_pointer()
                    .child(checkbox(shown))
                    .child(format!("{ch:>2}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.edit(cx, |f| toggle(&mut f.ignored_channels, ch));
                    })),
            );
        }
        let channels =
            section(t!("settings.channels.title").to_string())
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(0x8b949e))
                        .child(t!("settings.channels.hint").to_string()),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            small_button("ch-all", t!("settings.channels.all").to_string())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.edit(cx, |f| f.ignored_channels.clear())
                                })),
                        )
                        .child(
                            small_button("ch-none", t!("settings.channels.none").to_string())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.edit(cx, |f| f.ignored_channels = (1..=16).collect())
                                })),
                        ),
                )
                .child(grid);

        // --- Event types ---
        let mut kinds = section(t!("settings.events.title").to_string());
        for (i, kind) in Kind::ALL.into_iter().enumerate() {
            let shown = !filters.ignored_kinds.contains(&kind);
            kinds = kinds.child(
                div()
                    .id(("kind", i))
                    .flex()
                    .gap_2()
                    .items_center()
                    .cursor_pointer()
                    .child(checkbox(shown))
                    .child(div().size(px(10.)).rounded_full().bg(kind_color(kind)))
                    .child(kind.name())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.edit(cx, |f| toggle(&mut f.ignored_kinds, kind));
                    })),
            );
        }
        kinds = kinds.child(
            div()
                .text_xs()
                .text_color(rgb(0x8b949e))
                .child(t!("settings.events.hint").to_string()),
        );

        div()
            .id("settings")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .bg(rgb(0x0d1117))
            .text_color(rgb(0xc9d1d9))
            .font_family(MONO)
            .text_sm()
            .child(sources)
            .child(channels)
            .child(kinds)
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(0x6e7681))
                    .child(SharedString::from(
                        t!(
                            "settings.saved_to",
                            path = Filters::path()
                                .map(|p| p.display().to_string())
                                .unwrap_or_default()
                        )
                        .to_string(),
                    )),
            )
    }
}
