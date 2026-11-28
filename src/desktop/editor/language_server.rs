//! UI integration for the owned document, with coalesced synchronization and stale-result rejection.
use super::{
    CodeEditor, EditorEvent,
    core::{
        Rope, annotations::Diagnostics, buffer::Change, document::Journal, lsp::Client,
        positions::*,
    },
    downloads::{self, Tool},
    formatter::{Formatter, changed_span},
};
use anyhow::{Result, bail};
use gpui::{Context, Window};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, Weak},
    time::Duration,
};
#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub program: String,
    pub args: Vec<String>,
    pub root_uri: String,
    pub document_uri: String,
    pub language_id: String,
    pub initialization_options: Value,
    pub timeout: Duration,
    pub debounce: Duration,
    pub max_document_bytes: usize,
    pub accept_unversioned_diagnostics: bool,
    pub(crate) install: Option<&'static Tool>,
}
impl ServerConfig {
    pub fn new(
        program: impl Into<String>,
        root_uri: impl Into<String>,
        document_uri: impl Into<String>,
        language_id: impl Into<String>,
    ) -> Self {
        Self {
            program: program.into(),
            args: vec![],
            root_uri: root_uri.into(),
            document_uri: document_uri.into(),
            language_id: language_id.into(),
            initialization_options: Value::Null,
            timeout: Duration::from_secs(10),
            debounce: Duration::from_millis(60),
            max_document_bytes: 4 * 1024 * 1024,
            accept_unversioned_diagnostics: true,
            install: None,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerStatus {
    Disabled,
    Installing,
    Starting,
    Ready,
    Failed(String),
    Stopped,
}
struct Document {
    text: Rope,
    revision: u64,
    journal: Journal,
}
struct Synced {
    revision: u64,
    text: Rope,
    opened: bool,
}
/// One running server, shared by every editor with the same program and
/// project root; the last editor to close it stops it.
struct Server {
    client: Client,
    capabilities: Value,
    incremental: bool,
}
/// Program, arguments, and the project root (empty for a server that
/// serves several roots).
type Key = (String, Vec<String>, String);
type Slot = Arc<Mutex<Weak<Server>>>;
static SERVERS: LazyLock<Mutex<HashMap<Key, Slot>>> = LazyLock::new(Default::default);
/// How long a server keeps running after its last document closes, so
/// reopening a file does not start and index the project again.
const LINGER: Duration = Duration::from_secs(120);
/// The running server for `config`, started if there is none. Blocks while
/// it starts, so run it off the UI thread.
fn shared(config: &ServerConfig) -> Result<Arc<Server>> {
    let (program, args) = (config.program.clone(), config.args.clone());
    let alive = |slot: &Slot| {
        slot.lock()
            .ok()
            .and_then(|s| s.upgrade())
            .filter(|s| s.client.failure().is_none())
    };
    let (any_root, this_root) = {
        let mut servers = SERVERS.lock().unwrap();
        // A slot held while its server starts is kept, never waited on, so
        // one slow start does not stall every other file opening.
        servers.retain(|_, slot| {
            Arc::strong_count(slot) > 1
                || slot.try_lock().map_or(true, |s| {
                    s.upgrade().is_some_and(|s| s.client.failure().is_none())
                })
        });
        let any_root = servers
            .get(&(program.clone(), args.clone(), String::new()))
            .cloned();
        let this_root = servers
            .entry((program.clone(), args.clone(), config.root_uri.clone()))
            .or_default()
            .clone();
        (any_root, this_root)
    };
    // One server for every project, when it supports several.
    if let Some(server) = any_root.as_ref().and_then(alive)
        && (server.client.serves(&config.root_uri)
            || server.client.add_folder(&config.root_uri).is_ok())
    {
        return Ok(server);
    }
    // Held while starting, so two editors opening at once start one server.
    let mut slot = this_root.lock().unwrap();
    if let Some(server) = slot.upgrade()
        && server.client.failure().is_none()
    {
        return Ok(server);
    }
    // Below the window's priority, so indexing never slows typing.
    let (command, arguments) = match nice() {
        Some(nice) => {
            let mut arguments = vec!["-n".to_owned(), "10".to_owned(), program.clone()];
            arguments.extend(args.iter().cloned());
            (nice, arguments)
        }
        None => (program.clone(), args.clone()),
    };
    let (client, _) = Client::spawn(&command, &arguments, config.timeout)?;
    let capabilities =
        client.initialize(&config.root_uri, config.initialization_options.clone())?;
    let sync = capabilities.pointer("/capabilities/textDocumentSync");
    let incremental = sync.and_then(|s| {
        s.as_u64()
            .or_else(|| s.get("change").and_then(Value::as_u64))
    }) == Some(2);
    let server = Arc::new(Server {
        client,
        capabilities,
        incremental,
    });
    *slot = Arc::downgrade(&server);
    drop(slot);
    let several = server
        .capabilities
        .pointer("/capabilities/workspace/workspaceFolders/supported")
        .and_then(Value::as_bool)
        == Some(true);
    if several {
        let slot = Slot::default();
        *slot.lock().unwrap() = Arc::downgrade(&server);
        SERVERS
            .lock()
            .unwrap()
            .insert((program, args, String::new()), slot);
    }
    Ok(server)
}
fn nice() -> Option<String> {
    static NICE: LazyLock<Option<String>> = LazyLock::new(|| {
        ["/usr/bin/nice", "/bin/nice"]
            .into_iter()
            .find(|p| std::path::Path::new(p).exists())
            .map(str::to_owned)
    });
    NICE.clone()
}
/// Keep `server` running for [`LINGER`] more; one thread drops them.
fn linger(server: Arc<Server>) {
    type Held = Vec<(std::time::Instant, Arc<Server>)>;
    static HELD: LazyLock<Mutex<Held>> = LazyLock::new(|| {
        let _ = std::thread::Builder::new()
            .name("editor-lsp-linger".into())
            .spawn(|| {
                loop {
                    std::thread::sleep(Duration::from_secs(10));
                    let now = std::time::Instant::now();
                    // Dropped outside the lock: the last handle kills the server.
                    let expired: Vec<_> = {
                        let mut held = HELD.lock().unwrap();
                        let (gone, kept) = std::mem::take(&mut *held)
                            .into_iter()
                            .partition(|(until, _)| *until <= now);
                        *held = kept;
                        gone
                    };
                    drop(expired);
                }
            });
        Mutex::default()
    });
    let mut held = HELD.lock().unwrap();
    held.retain(|(_, s)| !Arc::ptr_eq(s, &server));
    held.push((std::time::Instant::now() + LINGER, server));
}
#[derive(Clone)]
pub(crate) struct Session {
    client: Client,
    /// Keeps the shared server running while this document is open.
    _server: Arc<Server>,
    document: Arc<Mutex<Document>>,
    synced: Arc<Mutex<Synced>>,
    config: ServerConfig,
    incremental: bool,
}
impl Session {
    fn sync(&self) -> Result<(Rope, u64)> {
        let mut synced = self.synced.lock().unwrap();
        let (text, revision, journal) = {
            let d = self.document.lock().unwrap();
            (d.text.clone(), d.revision, d.journal.clone())
        };
        if text.len() > self.config.max_document_bytes {
            bail!("document exceeds LSP byte budget");
        }
        let version = i32::try_from(revision)
            .map_err(|_| anyhow::anyhow!("LSP document version exhausted"))?;
        if !synced.opened {
            self.client.notify("textDocument/didOpen",json!({"textDocument":{"uri":self.config.document_uri,"languageId":self.config.language_id,"version":version,"text":text.to_string()}}))?;
            synced.opened = true;
        } else if synced.revision != revision {
            let changes = if self.incremental {
                journal.changes(&synced.text, &text)
            } else {
                vec![lsp_types::TextDocumentContentChangeEvent {
                    range: None,
                    range_length: None,
                    text: text.to_string(),
                }]
            };
            self.client.notify("textDocument/didChange",json!({"textDocument":{"uri":self.config.document_uri,"version":version},"contentChanges":changes}))?;
        }
        synced.revision = revision;
        synced.text = text.clone();
        self.document.lock().unwrap().journal.discard_through(&text);
        Ok((text, revision))
    }
    pub(crate) fn document_uri(&self) -> &str {
        &self.config.document_uri
    }
    pub(crate) async fn request(
        &self,
        method: &str,
        params: Value,
        expected: u64,
        executor: gpui::BackgroundExecutor,
    ) -> Result<Value> {
        let session = self.clone();
        let (_, revision) = executor.spawn(async move { session.sync() }).await?;
        if revision != expected {
            bail!("obsolete request");
        }
        let request = self.client.begin_request(method, params)?;
        let value = futures_lite::future::race(request.receive(), async {
            executor.timer(self.config.timeout).await;
            Err(anyhow::anyhow!("LSP {method} timed out"))
        })
        .await?;
        if self.document.lock().unwrap().revision != expected {
            bail!("obsolete response");
        }
        Ok(value)
    }
}
pub(crate) struct LspState {
    document: Arc<Mutex<Document>>,
    session: Option<Session>,
    wake: async_channel::Sender<()>,
    capabilities: Value,
    config: ServerConfig,
}
/// The language server behind an editor, for the status bar.
#[derive(Clone, Debug, PartialEq)]
pub struct ServerInfo {
    /// The program's file name, as `rust-analyzer`.
    pub name: String,
    pub program: String,
    pub args: Vec<String>,
    pub root_uri: String,
    pub language_id: String,
    pub status: ServerStatus,
    /// The server's last lines on stderr, oldest first.
    pub log: Vec<String>,
    /// The running server's identity, while connected.
    pub process: Option<usize>,
}
impl ServerInfo {
    /// Whether both editors use one server: the same program for the same
    /// project, or one process serving both projects.
    pub fn same_server(&self, other: &ServerInfo) -> bool {
        self.program == other.program
            && self.args == other.args
            && (self.root_uri == other.root_uri
                || self.process.is_some() && self.process == other.process)
    }
}
impl Drop for LspState {
    /// Close the document; the server stops once no editor holds it.
    fn drop(&mut self) {
        if let Some(s) = &self.session {
            let uri = &s.config.document_uri;
            s.client.unwatch_document(uri);
            let _ = s
                .client
                .notify("textDocument/didClose", json!({"textDocument":{"uri":uri}}));
            linger(s._server.clone());
        }
    }
}
impl LspState {
    pub fn changed(&self, change: &Change, text: &Rope) {
        let mut d = self.document.lock().unwrap();
        d.journal
            .record(change.before.clone(), change.edits.clone());
        d.text = text.clone();
        d.revision = change.revision;
        let _ = self.wake.try_send(());
    }
}
impl CodeEditor {
    pub(crate) fn connect(&mut self, config: ServerConfig, cx: &mut Context<Self>) {
        let document = Arc::new(Mutex::new(Document {
            text: self.text().clone(),
            revision: self.revision(),
            journal: Default::default(),
        }));
        let (wake, changes) = async_channel::bounded(1);
        // Drops the old connection first, then its tasks, which would
        // otherwise report the old server's end over the new one.
        self.lsp = None;
        self.tasks.clear();
        self.lsp = Some(LspState {
            document: document.clone(),
            session: None,
            wake,
            capabilities: Value::Null,
            config: config.clone(),
        });
        let install = config.install;
        let status = install.map_or(ServerStatus::Starting, |_| ServerStatus::Installing);
        self.set_server_status(status, cx);
        self.tasks.push(cx.spawn(async move |this, cx| {
            if !installed(&this, install, cx).await {
                return;
            }
            let connection = cx
                .background_executor()
                .spawn(async move {
                    let server = shared(&config)?;
                    let client = server.client.clone();
                    let events = client.watch_document(&config.document_uri);
                    let (capabilities, incremental) =
                        (server.capabilities.clone(), server.incremental);
                    let session = Session {
                        client,
                        _server: server,
                        document,
                        synced: Arc::new(Mutex::new(Synced {
                            revision: 0,
                            text: Rope::new(),
                            opened: false,
                        })),
                        config,
                        incremental,
                    };
                    session.sync()?;
                    Ok::<_, anyhow::Error>((session, events, capabilities))
                })
                .await;
            let (session, events, capabilities) = match connection {
                Ok(v) => v,
                Err(e) => {
                    let _ = this.update(cx, |this, cx| {
                        this.set_server_status(ServerStatus::Failed(e.to_string()), cx)
                    });
                    return;
                }
            };
            if this
                .update(cx, |this, cx| {
                    if let Some(lsp) = &mut this.lsp {
                        lsp.session = Some(session.clone());
                        lsp.capabilities = capabilities;
                    }
                    this.set_server_status(ServerStatus::Ready, cx);
                })
                .is_err()
            {
                return;
            }
            let sync = session.clone();
            let task = this.update(cx, |_, cx| {
                cx.spawn(async move |this, cx| {
                    while changes.recv().await.is_ok() {
                        cx.background_executor().timer(sync.config.debounce).await;
                        while changes.try_recv().is_ok() {}
                        let s = sync.clone();
                        if let Err(e) = cx
                            .background_executor()
                            .spawn(async move { s.sync() })
                            .await
                        {
                            let _ = this.update(cx, |this, cx| {
                                this.set_server_status(ServerStatus::Failed(e.to_string()), cx)
                            });
                        }
                    }
                })
            });
            if let Ok(task) = task {
                let _ = this.update(cx, |this, _| this.tasks.push(task));
            }
            while events.recv().await.is_ok() {
                if let Some(error) = session.client.failure() {
                    let _ = this.update(cx, |this, cx| {
                        this.set_server_status(ServerStatus::Failed(error), cx)
                    });
                    break;
                }
                if let Some(params) = session
                    .client
                    .take_diagnostics(&session.config.document_uri)
                {
                    let (text, revision) = {
                        let d = session.document.lock().unwrap();
                        (d.text.clone(), d.revision)
                    };
                    if params
                        .version
                        .map_or(!session.config.accept_unversioned_diagnostics, |v| {
                            v as u64 != revision
                        })
                    {
                        continue;
                    }
                    let index = cx
                        .background_executor()
                        .spawn(async move { Diagnostics::new(&text, params.diagnostics) })
                        .await;
                    if this
                        .update(cx, |this, cx| {
                            if this.revision() == revision {
                                this.diagnostics = Arc::new(index);
                                this.clear_cache();
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }));
    }
    /// The server this editor uses, if it has one.
    pub fn server_info(&self) -> Option<ServerInfo> {
        let config = &self.lsp.as_ref()?.config;
        let name = std::path::Path::new(&config.program)
            .file_name()
            .map_or_else(
                || config.program.clone(),
                |n| n.to_string_lossy().into_owned(),
            );
        let session = self.lsp.as_ref().and_then(|l| l.session.as_ref());
        Some(ServerInfo {
            name,
            program: config.program.clone(),
            args: config.args.clone(),
            root_uri: config.root_uri.clone(),
            language_id: config.language_id.clone(),
            status: self.status.clone(),
            log: session.map(|s| s.client.stderr()).unwrap_or_default(),
            process: session.map(|s| Arc::as_ptr(&s._server) as usize),
        })
    }
    /// Stop the server for every editor using it; each shows it stopped.
    pub fn stop_server(&mut self, cx: &mut Context<Self>) {
        // The config stays, so the server can be started again.
        if let Some(s) = self.lsp.as_mut().and_then(|l| l.session.take()) {
            s.client.kill("stopped");
        }
        self.tasks.clear();
        self.diagnostics = Arc::default();
        self.clear_cache();
        self.set_server_status(ServerStatus::Stopped, cx);
    }
    /// Drop the server altogether, as when language servers are turned off.
    pub fn disconnect_server(&mut self, cx: &mut Context<Self>) {
        let Some(mut lsp) = self.lsp.take() else {
            return;
        };
        // Every file turns off together, so nothing is left to linger for.
        if let Some(s) = lsp.session.take() {
            s.client.kill("turned off");
        }
        self.tasks.clear();
        self.diagnostics = Arc::default();
        self.clear_cache();
        self.set_server_status(ServerStatus::Disabled, cx);
    }
    /// Start this editor's server again, stopping the running one first.
    pub fn restart_server(&mut self, cx: &mut Context<Self>) {
        let Some(config) = self.lsp.as_ref().map(|l| l.config.clone()) else {
            return;
        };
        if let Some(tool) = config.install {
            downloads::retry(tool);
        }
        if let Some(tool) = self.formatter.as_ref().and_then(|f| f.install) {
            downloads::retry(tool);
            self.set_formatter(self.formatter.clone(), cx);
        }
        if let Some(s) = self.lsp.as_ref().and_then(|l| l.session.as_ref()) {
            s.client.kill("restarted");
        }
        self.connect(config, cx);
    }
    fn set_server_status(&mut self, status: ServerStatus, cx: &mut Context<Self>) {
        self.status = status.clone();
        cx.emit(EditorEvent::ServerStatus(status));
        cx.notify();
    }
    pub fn did_save(&mut self, saved: Rope, cx: &mut Context<Self>) {
        let Some(lsp) = self.lsp.as_ref() else {
            return;
        };
        let (Some(s), Some(include_text)) = (lsp.session.clone(), save_options(&lsp.capabilities))
        else {
            return;
        };
        self.tasks.retain(|task| !task.is_ready());
        self.tasks.push(cx.spawn(async move |this, cx| {
            if let Err(e) = cx
                .background_executor()
                .spawn(async move {
                    s.sync()?;
                    let text = include_text.then(|| saved.to_string());
                    s.client.notify(
                        "textDocument/didSave",
                        save_params(&s.config.document_uri, text),
                    )
                })
                .await
            {
                let _ = this.update(cx, |this, cx| {
                    this.set_server_status(ServerStatus::Failed(e.to_string()), cx)
                });
            }
        }));
    }
    pub(crate) fn lost_programs(&self) -> (bool, bool) {
        let gone = |program: &std::path::Path| program.is_absolute() && !program.exists();
        let formatter = self
            .formatter
            .as_ref()
            .is_some_and(|f| f.install.is_none() && gone(&f.program));
        let server = !matches!(self.status, ServerStatus::Installing)
            && self
                .lsp
                .as_ref()
                .is_some_and(|l| gone(std::path::Path::new(&l.config.program)));
        (formatter, server)
    }
    pub fn can_format(&self) -> bool {
        self.ready_formatter().is_some() || self.server_formats()
    }
    fn server_formats(&self) -> bool {
        self.lsp.as_ref().is_some_and(|l| {
            l.session.is_some()
                && l.capabilities
                    .pointer("/capabilities/documentFormattingProvider")
                    .is_some_and(|p| p.as_bool() != Some(false))
        })
    }
    fn ready_formatter(&self) -> Option<Formatter> {
        self.formatter.clone().filter(|f| f.install.is_none())
    }
    pub fn set_formatter(&mut self, formatter: Option<Formatter>, cx: &mut Context<Self>) {
        self.formatter = formatter.clone();
        self.formatter_task = None;
        let Some((formatter, tool)) = formatter.and_then(|f| Some((f.clone(), f.install?))) else {
            return;
        };
        self.formatter_task = Some(cx.spawn(async move |this, cx| {
            let installed = cx
                .background_executor()
                .spawn(async move { downloads::install(tool) })
                .await;
            let _ = this.update(cx, |this, cx| match installed {
                Ok(program) => {
                    this.formatter = Some(formatter.installed(program));
                    cx.notify();
                }
                Err(error) => {
                    let error = format!("{} download failed: {error:#}", tool.label);
                    cx.emit(EditorEvent::Formatted(Some(error)));
                }
            });
        }));
    }
    fn format_with(
        &mut self,
        formatter: Formatter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Task<bool> {
        let (text, revision) = (self.text().clone(), self.revision());
        cx.spawn_in(window, async move |this, cx| {
            let formatted = cx
                .background_executor()
                .spawn(async move {
                    let old = text.to_string();
                    formatter.run(&old).map(|new| (old, new))
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                let (old, new) = match formatted {
                    Ok(texts) => texts,
                    Err(error) => {
                        cx.emit(EditorEvent::Formatted(Some(format!("{error:#}"))));
                        return false;
                    }
                };
                cx.emit(EditorEvent::Formatted(None));
                if this.options.read_only || this.revision() != revision {
                    return false;
                }
                let (from, to) = changed_span(&old, &new);
                if from.is_empty() && to.is_empty() {
                    return true;
                }
                match this.buffer.apply(vec![(from, new[to].to_owned())]) {
                    Ok(change) => {
                        this.changed(change, window, cx);
                        true
                    }
                    Err(_) => false,
                }
            })
            .unwrap_or(false)
        })
    }
    /// Format the document through its formatter or server, as one undo
    /// step. Resolves true once formatted; false with neither, a failure, or
    /// an edit made meanwhile.
    pub fn format(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Task<bool> {
        if let Some(formatter) = self.ready_formatter() {
            return self.format_with(formatter, window, cx);
        }
        let session = self.lsp.as_ref().and_then(|l| l.session.clone());
        let (Some(s), true) = (session, self.server_formats()) else {
            return gpui::Task::ready(false);
        };
        let revision = self.revision();
        let params = json!({
            "textDocument": {"uri": s.config.document_uri},
            "options": {
                "tabSize": self.options.tab_size,
                "insertSpaces": !self.options.hard_tabs,
                "trimTrailingWhitespace": true,
                "insertFinalNewline": true,
            },
        });
        cx.spawn_in(window, async move |this, cx| {
            let executor = cx.background_executor().clone();
            let Ok(value) = s
                .request("textDocument/formatting", params, revision, executor)
                .await
            else {
                return false;
            };
            let edits = serde_json::from_value::<Option<Vec<lsp_types::TextEdit>>>(value)
                .ok()
                .flatten()
                .unwrap_or_default();
            this.update_in(cx, |this, window, cx| {
                this.revision() == revision
                    && (edits.is_empty() || this.apply_lsp_edits(edits, window, cx).is_ok())
            })
            .unwrap_or(false)
        })
    }
    pub(crate) fn request_completion(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self
            .lsp
            .as_ref()
            .filter(|l| {
                l.capabilities
                    .pointer("/capabilities/completionProvider")
                    .is_some()
            })
            .and_then(|l| l.session.clone())
        else {
            return;
        };
        let revision = self.revision();
        let byte = self.buffer.primary().head;
        let position = byte_to_utf16(self.text(), byte);
        let mut start = byte;
        while start > 0 {
            let prev = self.buffer.previous_grapheme(start);
            let piece = self.text().slice(prev..start).to_string();
            if !piece.chars().all(|c| c.is_alphanumeric() || c == '_') {
                break;
            }
            start = prev;
        }
        self.completion_task=Some(cx.spawn(async move |this,cx| {
            cx.background_executor().timer(Duration::from_millis(80)).await;
            if this.update(cx,|this,_|this.revision()!=revision).unwrap_or(true) {return;}
            let result=s.request("textDocument/completion",json!({"textDocument":{"uri":s.config.document_uri},"position":position,"context":{"triggerKind":1}}),revision,cx.background_executor().clone()).await;
            if let Ok(value)=result {
                let items=cx.background_executor().spawn(async move {
                    let response=serde_json::from_value::<Option<lsp_types::CompletionResponse>>(value).ok().flatten();
                    let mut items=match response {Some(lsp_types::CompletionResponse::Array(items))=>items,Some(lsp_types::CompletionResponse::List(list))=>list.items,None=>vec![]};items.truncate(2048);items
                }).await;
                let _=this.update(cx,|this,cx|{if this.revision()==revision && this.buffer.primary().head==byte {this.completions=items;this.completion_index=0;this.completion_revision=revision;this.completion_start=start;cx.notify();}});
            }
        }));
    }
    pub fn present_completions(
        &mut self,
        start: usize,
        items: Vec<lsp_types::CompletionItem>,
        cx: &mut Context<Self>,
    ) {
        self.completions = items.into_iter().take(2048).collect();
        self.completion_index = 0;
        self.completion_start = start.min(self.buffer.primary().head);
        self.completion_revision = self.revision();
        cx.notify();
    }
    pub(crate) fn accept_completion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.completion_revision != self.revision() {
            self.completions.clear();
            return;
        }
        let Some(item) = self.completions.get(self.completion_index).cloned() else {
            return;
        };
        let main = match item.text_edit {
            Some(lsp_types::CompletionTextEdit::Edit(e)) => e,
            Some(lsp_types::CompletionTextEdit::InsertAndReplace(e)) => lsp_types::TextEdit {
                range: e.replace,
                new_text: e.new_text,
            },
            None => lsp_types::TextEdit {
                range: lsp_types::Range::new(
                    byte_to_utf16(self.text(), self.completion_start),
                    byte_to_utf16(self.text(), self.buffer.primary().head),
                ),
                new_text: item.insert_text.unwrap_or(item.label),
            },
        };
        let mut edits = item.additional_text_edits.unwrap_or_default();
        edits.push(main);
        let _ = self.apply_lsp_edits(edits, window, cx);
        self.completions.clear();
    }
    pub(crate) fn session(&self) -> Option<Session> {
        self.lsp.as_ref().and_then(|l| l.session.clone())
    }
    pub(crate) fn can_navigate(&self) -> bool {
        self.lsp.as_ref().is_some_and(|l| l.session.is_some())
    }
    pub(crate) fn project_uri(&self) -> Option<&str> {
        Some(&self.lsp.as_ref()?.config.root_uri)
    }
}
async fn installed(
    this: &gpui::WeakEntity<CodeEditor>,
    tool: Option<&'static Tool>,
    cx: &mut gpui::AsyncApp,
) -> bool {
    let Some(tool) = tool else {
        return true;
    };
    let result = cx
        .background_executor()
        .spawn(async move { downloads::install(tool) })
        .await;
    let status = match result {
        Ok(_) => ServerStatus::Starting,
        Err(error) => ServerStatus::Failed(format!("Download failed: {error:#}")),
    };
    let ready = status == ServerStatus::Starting;
    this.update(cx, |this, cx| this.set_server_status(status, cx))
        .is_ok()
        && ready
}
fn save_options(capabilities: &Value) -> Option<bool> {
    match capabilities.pointer("/capabilities/textDocumentSync/save")? {
        Value::Bool(wanted) => wanted.then_some(false),
        Value::Object(options) => Some(
            options
                .get("includeText")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        ),
        _ => None,
    }
}
fn save_params(uri: &str, text: Option<String>) -> Value {
    match text {
        Some(text) => json!({"textDocument":{"uri":uri},"text":text}),
        None => json!({"textDocument":{"uri":uri}}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(root: &str, file: &str) -> ServerConfig {
        let fixture = format!(
            "{}/src/desktop/editor/core/tests/fixtures/server.py",
            env!("CARGO_MANIFEST_DIR")
        );
        let mut config = ServerConfig::new("python3", root, file, "rust");
        // A per-test argument keeps tests running at once from sharing.
        config.args = vec!["-u".into(), fixture, root.into()];
        config
    }

    #[test]
    fn did_save_follows_the_save_capability() {
        let caps = |sync: Value| json!({"capabilities":{"textDocumentSync":sync}});
        assert_eq!(save_options(&caps(json!(1))), None);
        assert_eq!(save_options(&caps(json!({"change":1}))), None);
        assert_eq!(save_options(&caps(json!({"save":false}))), None);
        assert_eq!(save_options(&caps(json!({"save":true}))), Some(false));
        assert_eq!(save_options(&caps(json!({"save":{}}))), Some(false));
        assert_eq!(
            save_options(&caps(json!({"save":{"includeText":true}}))),
            Some(true)
        );
        assert_eq!(save_options(&Value::Null), None);
    }

    #[test]
    fn did_save_carries_text_only_when_asked() {
        assert_eq!(
            save_params("file:///a.rs", None),
            json!({"textDocument":{"uri":"file:///a.rs"}})
        );
        assert_eq!(
            save_params("file:///a.rs", Some("x".into())),
            json!({"textDocument":{"uri":"file:///a.rs"},"text":"x"})
        );
    }

    #[test]
    fn files_and_projects_share_one_server() {
        let a = shared(&config("file:///tmp/share-a", "file:///tmp/share-a/x.rs")).unwrap();
        let b = shared(&config("file:///tmp/share-a", "file:///tmp/share-a/y.rs")).unwrap();
        assert!(Arc::ptr_eq(&a, &b), "a second file reuses the server");
        // The fixture serves several folders, so another project joins it.
        let mut other = config("file:///tmp/share-b", "file:///tmp/share-b/z.rs");
        other.args = config("file:///tmp/share-a", "").args;
        let c = shared(&other).unwrap();
        assert!(Arc::ptr_eq(&a, &c));
        assert!(c.client.serves("file:///tmp/share-b"));
        let edits = c
            .client
            .request(
                "textDocument/formatting",
                json!({"textDocument":{"uri":"file:///tmp/share-a/x.rs"},"options":{"tabSize":2,"insertSpaces":true}}),
            )
            .unwrap();
        assert_eq!(edits[0]["newText"], "  ");
    }
}
