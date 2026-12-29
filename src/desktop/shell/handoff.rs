//! One window per root. The window listens on `<root>/window.sock`; a later
//! `limora PATH` sends it what to show and exits when it answers. Each
//! message is one JSON line, answered by `ok`.
use super::{Shell, state};
use crate::desktop::tabs::Tab;
use crate::desktop::{
    spaces,
    workspace::{self, Cwds, Floating, Snapshot, State},
};
use async_channel::{Receiver, Sender};
use gpui::{Context, Window};
use serde::{Deserialize, Serialize};
use std::{
    io::{BufRead, BufReader, ErrorKind, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

const SOCKET: &str = "window.sock";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Message {
    /// Focus a session's pane.
    Session(String),
    /// Focus a space's live pane, else start a shell there.
    Folder(PathBuf),
}

/// How long either side waits on the other.
const TIMEOUT: Duration = Duration::from_secs(2);

/// Hand `message` to the root's window. False when no window answers.
pub(crate) fn send(root: &Path, message: &Message) -> bool {
    let attempt = || -> std::io::Result<bool> {
        let mut stream = UnixStream::connect(root.join(SOCKET))?;
        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        let mut line = serde_json::to_string(message)?;
        line.push('\n');
        stream.write_all(line.as_bytes())?;
        let mut answer = String::new();
        BufReader::new(stream).read_line(&mut answer)?;
        Ok(answer.trim_end() == "ok")
    };
    attempt().unwrap_or(false)
}

/// Listen for messages to this window; `None` when another window already
/// listens or the socket cannot be made.
pub(crate) fn listen(root: &Path) -> Option<Receiver<Message>> {
    let path = root.join(SOCKET);
    let listener = match UnixListener::bind(&path) {
        Err(error) if error.kind() == ErrorKind::AddrInUse => {
            if UnixStream::connect(&path).is_ok() {
                return None;
            }
            // Left by a window that died.
            let _ = std::fs::remove_file(&path);
            UnixListener::bind(&path)
        }
        bound => bound,
    };
    let listener = listener
        .inspect_err(|error| eprintln!("limora: no {SOCKET}: {error}"))
        .ok()?;
    let (sender, receiver) = async_channel::unbounded();
    std::thread::Builder::new()
        .name("limora-handoff".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                if !answer(stream, &sender) {
                    break;
                }
            }
        })
        .ok()?;
    Some(receiver)
}

/// Read one message and pass it on. False once the window is gone.
fn answer(stream: UnixStream, sender: &Sender<Message>) -> bool {
    let _ = stream.set_read_timeout(Some(TIMEOUT));
    let _ = stream.set_write_timeout(Some(TIMEOUT));
    let mut line = String::new();
    let Ok(mut writer) = stream.try_clone() else {
        return true;
    };
    if BufReader::new(stream).read_line(&mut line).is_err() {
        return true;
    }
    let Ok(message) = serde_json::from_str(&line) else {
        let _ = writer.write_all(b"error\n");
        return true;
    };
    if sender.send_blocking(message).is_err() {
        return false;
    }
    let _ = writer.write_all(b"ok\n");
    true
}

/// The pane to show for the space at `path`: the one last focused there
/// while a tab of the space holds it, else the focus of the space's tabs
/// from the last one back. Only panes `live` accepts count.
pub(crate) fn pick(
    path: &Path,
    last: Option<&str>,
    tabs: &[Tab],
    live: impl Fn(&str) -> bool,
) -> Option<String> {
    let in_space: Vec<&Tab> = tabs
        .iter()
        .rev()
        .filter(|tab| tab.space.as_deref() == Some(path))
        .collect();
    let last = last.filter(|pane| in_space.iter().any(|tab| tab.contains(pane)));
    last.into_iter()
        .chain(in_space.iter().map(|tab| tab.focus.as_str()))
        .find(|pane| live(pane))
        .map(str::to_owned)
}

/// The live pane to show for `path`: [`pick`], else the space's newest live
/// session whose pane was not closed.
fn choose(
    path: &Path,
    last: Option<&str>,
    tabs: &[Tab],
    snapshot: &Snapshot,
    closed: &dyn Fn(&str) -> bool,
) -> Option<String> {
    let live = |pane: &str| {
        snapshot
            .session(pane)
            .is_some_and(|(_, session)| session.state == State::Live)
    };
    pick(path, last, tabs, live).or_else(|| {
        let space = snapshot.spaces.iter().find(|space| space.path == path)?;
        let newest = space
            .sessions
            .iter()
            .rev()
            .find(|session| session.state == State::Live && !closed(&session.selector))?;
        Some(newest.selector.clone())
    })
}

fn gather(
    root: &Path,
    focus: String,
    path: &Path,
    cwds: Arc<Mutex<Cwds>>,
    floating: Arc<Floating>,
) -> Snapshot {
    workspace::sessions(&workspace::Query {
        root: root.to_owned(),
        floating,
        focus,
        reported: None,
        space: Some(path.to_owned()),
        expanded: Default::default(),
        cwds,
        commits: 0,
        lines: false,
        listed: Default::default(),
        show_new: true,
    })
}

/// The live session a new window opens for `folder`, from the saved state;
/// `None` when a shell has to start there.
pub(crate) fn folder_session(root: &Path, folder: &Path) -> Option<String> {
    let saved = state::load(root);
    let focus = saved.focus.clone().unwrap_or_default();
    let floating = Floating::new(saved.float.iter().flat_map(|float| float.tabs.clone()));
    let snapshot = gather(root, focus, folder, Default::default(), Arc::new(floating));
    let last = saved.space_focus.get(folder).map(String::as_str);
    let closed = |pane: &str| saved.closed.contains(pane);
    choose(folder, last, &saved.tabs, &snapshot, &closed)
}

/// The space a launch for `folder` opens. The launcher entry passes `home`
/// whatever the user was doing, so that alone names no choice and the space
/// last open wins, if it is still saved and exists; any other folder is the
/// user's choice.
fn launch_target(
    folder: &Path,
    home: Option<&Path>,
    last: Option<&Path>,
    saved: &[PathBuf],
) -> PathBuf {
    let implicit = home.is_some_and(|home| home == folder);
    match last {
        Some(last) if implicit && saved.iter().any(|path| path == last) && last.is_dir() => {
            last.to_owned()
        }
        _ => folder.to_owned(),
    }
}

/// The space a launch for `folder` opens, saved as a space; see
/// [`launch_target`]. Returns its canonical path.
pub(crate) fn launch_space(
    root: &Path,
    folder: &Path,
    home: Option<&Path>,
) -> anyhow::Result<PathBuf> {
    let folder = folder.canonicalize()?;
    let home = home.and_then(|home| home.canonicalize().ok());
    let last = state::load(root).space;
    let saved = spaces::load(root).paths();
    let target = launch_target(&folder, home.as_deref(), last.as_deref(), &saved);
    spaces::add(root, &target)
}

impl Shell {
    /// Show what later launches send, and bring the window forward.
    pub(crate) fn listen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(inbox) = listen(&self.root) else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(message) = inbox.recv().await {
                let shown = this.update_in(cx, |this, window, cx| {
                    window.activate_window();
                    this.show(message, window, cx)
                });
                if shown.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn show(&mut self, message: Message, window: &mut Window, cx: &mut Context<Self>) {
        let path = match message {
            Message::Session(selector) => return self.open(selector, window, cx),
            Message::Folder(path) => path,
        };
        let (root, focus, cwds) = (self.root.clone(), self.focus.clone(), self.cwds.clone());
        let floating = self.floating.clone();
        cx.spawn_in(window, async move |this, cx| {
            let snapshot = cx
                .background_executor()
                .spawn({
                    let path = path.clone();
                    async move { gather(&root, focus, &path, cwds, floating) }
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                let last = this.space_focus.get(&path).cloned();
                let closed = |pane: &str| this.closed.contains(pane);
                let pick = choose(&path, last.as_deref(), &this.tabs, &snapshot, &closed);
                this.space_path = Some(path.clone());
                match pick {
                    Some(selector) => this.open(selector, window, cx),
                    None => this.start_in(path, None, window, cx),
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::tabs::Axis;

    fn tab(panes: &[&str], space: &str) -> Tab {
        let mut tab = Tab::new(panes[0].into(), Some(space.into()));
        for pane in &panes[1..] {
            tab.split((*pane).into(), Axis::Row);
        }
        tab
    }

    #[test]
    fn a_folder_picks_its_last_live_pane() {
        let tabs = [
            tab(&["a", "b"], "/src"),
            tab(&["c"], "/other"),
            tab(&["d"], "/src"),
        ];
        let all = |_: &str| true;
        let src = Path::new("/src");
        assert_eq!(pick(src, Some("a"), &tabs, all).as_deref(), Some("a"));
        // A last pane counts only while a tab of the space holds it.
        assert_eq!(pick(src, Some("c"), &tabs, all).as_deref(), Some("d"));
        assert_eq!(pick(src, Some("gone"), &tabs, all).as_deref(), Some("d"));
        // No record of the last pane: the space's last tab.
        assert_eq!(pick(src, None, &tabs, all).as_deref(), Some("d"));
        // Ended panes are passed over, back to the first tab's focus.
        let live = |pane: &str| pane == "b";
        assert_eq!(pick(src, Some("a"), &tabs, live).as_deref(), Some("b"));
        assert_eq!(pick(Path::new("/new"), None, &tabs, all), None);
    }

    #[test]
    fn only_the_launchers_home_folder_yields_to_the_last_space() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let (home, work, gone) = (
            dir.path().join("home"),
            dir.path().join("work"),
            dir.path().join("gone"),
        );
        std::fs::create_dir(&home)?;
        std::fs::create_dir(&work)?;
        let saved = [home.clone(), work.clone(), gone.clone()];
        let target =
            |folder: &Path, last: Option<&Path>| launch_target(folder, Some(&home), last, &saved);
        // The launcher passes home: the last open space wins.
        assert_eq!(target(&home, Some(&work)), work);
        // A folder the user named opens as asked.
        assert_eq!(target(&work, Some(&home)), work);
        // Nothing saved, an unsaved or a vanished last space: home.
        assert_eq!(target(&home, None), home);
        assert_eq!(target(&home, Some(&gone)), home);
        assert_eq!(target(&home, Some(&dir.path().join("other"))), home);
        assert_eq!(launch_target(&home, None, Some(&work), &saved), home);
        Ok(())
    }

    #[test]
    fn a_launch_saves_and_returns_the_space_it_opens() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("root");
        let (home, work) = (dir.path().join("home"), dir.path().join("work"));
        for folder in [&root, &home, &work] {
            std::fs::create_dir(folder)?;
        }
        let work = work.canonicalize()?;
        // First launch from the launcher: home, which becomes a space.
        let first = launch_space(&root, &home, Some(&home))?;
        assert_eq!(first, home.canonicalize()?);
        launch_space(&root, &work, Some(&home))?;
        let mut saved = state::load(&root);
        saved.space = Some(work.clone());
        state::write(&root, &state::encode(&saved)?)?;
        assert_eq!(launch_space(&root, &home, Some(&home))?, work);
        assert_eq!(
            launch_space(&root, &home.join("../home"), Some(&home))?,
            work
        );
        Ok(())
    }

    #[test]
    fn a_message_reaches_the_window() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let message = Message::Folder("/src".into());
        // A socket left by a window that died is taken over.
        drop(UnixListener::bind(root.path().join(SOCKET))?);
        assert!(!send(root.path(), &message));
        let inbox = listen(root.path()).expect("listening");
        assert!(send(root.path(), &message));
        assert_eq!(inbox.recv_blocking()?, message);
        assert!(listen(root.path()).is_none());
        Ok(())
    }
}
