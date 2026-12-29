//! What agents report in each session (OSC 7501), and which finished results
//! the user has not looked at yet.
pub(crate) mod hooks;
pub(crate) mod launch;
pub(crate) mod picker;
mod summary;

use crate::{
    desktop::{
        platform::{activation, sound::Sound},
        settings::Settings,
        shell::Shell,
        terminal::TerminalView,
        ui::{
            components::{Mood, Tip, glyph},
            theme::{icon, size, token, token::Tone},
        },
        workspace::Session,
    },
    terminal::status::{Kind, Record, Records, State},
};
use gpui::{
    App, Context, Div, Entity, Hsla, InteractiveElement, ParentElement, SharedString, Stateful,
    Styled, Window, div,
};
use std::time::Instant;

/// Agents with their own Detection switch, by the names their programs and
/// status reports go by.
const SWITCHED: &[(&str, &[&str])] = &[
    ("agents.claude", &["claude", "claude-code"]),
    ("agents.codex", &["codex"]),
    ("agents.gemini", &["gemini", "gemini-cli"]),
];

/// Settings → Agents → Detection.
#[derive(Debug, PartialEq)]
pub(crate) struct Detection {
    on: bool,
    /// Names of the agents switched off.
    off: Vec<&'static str>,
    extra: Vec<String>,
}

impl Detection {
    pub(crate) fn of(settings: &Settings) -> Self {
        Self {
            on: settings.flag("agents.detect"),
            off: SWITCHED
                .iter()
                .filter(|(key, _)| !settings.flag(key))
                .flat_map(|(_, names)| names.iter().copied())
                .collect(),
            extra: settings
                .text("agents.extra")
                .split(',')
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .collect(),
        }
    }

    /// Whether `program` is a coding agent: a known one not switched off, or
    /// one of the other program names.
    pub(crate) fn agent(&self, program: &str) -> bool {
        let known =
            launch::find(program).is_some() || limora_core::agents::by_program(program).is_some();
        self.on
            && !self.off.contains(&program)
            && (known || self.extra.iter().any(|name| name == program))
    }

    /// Whether status shows from a terminal whose programs and reports go
    /// by `names`: none of them is an agent switched off.
    fn shows<'a>(&self, mut names: impl Iterator<Item = &'a str>) -> bool {
        self.on && !names.any(|name| self.off.contains(&name))
    }
}

/// The names a session's status could come from: the program in front, the
/// session's program and each report's app.
fn reporters<'a>(
    session: Option<&'a Session>,
    records: &'a Records,
) -> impl Iterator<Item = &'a str> {
    session
        .into_iter()
        .flat_map(|session| {
            [
                session.foreground.as_deref(),
                Some(session.program.as_str()),
            ]
        })
        .flatten()
        .chain(
            records
                .iter()
                .filter_map(|(_, record)| record.app.as_deref()),
        )
}

/// A session's agent as the chrome shows it: its most urgent record.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Agent {
    pub state: State,
    pub kind: Option<Kind>,
    pub progress: Option<u8>,
    pub msg: Option<String>,
    /// Finished after the user last looked at the session.
    pub unread: bool,
    pub at: u64,
}

impl Agent {
    /// Ranked with what the user has seen, so a seen result never hides a
    /// working record.
    fn of(records: &Records, seen: u64) -> Option<Self> {
        records
            .iter()
            .map(|(_, record)| Self {
                state: record.state,
                kind: record.kind,
                progress: record.progress,
                msg: record.msg.clone(),
                unread: record.finished() && record.at > seen,
                at: record.at,
            })
            .max_by_key(|agent| (agent.rank(), agent.at))
    }

    pub fn rank(&self) -> u8 {
        match (self.state, self.unread) {
            (State::Blocked, _) => 4,
            (_, true) => 3,
            (State::Working, _) => 2,
            _ => 1,
        }
    }

    /// Whether the agent is in the middle of a turn.
    pub fn working(&self) -> bool {
        self.state == State::Working && !self.unread
    }

    pub fn blocked(&self) -> bool {
        self.state == State::Blocked
    }

    /// Whether the user should look: blocked, or an unread result.
    pub fn wants_you(&self) -> bool {
        self.rank() >= 3
    }

    /// The light beside the session; none once nothing is going on.
    pub fn tint(&self) -> Option<Hsla> {
        Some(
            match (self.state, self.unread) {
                (State::Blocked, _) => Tone::Warn,
                (State::Error, true) => Tone::Danger,
                (_, true) => Tone::Accent,
                (State::Working, _) => Tone::Ok,
                _ => return None,
            }
            .solid(),
        )
    }

    pub fn label(&self) -> String {
        match self.state {
            State::Blocked => match self.kind {
                Some(Kind::Permission) => "needs permission",
                Some(Kind::Question) => "has a question",
                Some(Kind::Auth) => "needs sign-in",
                None => "needs you",
            }
            .into(),
            State::Working => match self.progress {
                Some(progress) => format!("working {progress}%"),
                None => "working".into(),
            },
            State::Done => "done".into(),
            State::Error => "failed".into(),
            // An unread idle is a turn that just finished.
            State::Idle if self.unread => "done".into(),
            State::Idle => "idle".into(),
        }
    }

    /// A desktop notification's body: the state, then what the message opens with.
    fn notice(&self) -> String {
        let label = self.label();
        let mut chars = label.chars();
        let label: String = chars
            .next()
            .into_iter()
            .flat_map(char::to_uppercase)
            .chain(chars)
            .collect();
        match self.msg.as_deref().map(summary::summary) {
            Some(msg) if !msg.is_empty() => format!("{label}\n{msg}"),
            _ => label,
        }
    }

    /// The label, then the agent's own message.
    pub fn line(&self) -> String {
        match &self.msg {
            Some(msg) => format!("{} · {msg}", self.label()),
            None => self.label(),
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct AgentSummary {
    waiting: usize,
    failed: usize,
    fresh: usize,
    working: usize,
    total: usize,
}

impl AgentSummary {
    pub fn of<'a>(agents: impl IntoIterator<Item = &'a Agent>) -> Self {
        let mut summary = Self::default();
        for agent in agents {
            summary.total += 1;
            let tally = match (agent.state, agent.unread) {
                (State::Blocked, _) => &mut summary.waiting,
                (State::Error, true) => &mut summary.failed,
                (_, true) => &mut summary.fresh,
                (State::Working, _) => &mut summary.working,
                _ => continue,
            };
            *tally += 1;
        }
        summary
    }

    pub fn mood(&self) -> (Mood, usize) {
        [
            (Mood::Waiting, self.waiting),
            (Mood::Failed, self.failed),
            (Mood::Fresh, self.fresh),
            (Mood::Working, self.working),
        ]
        .into_iter()
        .find(|(_, count)| *count > 0)
        .unwrap_or((Mood::Quiet, self.total))
    }

    pub fn describe(&self) -> String {
        let idle = self.total - self.waiting - self.failed - self.fresh - self.working;
        let parts: Vec<String> = [
            (self.waiting, "waiting"),
            (self.failed, "failed"),
            (self.fresh, "new"),
            (self.working, "working"),
            (idle, "idle"),
        ]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, what)| format!("{count} {what}"))
        .collect();
        if parts.is_empty() {
            "none running".into()
        } else {
            parts.join(" · ")
        }
    }
}

/// The alert a change from `old` to `new` records deserves: a record newly
/// blocked asks for a look, a turn newly finished is done. Asking wins.
/// Records from before `since` (Unix ms) are old news.
const CHIME_GAP: std::time::Duration = std::time::Duration::from_millis(1500);
const NOTICE_GAP: std::time::Duration = std::time::Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum From {
    Agent,
    Program,
}

#[derive(Default)]
pub(super) struct Notices(std::collections::HashMap<String, (Instant, From)>);

impl Notices {
    pub(super) fn admit(&mut self, selector: &str, from: From, now: Instant) -> bool {
        self.0
            .retain(|_, (at, _)| now.duration_since(*at) < NOTICE_GAP);
        if self
            .0
            .get(selector)
            .is_some_and(|&(_, before)| before != from)
        {
            return false;
        }
        self.0.insert(selector.to_owned(), (now, from));
        true
    }
}

fn newly_blocked<'a>(
    old: &'a Records,
    new: &'a Records,
    since: u64,
) -> impl Iterator<Item = (&'a str, &'a Record)> {
    new.iter().filter(move |(id, record)| {
        record.state == State::Blocked
            && record.at > since
            && old
                .iter()
                .find(|(was, _)| was == id)
                .is_none_or(|(_, before)| before.state != State::Blocked || before.at != record.at)
    })
}

pub(super) fn alert(old: &Records, new: &Records, since: u64) -> Option<Sound> {
    if newly_blocked(old, new, since).next().is_some() {
        return Some(Sound::Attention);
    }
    let finished = new.finished_at().filter(|&at| at > since);
    (finished > old.finished_at()).then_some(Sound::Done)
}

pub(super) fn permission_ask(old: &Records, new: &Records, since: u64) -> Option<(String, u64)> {
    newly_blocked(old, new, since)
        .find(|(_, record)| record.kind == Some(Kind::Permission))
        .map(|(id, record)| (id.to_owned(), record.at))
}

const APPROVE_DELAY: std::time::Duration = std::time::Duration::from_millis(400);

impl Shell {
    pub(crate) fn approves(&self, selector: &str) -> bool {
        self.approve
            .get(selector)
            .copied()
            .unwrap_or_else(|| self.settings.flag("agents.approve"))
    }

    pub(crate) fn approve_mark(&self, selector: &str) -> Option<Stateful<Div>> {
        self.snapshot.session(selector)?;
        let on = self.approves(selector);
        if on == self.settings.flag("agents.approve") {
            return None;
        }
        let (path, tint, tip) = if on {
            (
                icon::AUTO_APPROVE,
                token::text_secondary(),
                "Auto-approving permissions",
            )
        } else {
            (
                icon::ASK_APPROVE,
                token::text_muted(),
                "Asks before approving permissions",
            )
        };
        Some(
            div()
                .id(SharedString::from(format!("approve-{selector}")))
                .flex_none()
                .child(glyph(path, size::ICON_SMALL, tint))
                .tip(tip),
        )
    }

    pub(crate) fn flip_approve(&mut self, selector: &str, cx: &mut Context<Self>) {
        let on = !self.approves(selector);
        if on == self.settings.flag("agents.approve") {
            self.approve.remove(selector);
        } else {
            self.approve.insert(selector.to_owned(), on);
        }
        cx.notify();
    }

    pub(crate) fn follow_agent(
        &mut self,
        key: &str,
        terminal: &Entity<TerminalView>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let records = terminal.read(cx).agent_status();
        let session = self.snapshot.session(key).map(|(_, session)| session);
        let shows = Detection::of(&self.settings).shows(reporters(session, records));
        let Some(pane) = self
            .panes
            .get_mut(key)
            .filter(|pane| pane.status != *records)
        else {
            return;
        };
        let alert = alert(&pane.status, records, pane.opened);
        let ask = permission_ask(&pane.status, records, pane.opened);
        pane.status = records.clone();
        if !shows {
            cx.notify();
            return;
        }
        match (ask.filter(|_| self.approves(key)), alert) {
            (Some(ask), _) => self.approve_soon(key, ask, window, cx),
            (None, Some(alert)) => self.announce(alert, key, window, cx),
            (None, None) => {}
        }
        cx.notify();
    }

    fn approve_soon(
        &mut self,
        selector: &str,
        ask: (String, u64),
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let selector = selector.to_owned();
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(APPROVE_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                let Some(view) = this.panes.get(&selector).map(|pane| pane.view.clone()) else {
                    return;
                };
                let waiting = view.read(cx).agent_status().iter().any(|(id, record)| {
                    id == ask.0 && record.at == ask.1 && record.state == State::Blocked
                });
                if waiting && this.approves(&selector) {
                    view.update(cx, |view, _| view.press_enter());
                }
            });
        })
        .detach();
    }

    /// Chime and notify for `alert` in `selector`'s pane, as the Agents
    /// settings say. Nothing while the user is already looking at that
    /// pane, unless they asked for it.
    pub(super) fn announce(
        &mut self,
        alert: Sound,
        selector: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let wanted = match self.settings.text("agents.notify").as_str() {
            "never" => false,
            "blocked" => alert == Sound::Attention,
            "done" => alert == Sound::Done,
            _ => true,
        };
        if !wanted || self.hushed(selector, window) {
            return;
        }
        if self.settings.flag("agents.sound") {
            self.chime(alert, selector);
        }
        if !self.notices.admit(selector, From::Agent, Instant::now()) {
            return;
        }
        let name = self.pane_title(selector);
        let line = self
            .snapshot
            .session(selector)
            .and_then(|(_, session)| self.agent(session, cx))
            .map(|agent| agent.notice())
            .unwrap_or_default();
        self.send_notice(selector, &name, &line, window, cx);
    }

    fn send_notice(
        &mut self,
        selector: &str,
        title: &str,
        body: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        self.show_popup(selector, title, body, window, cx);
        // Its click reaches `open_from_notice` through `desktop::run`.
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        {
            let _ = window;
            cx.show_system_notification(gpui::SystemNotification {
                tag: selector.to_owned().into(),
                title: title.to_owned().into(),
                body: body.to_owned().into(),
                actions: Vec::new(),
            });
        }
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn show_popup(
        &mut self,
        selector: &str,
        title: &str,
        body: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let notice = crate::desktop::platform::notice::notify(title, body);
        let selector = selector.to_owned();
        // One popup a pane: this drops, and so closes, the one before it.
        self.popups.insert(selector.clone(), notice.keep);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(token) = notice.clicked.recv().await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.open_from_notice(selector, token, window, cx)
            });
            let _ = notice.opened.try_send(());
        })
        .detach();
    }

    pub(crate) fn open_from_notice(
        &mut self,
        selector: String,
        token: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.activate(true);
        activation::activate(window, token);
        let known =
            self.snapshot.session(&selector).is_some() || self.panes.contains_key(&selector);
        if known {
            self.open(selector, window, cx);
            self.focus_pane(window, cx);
        }
        cx.notify();
    }

    /// A bell in `selector`'s pane. Unless the user is looking at it, the
    /// pane, its tab and its space are marked until it gets focus, and
    /// "Mark and chime" also plays the attention sound.
    pub(super) fn ring(&mut self, selector: &str, window: &Window, cx: &mut Context<Self>) {
        let mode = self.settings.text("terminal.bell");
        let looking = window.is_window_active() && self.front() == selector;
        if mode == "off" || looking {
            return;
        }
        if self.rang.insert(selector.to_owned()) && mode == "chime" {
            self.chime(Sound::Attention, selector);
        }
        cx.notify();
    }

    fn hushed(&self, selector: &str, window: &Window) -> bool {
        window.is_window_active()
            && self.front() == selector
            && !self.settings.flag("agents.notify_focused")
    }

    fn chime(&mut self, sound: Sound, selector: &str) {
        let now = std::time::Instant::now();
        self.chimed
            .retain(|_, at| now.duration_since(*at) < CHIME_GAP);
        if self.chimed.insert(selector.to_owned(), now).is_none() {
            sound.play(self.settings.number("agents.volume", 100.));
        }
    }

    pub(super) fn program_notice(
        &mut self,
        selector: &str,
        notice: &crate::desktop::terminal::ProgramNotice,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !self.hushed(selector, window)
            && self.notices.admit(selector, From::Program, Instant::now())
        {
            let body = summary::summary(&notice.body);
            self.send_notice(selector, &notice.title, &body, window, cx);
        }
    }

    /// The freshest records for `session`: its pane's heartbeat while one is
    /// attached, else the last refresh.
    fn records<'a>(&'a self, session: &'a Session) -> &'a Records {
        self.panes
            .get(&session.selector)
            .map_or(&session.status, |pane| &pane.status)
    }

    pub(super) fn agent(&self, session: &Session, _: &App) -> Option<Agent> {
        let records = self.records(session);
        if !Detection::of(&self.settings).shows(reporters(Some(session), records)) {
            return None;
        }
        let seen = self.seen.get(&session.selector).copied().unwrap_or(0);
        Agent::of(records, seen)
    }

    /// Every session with an agent, most urgent first. Like the sidebar, an
    /// ended session counts only while a tab shows it.
    pub(super) fn agents<'a>(&'a self, cx: &App) -> Vec<(&'a Session, Agent)> {
        let mut agents: Vec<(&Session, Agent)> = self
            .snapshot
            .spaces
            .iter()
            .chain([&self.snapshot.floating])
            .flat_map(|space| &space.sessions)
            .filter(|session| {
                session.state != crate::desktop::workspace::State::Ended
                    || self.floats(&session.selector)
                    || self.tabs.iter().any(|tab| tab.contains(&session.selector))
            })
            .filter_map(|session| Some((session, self.agent(session, cx)?)))
            .collect();
        agents.sort_by_key(|(_, agent)| std::cmp::Reverse((agent.rank(), agent.at)));
        agents
    }

    /// The light of the most urgent agent among a tab's panes.
    pub(super) fn tab_light(&self, index: usize, cx: &App) -> Option<Hsla> {
        self.light(&self.tabs[index].panes(), cx)
    }

    /// The most urgent agent's tint among `panes`, or an unseen bell's.
    pub(super) fn light(&self, panes: &[&str], cx: &App) -> Option<Hsla> {
        panes
            .iter()
            .filter_map(|pane| self.agent(self.snapshot.session(pane)?.1, cx))
            .max_by_key(|agent| (agent.rank(), agent.at))
            .and_then(|agent| agent.tint())
            .or_else(|| {
                let rang = panes.iter().any(|pane| self.rang.contains(*pane));
                rang.then(|| Tone::Warm.solid())
            })
    }

    /// The focused session's results count as seen while the window is in
    /// front, unless the setting leaves that to a click in the pane.
    pub(super) fn see_focus(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !window.is_window_active() {
            return;
        }
        let front = self.front().to_owned();
        if self.rang.remove(&front) {
            cx.notify();
        }
        if self.settings.flag("agents.read_on_focus") {
            self.mark_read(cx);
        }
    }

    /// The focused session's results count as seen.
    pub(crate) fn mark_read(&mut self, cx: &mut Context<Self>) {
        let front = self.front().to_owned();
        let finished = self.panes.get(&front).and_then(|pane| {
            let view = pane.view.read(cx);
            view.agent_status().finished_at()
        });
        let finished = finished.or_else(|| {
            let (_, session) = self.snapshot.session(&front)?;
            session.status.finished_at()
        });
        let Some(finished) = finished else {
            return;
        };
        if finished > self.seen.get(&front).copied().unwrap_or(0) {
            self.seen.insert(front, finished);
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::status::{Record, Report};

    fn agent(state: State, unread: bool) -> Agent {
        Agent {
            state,
            kind: None,
            progress: None,
            msg: None,
            unread,
            at: 0,
        }
    }

    #[test]
    fn the_button_shows_the_most_urgent_kind_and_its_count() {
        let agents = [
            agent(State::Working, false),
            agent(State::Working, false),
            agent(State::Done, true),
            agent(State::Idle, false),
        ];
        let summary = AgentSummary::of(&agents);
        assert_eq!(summary.mood(), (Mood::Fresh, 1));
        assert_eq!(summary.describe(), "1 new · 2 working · 1 idle");
        let blocked = [agent(State::Error, true), agent(State::Blocked, false)];
        assert_eq!(AgentSummary::of(&blocked).mood(), (Mood::Waiting, 1));
        let idle = [agent(State::Idle, false), agent(State::Done, false)];
        assert_eq!(AgentSummary::of(&idle).mood(), (Mood::Quiet, 2));
        assert_eq!(AgentSummary::of(&[]).describe(), "none running");
    }

    #[test]
    fn one_moment_notifies_once_whichever_source_comes_first() {
        let now = Instant::now();
        let later = |ms| now + std::time::Duration::from_millis(ms);
        let mut notices = Notices::default();
        assert!(notices.admit("a", From::Program, now));
        assert!(!notices.admit("a", From::Agent, later(500)));
        assert!(notices.admit("b", From::Agent, later(500)));
        assert!(!notices.admit("b", From::Program, later(900)));
        assert!(notices.admit("a", From::Program, later(1000)));
        assert!(notices.admit("a", From::Agent, later(4100)));
    }

    fn records(state: State, at: u64) -> Records {
        serde_json::from_value(serde_json::json!({ "": Record {
            state, kind: None, progress: None, app: None, title: None, msg: None,
            ended_turn: false, at,
        } }))
        .unwrap()
    }

    #[test]
    fn alerts_fire_once_for_new_blocks_and_new_results() {
        let none = Records::default();
        let working = records(State::Working, 20);
        let blocked = records(State::Blocked, 30);
        let done = records(State::Done, 40);
        assert_eq!(alert(&working, &blocked, 0), Some(Sound::Attention));
        assert_eq!(alert(&blocked, &blocked, 0), None);
        assert_eq!(alert(&working, &done, 0), Some(Sound::Done));
        assert_eq!(alert(&done, &done, 0), None);
        assert_eq!(alert(&none, &working, 0), None);
        // A result from before the pane opened is old news.
        assert_eq!(alert(&none, &done, 50), None);
        assert_eq!(alert(&none, &blocked, 50), None);
    }

    #[test]
    fn only_a_new_permission_request_is_approved() {
        let asking = |kind, at| -> Records {
            serde_json::from_value(serde_json::json!({ "": Record {
                state: State::Blocked, kind: Some(kind), progress: None, app: None,
                title: None, msg: None, ended_turn: false, at,
            } }))
            .unwrap()
        };
        let working = records(State::Working, 20);
        let permission = asking(Kind::Permission, 30);
        assert_eq!(
            permission_ask(&working, &permission, 0),
            Some((String::new(), 30))
        );
        assert_eq!(permission_ask(&permission, &permission, 0), None);
        assert_eq!(
            permission_ask(&working, &asking(Kind::Question, 30), 0),
            None
        );
        assert_eq!(permission_ask(&working, &asking(Kind::Auth, 30), 0), None);
        assert_eq!(
            permission_ask(&working, &records(State::Blocked, 30), 0),
            None
        );
        assert_eq!(permission_ask(&Records::default(), &permission, 50), None);
        let again = asking(Kind::Permission, 40);
        assert_eq!(
            permission_ask(&permission, &again, 0),
            Some((String::new(), 40))
        );
    }

    #[test]
    fn a_result_is_unread_until_seen() {
        let done = records(State::Done, 10);
        assert!(Agent::of(&done, 9).unwrap().unread);
        assert!(!Agent::of(&done, 10).unwrap().unread);
        // A seen result goes quiet; a working agent never counts as unread.
        assert_eq!(Agent::of(&done, 10).unwrap().tint(), None);
        assert!(!Agent::of(&records(State::Working, 10), 0).unwrap().unread);
        assert_eq!(Agent::of(&Records::default(), 0), None);
    }

    #[test]
    fn a_turn_ending_in_idle_is_an_unread_result() {
        let mut records = Records::default();
        let report = |state| Report {
            id: None,
            state: Some(state),
            kind: None,
            progress: None,
            app: None,
            title: None,
            msg: None,
        };
        records.apply(report(State::Working), 1);
        records.apply(report(State::Idle), 2);
        let agent = Agent::of(&records, 0).unwrap();
        assert!(agent.unread && agent.wants_you());
        assert_eq!(
            (agent.label(), agent.tint()),
            ("done".into(), Some(Tone::Accent.solid()))
        );
        let seen = Agent::of(&records, 2).unwrap();
        assert_eq!((seen.label(), seen.tint()), ("idle".into(), None));
    }

    #[test]
    fn a_seen_result_does_not_hide_a_working_record() {
        let mut records = Records::default();
        let report = |id: &str, state| Report {
            id: Some(id.into()).filter(|id: &String| !id.is_empty()),
            state: Some(state),
            kind: None,
            progress: None,
            app: None,
            title: None,
            msg: None,
        };
        records.apply(report("old", State::Done), 1);
        records.apply(report("", State::Working), 5);
        let agent = Agent::of(&records, 1).unwrap();
        assert_eq!(agent.state, State::Working);
        assert_eq!(agent.tint(), Some(Tone::Ok.solid()));
    }

    fn detection(prefs: &[(&str, serde_json::Value)]) -> Detection {
        let mut settings = Settings::default();
        for (key, value) in prefs {
            let item = crate::desktop::settings::catalog::item(key).unwrap();
            settings.set_pref(item, Some(value.clone()));
        }
        Detection::of(&settings)
    }

    #[test]
    fn known_agents_and_other_names_are_recognized() {
        let default = detection(&[]);
        assert!(default.agent("claude") && default.agent("opencode"));
        assert!(!default.agent("vim") && !default.agent("myagent"));
        let extra = detection(&[("agents.extra", " myagent , ,other".into())]);
        assert!(extra.agent("myagent") && extra.agent("other"));
        assert!(!extra.agent("my") && !extra.agent(""));
    }

    #[test]
    fn a_switched_off_agent_is_not_recognized_and_shows_no_status() {
        let off = detection(&[("agents.claude", false.into())]);
        assert!(!off.agent("claude") && off.agent("codex"));
        assert!(!off.shows(["zsh", "claude"].into_iter()));
        assert!(!off.shows(["claude-code"].into_iter()));
        assert!(off.shows(["zsh", "codex"].into_iter()));
        // A program that reports for itself keeps its status.
        assert!(off.shows(["fake-agent"].into_iter()));
    }

    #[test]
    fn detection_off_recognizes_nothing() {
        let off = detection(&[
            ("agents.detect", false.into()),
            ("agents.extra", "myagent".into()),
        ]);
        assert!(!off.agent("claude") && !off.agent("myagent"));
        assert!(!off.shows(["fake-agent"].into_iter()));
        assert!(!off.shows(std::iter::empty()));
    }

    #[test]
    fn blocked_agents_rank_first() {
        let blocked = Agent::of(&records(State::Blocked, 1), 0).unwrap();
        let unread = Agent::of(&records(State::Done, 5), 0).unwrap();
        let working = Agent::of(&records(State::Working, 9), 0).unwrap();
        assert!(blocked.rank() > unread.rank() && unread.rank() > working.rank());
        assert!(blocked.wants_you() && unread.wants_you() && !working.wants_you());
        assert_eq!(blocked.label(), "needs you");
    }
}
