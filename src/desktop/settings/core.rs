//! The Core tab: `lc` itself, the limit new sessions start with, and the
//! core's own bounds in `core.json`.
use super::controls::{band, setting_band, setting_name};
use crate::desktop::{
    shell::Shell,
    ui::{
        components::{outlined_button, zpx},
        theme::{
            size, space,
            token::{self, Tone},
        },
    },
};
use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, div,
};
use limora_core::{
    caps::{self, Caps, Change, parse_bytes, show_bytes},
    cli::{parse_cpu, parse_memory, service, session_limit},
    limits::Limits,
};
use serde_json::Value;

/// What every key of this tab starts with. The rest of a bound's key is its
/// field in `core.json`.
const PREFIX: &str = "core.";
const SERVICE: &str = "core.service";
const MEMORY: &str = "core.session_memory";
const CPUS: &str = "core.session_cpus";
const AUTOMATIC: &str = "Automatic";
const NO_LIMIT: &str = "No limit";

#[derive(Clone, Copy)]
enum Unit {
    Count,
    Bytes,
    Milliseconds,
}

pub(super) struct Row {
    key: &'static str,
    label: &'static str,
    hint: &'static str,
    unit: Unit,
}

const fn row(key: &'static str, label: &'static str, hint: &'static str, unit: Unit) -> Row {
    Row {
        key,
        label,
        hint,
        unit,
    }
}

/// The limit new sessions start with.
pub(super) const SESSION: &[Row] = &[
    row(
        MEMORY,
        "Memory",
        "At the limit the program using the most is stopped. The shell and its history stay.",
        Unit::Bytes,
    ),
    row(
        CPUS,
        "CPUs",
        "How many a session may keep busy, like 2 or 0.5.",
        Unit::Count,
    ),
];

/// The core's own bounds.
pub(super) const BOUNDS: &[Row] = &[
    row(
        "core.memory_budget",
        "Memory for panes",
        "Output waiting for panes and cached screens, all together.",
        Unit::Bytes,
    ),
    row(
        "core.parser_threads",
        "Screen rebuilds at once",
        "Automatic is half the CPUs.",
        Unit::Count,
    ),
    row(
        "core.max_recordings",
        "Recordings",
        "Sessions kept, ended ones included.",
        Unit::Count,
    ),
    row(
        "core.max_attached",
        "Attached panes",
        "Showing a session at once.",
        Unit::Count,
    ),
    row(
        "core.max_requests",
        "Requests at once",
        "More than this are turned away.",
        Unit::Count,
    ),
    row(
        "core.max_input",
        "Largest paste",
        "Sent to a session in one go.",
        Unit::Bytes,
    ),
    row(
        "core.max_snapshot",
        "Largest screen",
        "Sent to a pane when it attaches, scrollback included.",
        Unit::Bytes,
    ),
    row(
        "core.max_replies",
        "Terminal replies",
        "Answers waiting for a program that asked the terminal something.",
        Unit::Bytes,
    ),
    row(
        "core.viewer_queue_events",
        "Pane lag, events",
        "How far a pane may fall behind before it reads the recording instead.",
        Unit::Count,
    ),
    row(
        "core.viewer_queue_bytes",
        "Pane lag, size",
        "The same, by the memory one recording's events take.",
        Unit::Bytes,
    ),
    row(
        "core.tail_fallback_ms",
        "Recording check",
        "How long to wait for news from a session before looking for it.",
        Unit::Milliseconds,
    ),
    row(
        "core.request_frame",
        "Largest request",
        "To the core, from the window or lc.",
        Unit::Bytes,
    ),
    row(
        "core.response_frame",
        "Largest reply",
        "From the core.",
        Unit::Bytes,
    ),
    row(
        "core.worker_frame",
        "Largest worker message",
        "Between the core and a session.",
        Unit::Bytes,
    ),
    row(
        "core.worker_config",
        "Largest start command",
        "A new session's command and folder.",
        Unit::Bytes,
    ),
];

impl Row {
    fn field(&self) -> &'static str {
        self.key.strip_prefix(PREFIX).unwrap_or(self.key)
    }

    /// What the settings search looks through.
    pub(super) fn text(&self) -> String {
        format!("{} {} {}", self.label, self.hint, self.field())
    }

    fn shown(&self, value: &Value) -> String {
        match (self.unit, value.as_u64()) {
            (Unit::Bytes, Some(bytes)) => show_bytes(bytes),
            (Unit::Milliseconds, Some(time)) => format!("{time} ms"),
            _ => value.to_string(),
        }
    }

    fn parse(&self, text: &str) -> Result<Value, String> {
        let text = text.trim();
        if text.eq_ignore_ascii_case(AUTOMATIC) {
            return Ok(0.into());
        }
        match self.unit {
            Unit::Bytes => return parse_bytes(text).map(Value::from),
            Unit::Milliseconds => text.trim_end_matches("ms").trim_end(),
            Unit::Count => text,
        }
        .parse::<u64>()
        .map(Value::from)
        .map_err(|_| format!("{text:?} is not a whole number"))
    }
}

/// `limits` with one bound changed, or back at its default without a value.
fn changed(limits: &Limits, field: &str, value: Option<Value>) -> anyhow::Result<Limits> {
    let mut all = serde_json::to_value(limits)?;
    all[field] = match value {
        Some(value) => value,
        None => serde_json::to_value(Limits::default())?[field].take(),
    };
    Ok(serde_json::from_value(all)?)
}

#[derive(Default)]
pub(crate) struct CoreUi {
    /// The running core's pid; the outer `None` is before it is known.
    pid: Option<Option<u32>>,
    /// Being started or restarted.
    busy: bool,
    session: Option<Result<Caps, String>>,
    bounds: Option<Result<Limits, String>>,
    /// Why the last change to a row was refused.
    refused: Option<(&'static str, String)>,
}

impl CoreUi {
    fn session_value(&self, key: &str) -> Option<String> {
        let caps = self.session.as_ref()?.as_ref().ok()?;
        match key {
            MEMORY => caps.memory.map(show_bytes),
            CPUS => caps.cpu.map(|cpus| cpus.to_string()),
            _ => None,
        }
    }

    /// How many of the tab's settings differ from their defaults.
    pub(super) fn changed(&self) -> usize {
        let session = SESSION
            .iter()
            .filter(|row| self.session_value(row.key).is_some())
            .count();
        let Some(Ok(bounds)) = &self.bounds else {
            return session;
        };
        let (Ok(now), Ok(default)) = (
            serde_json::to_value(bounds),
            serde_json::to_value(Limits::default()),
        ) else {
            return session;
        };
        let differs = |row: &&Row| now[row.field()] != default[row.field()];
        session + BOUNDS.iter().filter(differs).count()
    }
}

/// Whether `key` is a field of this tab.
pub(super) fn owns(key: &str) -> bool {
    key.starts_with(PREFIX)
}

impl Shell {
    pub(crate) fn look_for_core(&mut self, cx: &mut Context<Self>) {
        let bounds = Limits::load(&self.root).map_err(|error| format!("{error:#}"));
        self.settings_ui.core.bounds = Some(bounds);
        self.settings_ui.core.refused = None;
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let (pid, session) = cx
                .background_executor()
                .spawn(async move {
                    let session = session_limit(&root, None, Change::default());
                    (service::running(&root).ok().flatten(), session)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let ui = &mut this.settings_ui.core;
                ui.pid = Some(pid);
                ui.session = Some(match session {
                    Ok(answer) => Ok(answer.limit),
                    Err(error) => Err(format!("{error:#}")),
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// Start the core, stopping a running one first. Sessions keep running.
    fn restart_core(&mut self, cx: &mut Context<Self>) {
        let ui = &mut self.settings_ui.core;
        if std::mem::replace(&mut ui.busy, true) {
            return;
        }
        ui.refused = None;
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    if service::running(&root)?.is_some() {
                        service::stop(&root)?;
                    }
                    service::spawn(&crate::app::core_binary(), &root)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.look_for_core(cx);
                this.look_for_restore(cx);
                let ui = &mut this.settings_ui.core;
                ui.busy = false;
                ui.refused = done.err().map(|error| (SERVICE, format!("{error:#}")));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Take what was typed into `key`'s field; nothing typed resets it.
    pub(super) fn commit_core(&mut self, key: &'static str, text: &str, cx: &mut Context<Self>) {
        let text = text.trim();
        self.settings_ui.core.refused = None;
        if key == MEMORY || key == CPUS {
            // Shown rounded: left as it was, it must not be saved rounded.
            let shown = self.settings_ui.core.session_value(key);
            if shown.unwrap_or_default() == text {
                return;
            }
            let text = if text.is_empty() || text.eq_ignore_ascii_case(NO_LIMIT) {
                "none"
            } else {
                text
            };
            let change = if key == MEMORY {
                parse_memory(text).map(|memory| Change {
                    memory: Some(memory),
                    cpu: None,
                })
            } else {
                parse_cpu(text).map(|cpu| Change {
                    memory: None,
                    cpu: Some(cpu),
                })
            };
            match change {
                Ok(change) => self.change_session_limit(key, change, cx),
                Err(error) => self.settings_ui.core.refused = Some((key, error)),
            }
            return;
        }
        let Some(row) = BOUNDS.iter().find(|row| row.key == key) else {
            return;
        };
        if let Err(error) = self.change_bound(row, text) {
            self.settings_ui.core.refused = Some((key, error));
        }
    }

    fn change_bound(&mut self, row: &Row, text: &str) -> Result<(), String> {
        let as_text = |error: anyhow::Error| format!("{error:#}");
        // The file may have been edited since it was shown.
        let limits = Limits::load(&self.root).map_err(as_text)?;
        let now = serde_json::to_value(&limits).map_err(|error| error.to_string())?;
        if row.shown(&now[row.field()]) == text {
            return Ok(());
        }
        let value = (!text.is_empty()).then(|| row.parse(text)).transpose()?;
        let limits = changed(&limits, row.field(), value).map_err(as_text)?;
        limits.save(&self.root).map_err(as_text)?;
        self.settings_ui.core.bounds = Some(Ok(limits));
        Ok(())
    }

    fn change_session_limit(&mut self, key: &'static str, change: Change, cx: &mut Context<Self>) {
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let answer = cx
                .background_executor()
                .spawn(async move { session_limit(&root, None, change) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let ui = &mut this.settings_ui.core;
                match answer {
                    Ok(answer) => ui.session = Some(Ok(answer.limit)),
                    Err(error) => ui.refused = Some((key, format!("{error:#}"))),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refusal(&self, key: &str) -> Option<AnyElement> {
        let (_, error) = (self.settings_ui.core.refused.as_ref()).filter(|(row, _)| *row == key)?;
        Some(problem(error.clone()).mt(zpx(space::S8)).into_any_element())
    }

    pub(super) fn core_service(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = &self.settings_ui.core;
        let (label, button) = match (ui.busy, ui.pid) {
            (true, _) => ("Starting…".to_owned(), "Restart"),
            (_, None) => ("Looking…".to_owned(), "Restart"),
            (_, Some(None)) => ("Not running".to_owned(), "Start"),
            (_, Some(Some(pid))) => (format!("Running, pid {pid}"), "Restart"),
        };
        let button = outlined_button(SERVICE)
            .h(zpx(32.))
            .px(zpx(space::S14))
            .child(button)
            .on_click(cx.listener(|this, _, _, cx| this.restart_core(cx)));
        let name = div().text_color(token::text()).child(label);
        let hint = "Sessions keep running while it restarts.".into();
        setting_band(name, hint, button.into_any_element()).children(self.refusal(SERVICE))
    }

    pub(super) fn session_limits(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(reason) = caps::UNAVAILABLE {
            let text = div().text_color(token::text_secondary()).child(reason);
            return band().py(zpx(space::S12)).child(text).into_any_element();
        }
        let ui = &self.settings_ui.core;
        if let Some(Err(error)) = &ui.session {
            return unread(error);
        }
        let rows = SESSION.iter().map(|row| {
            let value = ui.session_value(row.key).unwrap_or_default();
            self.core_row(
                row,
                row.hint.into(),
                &value,
                !value.is_empty(),
                NO_LIMIT,
                cx,
            )
        });
        div().children(rows).into_any_element()
    }

    /// The core's bounds: those `query` names, or all of them.
    pub(super) fn core_bounds(&self, query: &str, cx: &mut Context<Self>) -> AnyElement {
        let limits = match &self.settings_ui.core.bounds {
            Some(Ok(limits)) => limits,
            Some(Err(error)) => return unread(error),
            None => return div().into_any_element(),
        };
        let now = serde_json::to_value(limits).unwrap_or_default();
        let default = serde_json::to_value(Limits::default()).unwrap_or_default();
        let mut rows: Vec<&'static Row> = (BOUNDS.iter())
            .filter(|row| super::view::mentions(&row.text(), query))
            .collect();
        if rows.is_empty() {
            rows = BOUNDS.iter().collect();
        }
        let rows = rows.into_iter().map(|row| {
            let (value, usual) = (&now[row.field()], &default[row.field()]);
            // Zero is only ever valid as "automatic".
            let text = if *value == 0 {
                String::new()
            } else {
                row.shown(value)
            };
            let hint = format!("{} · {}", row.hint.trim_end_matches('.'), row.field()).into();
            self.core_row(row, hint, &text, value != usual, AUTOMATIC, cx)
        });
        div().children(rows).into_any_element()
    }

    fn core_row(
        &self,
        row: &'static Row,
        hint: SharedString,
        value: &str,
        changed: bool,
        placeholder: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = row.key;
        let reset = move |this: &mut Shell, _: &mut _, cx: &mut Context<Shell>| {
            this.commit_core(key, "", cx);
            cx.notify();
        };
        let name = setting_name(key, row.label, changed, reset, cx);
        let control = self.setting_text(key, value, placeholder, cx);
        setting_band(name, hint, control)
            .children(self.refusal(key))
            .into_any_element()
    }
}

fn problem(error: String) -> gpui::Div {
    div()
        .text_size(zpx(size::META))
        .text_color(Tone::Danger.solid())
        .child(error)
}

/// In place of rows whose values could not be read.
fn unread(error: &str) -> AnyElement {
    band()
        .py(zpx(space::S12))
        .child(problem(error.to_owned()))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bound_of_the_core_has_a_row() {
        let all = serde_json::to_value(Limits::default()).unwrap();
        let mut fields: Vec<_> = all.as_object().unwrap().keys().cloned().collect();
        let mut rows: Vec<_> = BOUNDS.iter().map(|row| row.field().to_owned()).collect();
        fields.sort();
        rows.sort();
        assert_eq!(rows, fields);
    }

    #[test]
    fn a_bound_reads_back_as_it_is_shown() {
        let all = serde_json::to_value(Limits::default()).unwrap();
        for row in BOUNDS {
            let value = &all[row.field()];
            if *value != 0 {
                assert_eq!(row.parse(&row.shown(value)).as_ref(), Ok(value));
            }
            assert_eq!(row.parse("automatic"), Ok(0.into()));
            assert!(row.parse("lots").is_err());
        }
        let limits = changed(&Limits::default(), "max_requests", Some(8.into())).unwrap();
        assert_eq!(limits.max_requests, 8);
        let limits = changed(&limits, "max_requests", None).unwrap();
        assert_eq!(limits, Limits::default());
    }
}
