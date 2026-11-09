//! Bounded stdio transport with blocking and cancellable asynchronous request handles.
use anyhow::{Context, Result, anyhow, bail};
use lsp_types::PublishDiagnosticsParams;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};

const MAX_FRAME: usize = 16 * 1024 * 1024;
const MAX_HEADER: usize = 8192;
enum Reply {
    Blocking(mpsc::SyncSender<Result<Value>>),
    Async(async_channel::Sender<Result<Value>>),
}
impl Reply {
    fn try_send(&self, value: Result<Value>) -> std::result::Result<(), ()> {
        match self {
            Self::Blocking(tx) => tx.try_send(value).map_err(|_| ()),
            Self::Async(tx) => tx.try_send(value).map_err(|_| ()),
        }
    }
}
/// Owns one asynchronous request slot. Dropping it removes the slot and sends cancellation.
/// Use your executor's timer to bound `receive`; no worker thread blocks while awaiting it.
pub struct Request {
    id: u64,
    inner: Weak<Inner>,
    receiver: async_channel::Receiver<Result<Value>>,
}
impl Request {
    pub async fn receive(&self) -> Result<Value> {
        self.receiver
            .recv()
            .await
            .map_err(|_| anyhow!("LSP response channel closed"))?
    }
}
impl Drop for Request {
    fn drop(&mut self) {
        if let Some(inner) = self.inner.upgrade()
            && inner.pending.lock().unwrap().remove(&self.id).is_some()
        {
            let _ = inner.outgoing.try_send(
                json!({"jsonrpc":"2.0","method":"$/cancelRequest","params":{"id":self.id}}),
            );
        }
    }
}

/// Strict byte-counted framing with bounded headers and payloads.
pub fn read_frame(reader: &mut impl BufRead) -> Result<Option<Value>> {
    let mut length = None;
    let mut total = 0;
    loop {
        let mut line = Vec::new();
        let n = reader
            .take((MAX_HEADER + 1) as u64)
            .read_until(b'\n', &mut line)?;
        if n == 0 {
            if total == 0 {
                return Ok(None);
            }
            bail!("EOF within LSP header");
        }
        total += n;
        if total > MAX_HEADER {
            bail!("LSP header exceeds {MAX_HEADER} bytes");
        }
        if line == b"\r\n" || line == b"\n" {
            break;
        }
        let header = std::str::from_utf8(&line)?;
        let (key, value) = header.split_once(':').context("malformed LSP header")?;
        if key.eq_ignore_ascii_case("content-length") {
            if length.is_some() {
                bail!("duplicate Content-Length");
            }
            length = Some(value.trim().parse::<usize>()?);
        }
    }
    let length = length.context("missing Content-Length")?;
    if length > MAX_FRAME {
        bail!("LSP frame exceeds {MAX_FRAME} bytes");
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    Ok(Some(serde_json::from_slice(&body)?))
}
pub fn write_frame(writer: &mut impl Write, value: &Value) -> Result<()> {
    let body = serde_json::to_vec(value)?;
    if body.len() > MAX_FRAME {
        bail!("outgoing LSP frame exceeds {MAX_FRAME} bytes");
    }
    write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
    writer.write_all(&body)?;
    writer.flush()?;
    Ok(())
}

struct Inner {
    child: Mutex<Option<Child>>,
    outgoing: mpsc::SyncSender<Value>,
    pending: Mutex<HashMap<u64, Reply>>,
    diagnostics: Mutex<HashMap<String, PublishDiagnosticsParams>>,
    wake: async_channel::Sender<()>,
    next: AtomicU64,
    failure: Mutex<Option<String>>,
    document_uri: Mutex<Option<String>>,
}
impl Inner {
    fn fail(&self, error: String) {
        *self.failure.lock().unwrap() = Some(error.clone());
        for (_, tx) in self.pending.lock().unwrap().drain() {
            let _ = tx.try_send(Err(anyhow!(error.clone())));
        }
        let _ = self.wake.try_send(());
    }
}
impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.get_mut().ok().and_then(Option::take) {
            let _ = child.kill();
            // Reaping a slow process must not hold up the last UI handle's destructor.
            let slot = Arc::new(Mutex::new(Some(child)));
            let worker = slot.clone();
            if std::thread::Builder::new()
                .name("editor-lsp-reap".into())
                .spawn(move || {
                    if let Some(mut child) = worker.lock().unwrap().take() {
                        let _ = child.wait();
                    }
                })
                .is_err()
            {
                // Resource exhaustion fallback: never intentionally leave a zombie.
                if let Some(mut child) = slot.lock().unwrap().take() {
                    let _ = child.wait();
                }
            }
        }
    }
}
/// Cloneable handle; the final handle kills and reaps the child.
/// stdout is protocol-only; stderr goes to the parent's stderr, never an unread pipe.
#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
    timeout: Duration,
}
impl Client {
    pub fn spawn(
        program: &str,
        args: &[String],
        timeout: Duration,
    ) -> Result<(Self, async_channel::Receiver<()>)> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .with_context(|| format!("starting language server {program}"))?;
        let stdin = child.stdin.take().context("missing child stdin")?;
        let stdout = child.stdout.take().context("missing child stdout")?;
        let (tx, rx) = mpsc::sync_channel(64);
        let (wake, events) = async_channel::bounded(1);
        let inner = Arc::new(Inner {
            child: Mutex::new(Some(child)),
            outgoing: tx,
            pending: Mutex::new(HashMap::new()),
            diagnostics: Mutex::new(HashMap::new()),
            wake,
            next: AtomicU64::new(1),
            failure: Mutex::new(None),
            document_uri: Mutex::new(None),
        });
        let weak = Arc::downgrade(&inner);
        std::thread::Builder::new()
            .name("editor-lsp-write".into())
            .spawn(move || {
                let mut stdin = stdin;
                while let Ok(value) = rx.recv() {
                    if let Err(e) = write_frame(&mut stdin, &value) {
                        if let Some(inner) = weak.upgrade() {
                            inner.fail(e.to_string());
                        }
                        break;
                    }
                }
            })?;
        let weak = Arc::downgrade(&inner);
        std::thread::Builder::new()
            .name("editor-lsp-read".into())
            .spawn(move || read_loop(weak, BufReader::new(stdout)))?;
        Ok((Self { inner, timeout }, events))
    }
    fn send(&self, value: Value) -> Result<()> {
        if let Some(e) = self.inner.failure.lock().unwrap().as_ref() {
            bail!("language server disconnected: {e}");
        }
        self.inner
            .outgoing
            .try_send(value)
            .map_err(|e| anyhow!("LSP outgoing queue unavailable: {e}"))
    }
    pub fn notify(&self, method: &str, params: Value) -> Result<()> {
        self.send(json!({"jsonrpc":"2.0","method":method,"params":params}))
    }
    pub fn pending_requests(&self) -> usize {
        self.inner.pending.lock().unwrap().len()
    }
    pub fn begin_request(&self, method: &str, params: Value) -> Result<Request> {
        let id = self.inner.next.fetch_add(1, Ordering::Relaxed);
        let (tx, receiver) = async_channel::bounded(1);
        {
            let mut pending = self.inner.pending.lock().unwrap();
            if pending.len() >= 64 {
                bail!("too many in-flight LSP requests");
            }
            pending.insert(id, Reply::Async(tx));
        }
        let request = Request {
            id,
            inner: Arc::downgrade(&self.inner),
            receiver,
        };
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        Ok(request)
    }
    pub fn request(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.inner.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::sync_channel(1);
        {
            let mut pending = self.inner.pending.lock().unwrap();
            if pending.len() >= 64 {
                bail!("too many in-flight LSP requests");
            }
            pending.insert(id, Reply::Blocking(tx));
        }
        if let Err(e) = self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
        {
            self.inner.pending.lock().unwrap().remove(&id);
            return Err(e);
        }
        match rx.recv_timeout(self.timeout) {
            Ok(result) => result,
            Err(e) => {
                self.inner.pending.lock().unwrap().remove(&id);
                let _ = self.notify("$/cancelRequest", json!({"id":id}));
                Err(anyhow!("LSP {method}: {e}"))
            }
        }
    }
    pub fn initialize(&self, root_uri: &str, options: Value) -> Result<Value> {
        let result = self.request(
            "initialize",
            json!({
                "processId":std::process::id(),"rootUri":root_uri,"initializationOptions":options,
                "capabilities":{
                    "general":{"positionEncodings":["utf-16"]},
                    "workspace":{"configuration":true},
                    "textDocument":{
                        "synchronization":{"didSave":true},
                        "publishDiagnostics":{"versionSupport":true},
                        "completion":{"completionItem":{"snippetSupport":false}},
                        "hover":{"contentFormat":["markdown","plaintext"]},
                        "definition":{"linkSupport":true}
                    }
                }
            }),
        )?;
        let encoding = result
            .pointer("/capabilities/positionEncoding")
            .and_then(Value::as_str)
            .unwrap_or("utf-16");
        if encoding != "utf-16" {
            bail!("server selected unsupported encoding {encoding}");
        }
        self.notify("initialized", json!({}))?;
        Ok(result)
    }
    /// At most one latest publication per URI. The integration drains it on wake.
    pub fn watch_document(&self, uri: &str) {
        *self.inner.document_uri.lock().unwrap() = Some(uri.to_owned());
        self.inner.diagnostics.lock().unwrap().clear();
    }
    pub fn take_diagnostics(&self, uri: &str) -> Option<PublishDiagnosticsParams> {
        self.inner.diagnostics.lock().unwrap().remove(uri)
    }
    pub fn failure(&self) -> Option<String> {
        self.inner.failure.lock().unwrap().clone()
    }
    /// Run away from the UI thread. Drop remains a kill/reap fallback.
    pub fn shutdown(&self) -> Result<()> {
        self.request("shutdown", Value::Null)?;
        self.notify("exit", Value::Null)
    }
}
fn read_loop(weak: Weak<Inner>, mut reader: impl BufRead) {
    loop {
        let value = match read_frame(&mut reader) {
            Ok(Some(v)) => v,
            result => {
                if let Some(inner) = weak.upgrade() {
                    inner.fail(match result {
                        Ok(None) => "EOF".into(),
                        Err(e) => e.to_string(),
                        _ => unreachable!(),
                    });
                }
                break;
            }
        };
        let Some(inner) = weak.upgrade() else {
            break;
        };
        if let Some(method) = value.get("method").and_then(Value::as_str) {
            if let Some(id) = value.get("id") {
                let response = match method {
                    "workspace/configuration" => {
                        let n = value
                            .pointer("/params/items")
                            .and_then(Value::as_array)
                            .map_or(0, Vec::len);
                        json!({"jsonrpc":"2.0","id":id,"result":vec![Value::Null;n]})
                    }
                    "client/registerCapability"
                    | "client/unregisterCapability"
                    | "window/workDoneProgress/create" => {
                        json!({"jsonrpc":"2.0","id":id,"result":null})
                    }
                    "workspace/applyEdit" => {
                        json!({"jsonrpc":"2.0","id":id,"result":{"applied":false,"failureReason":"host must explicitly apply workspace edits"}})
                    }
                    _ => {
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"unsupported client method"}})
                    }
                };
                if inner.outgoing.try_send(response).is_err() {
                    inner.fail("outgoing queue saturated replying to server".into());
                    break;
                }
            } else if method == "textDocument/publishDiagnostics"
                && let Ok(mut params) =
                    serde_json::from_value::<PublishDiagnosticsParams>(value["params"].clone())
            {
                if inner
                    .document_uri
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|uri| uri != params.uri.as_str())
                {
                    continue;
                }
                params.diagnostics.truncate(4096);
                let mut pending = inner.diagnostics.lock().unwrap();
                // Bound URI retention even if a server reports unrelated workspace files.
                if pending.len() < 4 || pending.contains_key(params.uri.as_str()) {
                    pending.insert(params.uri.as_str().to_owned(), params);
                }
                let _ = inner.wake.try_send(());
            }
        } else if let Some(id) = value.get("id").and_then(Value::as_u64)
            && let Some(tx) = inner.pending.lock().unwrap().remove(&id)
        {
            let result = if let Some(error) = value.get("error") {
                Err(anyhow!("server error: {error}"))
            } else {
                Ok(value.get("result").cloned().unwrap_or(Value::Null))
            };
            let _ = tx.try_send(result);
        }
    }
}
