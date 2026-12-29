//! The floating space: one window of terminal tabs over the workspace. It
//! can be moved, resized, maximized, minimized to its sidebar button, or
//! shrunk to a live preview in the corner. Its sessions belong to no saved
//! space.
mod bar;
mod window;

use crate::{
    client::Phase,
    desktop::{
        files::tabs::Closing, sessions, shell::Shell, terminal::PaneCommand, workspace::State,
    },
    terminal::Size,
};
use gpui::{Context, Pixels, Point, Window};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The window's first size and its smallest, in design pixels.
const DEFAULT: (f32, f32) = (950., 600.);
const MIN: (f32, f32) = (400., 240.);

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum View {
    #[default]
    Open,
    Minimized,
    /// A small live picture of the active tab.
    Preview,
}

/// Where the window is, in design pixels from the app window's corner.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Place {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Float {
    /// Sessions, in tab order.
    pub(crate) tabs: Vec<String>,
    pub(crate) active: String,
    pub(crate) view: View,
    pub(crate) maximized: bool,
    /// `None` until it is moved or resized: centered.
    pub(crate) place: Option<Place>,
}

/// The part of the window being dragged: `(0, 0)` moves it, otherwise the
/// edges on that side follow the pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Grip(i8, i8);

/// Where a drag began: the pointer, and the window's place.
#[derive(Clone, Copy)]
pub(crate) struct Grab {
    at: Point<Pixels>,
    place: Place,
}

impl Place {
    fn centered(area: (f32, f32)) -> Self {
        let (width, height) = (DEFAULT.0.min(area.0), DEFAULT.1.min(area.1));
        Self {
            x: (area.0 - width) / 2.,
            y: (area.1 - height) / 2.,
            width,
            height,
        }
    }

    /// This place, moved and shrunk to lie inside `area`.
    fn within(self, area: (f32, f32)) -> Self {
        let width = self.width.max(MIN.0).min(area.0);
        let height = self.height.max(MIN.1).min(area.1);
        Self {
            x: self.x.min(area.0 - width).max(0.),
            y: self.y.min(area.1 - height).max(0.),
            width,
            height,
        }
    }

    fn dragged(self, grip: Grip, by: (f32, f32), area: (f32, f32)) -> Self {
        if grip == Grip(0, 0) {
            let (x, y) = (self.x + by.0, self.y + by.1);
            return Self { x, y, ..self }.within(area);
        }
        let (x, width) = stretch(grip.0, self.x, self.width, by.0, MIN.0, area.0);
        let (y, height) = stretch(grip.1, self.y, self.height, by.1, MIN.1, area.1);
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

/// Move one side of a span by `by`; the other side stays where it is.
fn stretch(side: i8, start: f32, length: f32, by: f32, min: f32, area: f32) -> (f32, f32) {
    let min = min.min(area);
    match side {
        -1 => {
            let end = start + length;
            let start = (start + by).min(end - min).max(0.);
            (start, end - start)
        }
        1 => (start, (length + by).max(min).min(area - start)),
        _ => (start, length),
    }
}

impl Float {
    pub(crate) fn contains(&self, selector: &str) -> bool {
        self.tabs.iter().any(|tab| tab == selector)
    }

    pub(crate) fn rename(&mut self, old: &str, new: &str) {
        for tab in self.tabs.iter_mut().chain([&mut self.active]) {
            if tab == old {
                *tab = new.to_owned();
            }
        }
    }

    /// Only the tabs `wanted`; `None` when that leaves none.
    pub(crate) fn keep(mut self, wanted: impl Fn(&str) -> bool) -> Option<Self> {
        let dropped: Vec<String> = self
            .tabs
            .iter()
            .filter(|tab| !wanted(tab))
            .cloned()
            .collect();
        for tab in dropped {
            self.remove(&tab);
        }
        if !self.contains(&self.active) {
            self.active = self.tabs.first()?.clone();
        }
        Some(self)
    }

    /// Put a tab after the active one and make it active.
    fn add(&mut self, selector: String) {
        if !self.contains(&selector) {
            let active = self.tabs.iter().position(|tab| *tab == self.active);
            let index = active.map_or(self.tabs.len(), |index| index + 1);
            self.tabs.insert(index, selector.clone());
        }
        self.active = selector;
    }

    /// The tab after a removed active one becomes active, or the one before.
    fn remove(&mut self, selector: &str) {
        let Some(index) = self.tabs.iter().position(|tab| tab == selector) else {
            return;
        };
        self.tabs.remove(index);
        if self.active == selector {
            let next = self.tabs.get(index).or(self.tabs.last());
            self.active = next.cloned().unwrap_or_default();
        }
    }

    fn step(&self, by: isize) -> Option<&String> {
        let at = self.tabs.iter().position(|tab| *tab == self.active)?;
        let next = (at as isize + by).rem_euclid(self.tabs.len() as isize);
        self.tabs.get(next as usize)
    }
}

impl Shell {
    pub(crate) fn floats(&self, selector: &str) -> bool {
        self.float
            .as_ref()
            .is_some_and(|float| float.contains(selector))
    }

    /// The floating tab with the keyboard, while the window is open.
    pub(crate) fn float_front(&self) -> Option<&str> {
        self.float
            .as_ref()
            .filter(|float| self.float_focused && float.view == View::Open)
            .map(|float| float.active.as_str())
    }

    /// The pane the user is working in: a floating tab, or the focused pane.
    pub(crate) fn front(&self) -> &str {
        self.float_front().unwrap_or(&self.focus)
    }

    /// The sidebar button: open the window, starting its first tab, or
    /// minimize it.
    pub(crate) fn toggle_float(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.float.as_ref().map(|float| float.view) {
            None if self.float_starting => {}
            None => self.new_floating(window, cx),
            Some(View::Open) => self.shrink_float(View::Minimized, window, cx),
            Some(View::Minimized | View::Preview) => self.restore_float(window, cx),
        }
    }

    fn restore_float(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(active) = self.float.as_ref().map(|float| float.active.clone()) {
            self.show_floating(active, window, cx);
        }
    }

    /// Minimize the window or turn it into the preview; the keyboard goes
    /// back to the pane behind it.
    fn shrink_float(&mut self, view: View, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(float) = &mut self.float {
            float.view = view;
        }
        self.hide_bar();
        if std::mem::take(&mut self.float_focused) {
            self.focus_pane(window, cx);
        }
        cx.notify();
    }

    fn maximize_float(&mut self, cx: &mut Context<Self>) {
        if let Some(float) = &mut self.float {
            float.maximized = !float.maximized;
            cx.notify();
        }
    }

    /// Show a floating session's tab, with the keyboard.
    pub(crate) fn show_floating(
        &mut self,
        selector: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(float) = &mut self.float else {
            return;
        };
        let changed = float.active != selector || float.view != View::Open;
        float.active = selector.clone();
        float.view = View::Open;
        let index = float.tabs.iter().position(|tab| *tab == selector);
        if let Some(index) = index
            && !sessions::reveal_item(&self.float_scroll, index)
        {
            self.float_scroll.scroll_to_item(index);
        }
        self.float_focused = true;
        if changed {
            self.peek_bar(cx);
        }
        let terminal = self.attached(&selector, window, cx);
        terminal.update(cx, |terminal, cx| terminal.focus(window, cx));
        self.error = None;
        self.see_focus(window, cx);
        cx.notify();
    }

    /// Attach the active tab's terminal if it shows, leaving the keyboard
    /// where it is.
    pub(crate) fn mount_float(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(active) = self
            .float
            .as_ref()
            .filter(|float| float.view != View::Minimized)
            .map(|float| float.active.clone())
            .filter(|active| !self.panes.contains_key(active))
        else {
            return;
        };
        let held = window.focused(cx);
        self.attached(&active, window, cx);
        if let Some(held) = held {
            held.focus(window, cx);
        }
    }

    /// Start a session in a new floating tab.
    fn new_floating(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self
            .snapshot
            .session(self.front())
            .map(|(_, session)| session.cwd.clone());
        let cwd = sessions::start_dir(
            &self.settings.text("panes.float_start_in"),
            self.space_cwd(),
            current,
            std::env::var_os("HOME").map(PathBuf::from),
        );
        let size = self
            .float
            .as_ref()
            .and_then(|float| self.panes.get(&float.active))
            .and_then(|pane| pane.view.read(cx).size());
        let command = sessions::new_pane_command(&self.settings);
        let (root, floating) = (self.root.clone(), self.floating.clone());
        self.float_starting = true;
        cx.spawn_in(window, async move |this, cx| {
            let started = cx
                .background_executor()
                .spawn(async move {
                    let size = match size {
                        Some(size) => size,
                        None => Size::new(80, 24)?,
                    };
                    floating.start(|| {
                        crate::app::start_session(&root, cwd, size, None, command)
                            .and_then(limora_core::api::Started::parse)
                            .and_then(|started| started.selector())
                    })
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.float_starting = false;
                match started {
                    Ok(selector) => {
                        this.float
                            .get_or_insert_with(Float::default)
                            .add(selector.clone());
                        this.show_floating(selector, window, cx);
                        this.peek_bar(cx);
                        this.refresh_sessions(cx);
                    }
                    Err(error) => {
                        this.error = Some(format!("New session failed: {error:#}"));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Run a command sent from a floating terminal.
    pub(crate) fn float_command(
        &mut self,
        command: PaneCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(float) = &self.float else {
            return;
        };
        match command {
            PaneCommand::NewTab => self.new_floating(window, cx),
            PaneCommand::ClosePane => self.end_floating(vec![float.active.clone()], window, cx),
            PaneCommand::CycleTab(step) => {
                if let Some(next) = float.step(step).cloned() {
                    self.show_floating(next, window, cx);
                }
            }
            PaneCommand::Split { .. } => {
                self.error = Some("Floating tabs can't be split".into());
                cx.notify();
            }
            // These move between the panes behind it.
            PaneCommand::CyclePane(_) | PaneCommand::ToggleLayout => {}
            command => self.command(command, window, cx),
        }
    }

    /// Close floating tabs and end their sessions, asking first about
    /// running programs.
    fn end_floating(
        &mut self,
        selectors: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let closing = Closing::Float(selectors);
        if !self.ask_running(closing.clone(), window, cx) {
            self.perform_close(closing, window, cx);
        }
    }

    /// Take tabs out of the window; it goes with its last one.
    pub(crate) fn drop_floating(
        &mut self,
        selectors: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let typing = self.float_front().is_some();
        let Some(float) = &mut self.float else {
            return;
        };
        let active = float.active.clone();
        for selector in selectors {
            float.remove(selector);
            self.panes.remove(selector);
        }
        if float.tabs.is_empty() {
            self.float = None;
            self.float_focused = false;
            self.hide_bar();
            if typing {
                self.focus_pane(window, cx);
            }
        } else if float.active != active {
            self.peek_bar(cx);
            self.mount_float(window, cx);
            if typing {
                self.focus_pane(window, cx);
            }
        }
        cx.notify();
    }

    fn ended_floating(&self, cx: &gpui::App) -> Vec<String> {
        let Some(float) = &self.float else {
            return Vec::new();
        };
        if !self.settings.flag("panes.close_on_exit") {
            return Vec::new();
        }
        float
            .tabs
            .iter()
            .filter(|tab| {
                let exited = self
                    .panes
                    .get(*tab)
                    .is_some_and(|pane| pane.view.read(cx).status().phase == Phase::Ended);
                self.snapshot
                    .session(tab)
                    .is_some_and(|(_, s)| s.is_shell() && (exited || s.state == State::Ended))
            })
            .cloned()
            .collect()
    }

    /// Ended shells leave the window, after the current update.
    pub(crate) fn close_ended_floating(&self, cx: &mut Context<Self>) {
        if self.ended_floating(cx).is_empty() {
            return;
        }
        let (shell, handle) = (cx.entity().downgrade(), self.window);
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| {
                let _ = shell.update(cx, |this, cx| {
                    let ended = this.ended_floating(cx);
                    this.drop_floating(&ended, window, cx);
                });
            });
        });
    }

    /// Whether anything in the window still runs.
    fn float_live(&self) -> bool {
        self.float.as_ref().is_some_and(|float| {
            float.tabs.iter().any(|tab| {
                self.snapshot
                    .session(tab)
                    .is_none_or(|(_, session)| session.state == State::Live)
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: (f32, f32) = (1400., 900.);

    fn float(tabs: &[&str], active: &str) -> Float {
        Float {
            tabs: tabs.iter().map(|tab| (*tab).to_owned()).collect(),
            active: active.into(),
            ..Float::default()
        }
    }

    #[test]
    fn it_opens_centered_and_stays_inside_a_smaller_window() {
        let place = Place::centered(AREA);
        assert_eq!((place.x, place.y), (225., 150.));
        let small = place.within((600., 400.));
        assert_eq!(
            (small.x, small.y, small.width, small.height),
            (0., 0., 600., 400.)
        );
        // Even one under the least size.
        let tiny = place.within((200., 100.));
        assert_eq!((tiny.width, tiny.height), (200., 100.));
    }

    #[test]
    fn a_drag_moves_it_no_further_than_the_window() {
        let place = Place::centered(AREA);
        let moved = place.dragged(Grip(0, 0), (50., -20.), AREA);
        assert_eq!((moved.x, moved.y), (275., 130.));
        assert_eq!((moved.width, moved.height), (place.width, place.height));
        let far = place.dragged(Grip(0, 0), (9000., 9000.), AREA);
        assert_eq!((far.x, far.y), (450., 300.));
    }

    #[test]
    fn an_edge_drag_leaves_the_opposite_edge_in_place() {
        let place = Place::centered(AREA);
        let wider = place.dragged(Grip(-1, 0), (-100., 40.), AREA);
        assert_eq!((wider.x, wider.width), (125., 1050.));
        assert_eq!((wider.y, wider.height), (place.y, place.height));
        let least = place.dragged(Grip(-1, -1), (5000., 5000.), AREA);
        assert_eq!((least.width, least.height), MIN);
        assert_eq!(least.x + least.width, place.x + place.width);
        let most = place.dragged(Grip(1, 1), (5000., 5000.), AREA);
        assert_eq!((most.x + most.width, most.y + most.height), AREA);
    }

    #[test]
    fn closing_the_active_tab_moves_to_its_neighbour() {
        let mut tabs = float(&["a", "b", "c"], "b");
        tabs.remove("b");
        assert_eq!(tabs, float(&["a", "c"], "c"));
        tabs.remove("c");
        assert_eq!(tabs, float(&["a"], "a"));
        assert_eq!(tabs.keep(|_| false), None);
    }

    #[test]
    fn a_new_tab_goes_after_the_active_one_and_cycling_wraps() {
        let mut tabs = float(&["a", "b"], "a");
        tabs.add("c".into());
        assert_eq!(tabs, float(&["a", "c", "b"], "c"));
        assert_eq!(tabs.step(2).map(String::as_str), Some("a"));
        assert_eq!(tabs.step(-2).map(String::as_str), Some("b"));
    }
}
