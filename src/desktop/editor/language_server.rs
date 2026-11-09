//! UI integration for the owned document, with coalesced synchronization and stale-result rejection.
use super::{
    CodeEditor, EditorEvent,
    core::{
        Rope, annotations::Diagnostics, buffer::Change, document::Journal, lsp::Client,
        positions::*,
    },
};
use anyhow::{Result, bail};
use gpui::{Context, Window};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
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
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerStatus {
    Disabled,
    Starting,
    Ready,
    Failed(String),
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
#[derive(Clone)]
struct Session {
    client: Client,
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
    async fn request(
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
        self.lsp = Some(LspState {
            document: document.clone(),
            session: None,
            wake,
            capabilities: Value::Null,
        });
        self.set_server_status(ServerStatus::Starting, cx);
        self.tasks.retain(|task| !task.is_ready());
        self.tasks.push(cx.spawn(async move |this, cx| {
            let connection = cx
                .background_executor()
                .spawn(async move {
                    let (client, events) =
                        Client::spawn(&config.program, &config.args, config.timeout)?;
                    client.watch_document(&config.document_uri);
                    let capabilities = client
                        .initialize(&config.root_uri, config.initialization_options.clone())?;
                    let sync = capabilities.pointer("/capabilities/textDocumentSync");
                    let incremental = sync.and_then(|s| {
                        s.as_u64()
                            .or_else(|| s.get("change").and_then(Value::as_u64))
                    }) == Some(2);
                    let session = Session {
                        client,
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
    fn set_server_status(&mut self, status: ServerStatus, cx: &mut Context<Self>) {
        self.status = status.clone();
        cx.emit(EditorEvent::ServerStatus(status));
        cx.notify();
    }
    pub fn did_save(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.lsp.as_ref().and_then(|l| l.session.clone()) else {
            return;
        };
        self.tasks.retain(|task| !task.is_ready());
        self.tasks.push(cx.spawn(async move |this, cx| {
            if let Err(e) = cx
                .background_executor()
                .spawn(async move {
                    s.sync()?;
                    s.client.notify(
                        "textDocument/didSave",
                        json!({"textDocument":{"uri":s.config.document_uri}}),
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
    pub(crate) fn request_hover(&mut self, byte: usize, cx: &mut Context<Self>) {
        if self.hover_byte == Some(byte) {
            return;
        }
        self.hover_byte = Some(byte);
        self.hover_task = None;
        self.hover = None;
        let diagnostics = self.diagnostics.query(byte..byte.saturating_add(1));
        if !diagnostics.is_empty() {
            self.hover = Some(
                diagnostics
                    .iter()
                    .map(|d| d.message.as_str())
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
            cx.notify();
            return;
        }
        let Some(s) = self.lsp.as_ref().and_then(|l| l.session.clone()) else {
            return;
        };
        let revision = self.revision();
        let position = byte_to_utf16(self.text(), byte);
        self.hover_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            if this
                .update(cx, |this, _| this.revision() != revision)
                .unwrap_or(true)
            {
                return;
            }
            let result = s
                .request(
                    "textDocument/hover",
                    json!({"textDocument":{"uri":s.config.document_uri},"position":position}),
                    revision,
                    cx.background_executor().clone(),
                )
                .await;
            if let Ok(value) = result {
                let hover = serde_json::from_value::<Option<lsp_types::Hover>>(value)
                    .ok()
                    .flatten();
                let text = hover.map(|h| match h.contents {
                    lsp_types::HoverContents::Markup(m) => m.value,
                    lsp_types::HoverContents::Scalar(s) => marked(s),
                    lsp_types::HoverContents::Array(a) => {
                        a.into_iter().map(marked).collect::<Vec<_>>().join("\n")
                    }
                });
                let _ = this.update(cx, |this, cx| {
                    if this.revision() == revision && this.hover_byte == Some(byte) {
                        this.hover = text;
                        cx.notify();
                    }
                });
            }
        }));
    }
    pub fn request_definition(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.lsp.as_ref().and_then(|l| l.session.clone()) else {
            return;
        };
        let revision = self.revision();
        let position = byte_to_utf16(self.text(), self.buffer.primary().head);
        self.tasks.retain(|task| !task.is_ready());
        self.tasks.push(cx.spawn(async move |this, cx| {
            let result = s
                .request(
                    "textDocument/definition",
                    json!({"textDocument":{"uri":s.config.document_uri},"position":position}),
                    revision,
                    cx.background_executor().clone(),
                )
                .await;
            if let Ok(value) = result {
                let response =
                    serde_json::from_value::<Option<lsp_types::GotoDefinitionResponse>>(value)
                        .ok()
                        .flatten();
                let links = match response {
                    Some(lsp_types::GotoDefinitionResponse::Link(l)) => l,
                    Some(lsp_types::GotoDefinitionResponse::Scalar(l)) => vec![link(l)],
                    Some(lsp_types::GotoDefinitionResponse::Array(l)) => {
                        l.into_iter().map(link).collect()
                    }
                    None => vec![],
                };
                let _ = this.update(cx, |this, cx| {
                    if this.revision() == revision {
                        cx.emit(EditorEvent::Definition(links));
                    }
                });
            }
        }));
    }
}
fn link(l: lsp_types::Location) -> lsp_types::LocationLink {
    lsp_types::LocationLink {
        origin_selection_range: None,
        target_uri: l.uri,
        target_range: l.range,
        target_selection_range: l.range,
    }
}
fn marked(s: lsp_types::MarkedString) -> String {
    match s {
        lsp_types::MarkedString::String(s) => s,
        lsp_types::MarkedString::LanguageString(s) => s.value,
    }
}
