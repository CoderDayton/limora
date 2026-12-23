use lru::LruCache;
use ropey::{LineType, Rope};
use std::{
    collections::{BTreeMap, HashMap},
    num::NonZeroUsize,
    ops::Range,
    sync::{Arc, OnceLock},
};
use syntect::parsing::{ParseState, ScopeStack, SyntaxSet};

/// Semantic categories; themes are resolved at paint time, never cached as colors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Token {
    Plain,
    Comment,
    String,
    Number,
    Keyword,
    Function,
    Type,
    Constant,
    Operator,
    Heading,
    Strong,
    Emphasis,
    Code,
    Link,
    /// Markup's own marks (`**`, backticks, brackets), drawn quietly.
    Punctuation,
    /// Element names and keys: HTML tags, YAML and TOML keys.
    Tag,
    Attribute,
    /// Lines a diff adds or removes.
    Inserted,
    Deleted,
}

impl Token {
    /// Drawn bold.
    pub fn bold(self) -> bool {
        matches!(self, Token::Heading | Token::Strong)
    }
    /// Drawn italic.
    pub fn italic(self) -> bool {
        matches!(self, Token::Emphasis)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub bytes: Range<usize>,
    pub token: Token,
}
#[derive(Clone, Debug)]
pub struct Limits {
    pub cached_lines: usize,
    pub cached_run_bytes: usize,
    pub checkpoints: usize,
    pub checkpoint_stride: usize,
    pub max_line_bytes: usize,
    pub max_document_bytes: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            cached_lines: 2048,
            cached_run_bytes: 2 * 1024 * 1024,
            checkpoints: 128,
            checkpoint_stride: 128,
            max_line_bytes: 16 * 1024,
            max_document_bytes: 32 * 1024 * 1024,
        }
    }
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub parsed_lines: u64,
    pub cache_hits: u64,
    pub cached_lines: usize,
    pub cached_run_bytes: usize,
    pub checkpoints: usize,
}
fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(two_face::syntax::extra_newlines)
}
/// Call on a background thread before opening an editor to prewarm shared grammars.
pub fn languages() -> Vec<String> {
    syntaxes()
        .syntaxes()
        .iter()
        .map(|s| s.name.clone())
        .collect()
}
/// Scope prefixes and their tokens, checked from the innermost scope out;
/// within a scope the first match wins, so specific prefixes come first.
const SCOPES: &[(&str, Token)] = &[
    ("punctuation.definition.heading", Token::Heading),
    ("punctuation.definition.list_item", Token::Keyword),
    ("markup.list.numbered.bullet", Token::Keyword),
    ("punctuation.definition.bold", Token::Punctuation),
    ("punctuation.definition.italic", Token::Punctuation),
    ("punctuation.definition.raw", Token::Punctuation),
    ("punctuation.definition.link", Token::Punctuation),
    ("punctuation.definition.metadata", Token::Punctuation),
    ("punctuation.definition.blockquote", Token::Punctuation),
    ("markup.heading", Token::Heading),
    ("entity.name.section", Token::Heading),
    ("markup.bold", Token::Strong),
    ("markup.italic", Token::Emphasis),
    ("markup.raw", Token::Code),
    ("markup.underline.link", Token::Link),
    ("string.other.link", Token::Link),
    ("meta.link", Token::Link),
    ("markup.quote", Token::Comment),
    ("markup.inserted", Token::Inserted),
    ("markup.deleted", Token::Deleted),
    ("comment", Token::Comment),
    ("string", Token::String),
    ("constant.numeric", Token::Number),
    ("keyword.operator", Token::Operator),
    ("keyword", Token::Keyword),
    ("storage", Token::Keyword),
    ("variable.language", Token::Keyword),
    ("entity.name.function", Token::Function),
    ("support.function", Token::Function),
    ("variable.function", Token::Function),
    ("support.macro", Token::Function),
    ("entity.name.tag", Token::Tag),
    ("entity.other.attribute-name", Token::Attribute),
    ("entity.other.inherited-class", Token::Type),
    ("entity.name", Token::Type),
    ("support.type", Token::Type),
    ("support.class", Token::Type),
    ("variable.parameter.option", Token::Constant),
    ("constant", Token::Constant),
];

fn classify(stack: &ScopeStack) -> Token {
    for scope in stack.as_slice().iter().rev() {
        let s = scope.build_string();
        if let Some(&(_, token)) = SCOPES.iter().find(|(prefix, _)| s.starts_with(prefix)) {
            return token;
        }
    }
    Token::Plain
}

/// Incremental line parser. Checkpoints describe parser state *before* their row.
/// After an edit, invalidate from the earliest affected row, including multi-edit batches.
pub struct SyntaxCache {
    language: String,
    limits: Limits,
    checkpoints: BTreeMap<usize, (ParseState, ScopeStack)>,
    lines: LruCache<usize, Arc<Vec<Run>>>,
    bytes: usize,
    stats: Stats,
}
impl SyntaxCache {
    pub fn new(language: impl Into<String>, mut limits: Limits) -> Self {
        limits.cached_lines = limits.cached_lines.max(1);
        limits.checkpoints = limits.checkpoints.max(1);
        limits.checkpoint_stride = limits.checkpoint_stride.max(1);
        Self {
            language: language.into(),
            lines: LruCache::new(NonZeroUsize::new(limits.cached_lines).unwrap()),
            limits,
            checkpoints: BTreeMap::new(),
            bytes: 0,
            stats: Stats::default(),
        }
    }
    pub fn invalidate(&mut self, row: usize) {
        self.checkpoints.retain(|&r, _| r <= row);
        let keys: Vec<_> = self
            .lines
            .iter()
            .filter_map(|(&r, _)| (r >= row).then_some(r))
            .collect();
        for r in keys {
            if let Some(v) = self.lines.pop(&r) {
                self.bytes -= v.len() * std::mem::size_of::<Run>();
            }
        }
    }
    pub fn stats(&self) -> Stats {
        Stats {
            cached_lines: self.lines.len(),
            cached_run_bytes: self.bytes,
            checkpoints: self.checkpoints.len(),
            ..self.stats
        }
    }
    /// Results use offsets relative to each line. Cancellation is checked between lines.
    /// A too-long line poisons parser context: reset after it rather than guessing its state.
    /// Highlighting after that line starts with fresh context and can be approximate.
    pub fn render(
        &mut self,
        text: &Rope,
        rows: Range<usize>,
        cancelled: impl Fn() -> bool,
    ) -> anyhow::Result<Vec<(usize, Arc<Vec<Run>>)>> {
        let end = rows.end.min(text.len_lines(LineType::LF));
        let start = rows.start.min(end);
        if start == end {
            return Ok(vec![]);
        }
        if text.len() > self.limits.max_document_bytes {
            return Ok((start..end).map(|r| (r, Arc::new(vec![]))).collect());
        }
        if (start..end).all(|r| self.lines.contains(&r)) {
            self.stats.cache_hits += (end - start) as u64;
            return Ok((start..end)
                .map(|r| (r, self.lines.get(&r).unwrap().clone()))
                .collect());
        }
        let set = syntaxes();
        // The set has no grammar of its own for JSON with comments.
        let language = match self.language.as_str() {
            "jsonc" => "json",
            language => language,
        };
        let syntax = set
            .find_syntax_by_token(language)
            .unwrap_or_else(|| set.find_syntax_plain_text());
        let (first, mut parser, mut stack) = self
            .checkpoints
            .range(..=start)
            .next_back()
            .map(|(&r, (p, s))| (r, p.clone(), s.clone()))
            .unwrap_or((0, ParseState::new(syntax), ScopeStack::new()));
        let mut result = vec![];
        for row in first..end {
            if cancelled() {
                return Ok(vec![]);
            }
            if row % self.limits.checkpoint_stride == 0 {
                self.checkpoints
                    .insert(row, (parser.clone(), stack.clone()));
                // Keep row zero and the most recent checkpoints near the current viewport.
                while self.checkpoints.len() > self.limits.checkpoints {
                    let key = *self.checkpoints.keys().find(|&&k| k != 0).unwrap_or(&0);
                    self.checkpoints.remove(&key);
                }
            }
            let slice = text.line(row, LineType::LF);
            let mut runs: Vec<Run> = vec![];
            if slice.len() <= self.limits.max_line_bytes {
                let line = slice.to_string();
                let ops = parser.parse_line(&line, set)?;
                let mut offset = 0;
                for (pos, op) in ops {
                    if pos > offset {
                        runs.push(Run {
                            bytes: offset..pos,
                            token: classify(&stack),
                        });
                    }
                    stack.apply(&op)?;
                    offset = pos;
                }
                if offset < line.len() {
                    runs.push(Run {
                        bytes: offset..line.len(),
                        token: classify(&stack),
                    });
                }
            } else {
                parser = ParseState::new(syntax);
                stack = ScopeStack::new();
            }
            self.stats.parsed_lines += 1;
            let runs = Arc::new(runs);
            if row >= start {
                result.push((row, runs.clone()));
            }
            // Cache only requested lines; intermediate scans retain sparse checkpoints.
            if row >= start {
                if let Some((_, old)) = self.lines.push(row, runs.clone()) {
                    self.bytes -= old.len() * std::mem::size_of::<Run>();
                }
                self.bytes += runs.len() * std::mem::size_of::<Run>();
                while self.bytes > self.limits.cached_run_bytes {
                    if let Some((_, v)) = self.lines.pop_lru() {
                        self.bytes -= v.len() * std::mem::size_of::<Run>();
                    } else {
                        break;
                    }
                }
            }
        }
        Ok(result)
    }
}

use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
struct Work {
    text: Rope,
    revision: u64,
    invalid_from: Option<usize>,
    request: Option<Range<usize>>,
    inflight: Option<(u64, Range<usize>)>,
    output: LruCache<usize, Arc<Vec<Run>>>,
    output_bytes: usize,
    /// Colours from before the last edits, moved to where their lines are
    /// now: drawn until fresh ones arrive, so typing never flashes plain.
    stale: HashMap<usize, Arc<Vec<Run>>>,
    stop: bool,
    error: Option<String>,
    stats: Stats,
}
struct Shared {
    work: Mutex<Work>,
    engine: Mutex<SyntaxCache>,
    limits: Limits,
    epoch: AtomicU64,
    queued: AtomicBool,
    notify: async_channel::Sender<()>,
}
struct Pool {
    sender: async_channel::Sender<Arc<Shared>>,
}
fn pool() -> anyhow::Result<&'static Pool> {
    static POOL: OnceLock<Result<Pool, String>> = OnceLock::new();
    POOL.get_or_init(|| {
        let (sender, receiver) = async_channel::unbounded::<Arc<Shared>>();
        let threads = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(2);
        for index in 0..threads {
            let receiver = receiver.clone();
            std::thread::Builder::new()
                .name(format!("editor-syntax-{index}"))
                .spawn(move || {
                    while let Ok(shared) = receiver.recv_blocking() {
                        run_job(&shared);
                    }
                })
                .map_err(|e| e.to_string())?;
        }
        Ok(Pool { sender })
    })
    .as_ref()
    .map_err(|e| anyhow::anyhow!(e.clone()))
}
fn enqueue(shared: &Arc<Shared>) {
    if !shared.queued.swap(true, Ordering::AcqRel) {
        // At most one queue entry per editor, regardless of typing/scroll event frequency.
        if pool()
            .expect("initialized syntax pool")
            .sender
            .try_send(shared.clone())
            .is_err()
        {
            shared.queued.store(false, Ordering::Release);
        }
    }
}
fn run_job(shared: &Arc<Shared>) {
    let job = {
        let mut w = shared.work.lock().unwrap();
        if w.stop {
            None
        } else {
            w.request.take().map(|rows| {
                w.inflight = Some((w.revision, rows.clone()));
                (
                    w.text.clone(),
                    w.revision,
                    rows,
                    w.invalid_from.take(),
                    shared.epoch.load(Ordering::Relaxed),
                )
            })
        }
    };
    if let Some((text, revision, rows, invalidate, epoch)) = job {
        let (result, stats) = {
            // UI operations never acquire this lock. A parser belongs to only one worker job.
            let mut engine = shared.engine.lock().unwrap();
            if let Some(row) = invalidate {
                engine.invalidate(row);
            }
            let result = engine.render(&text, rows, || {
                shared.epoch.load(Ordering::Relaxed) != epoch
            });
            (result, engine.stats())
        };
        let mut w = shared.work.lock().unwrap();
        w.inflight = None;
        if !w.stop && w.revision == revision && shared.epoch.load(Ordering::Relaxed) == epoch {
            w.stats = stats;
            match result {
                Ok(lines) => {
                    for (row, runs) in lines {
                        let runs = if runs.len() * std::mem::size_of::<Run>()
                            > shared.limits.cached_run_bytes
                        {
                            Arc::new(vec![])
                        } else {
                            runs
                        };
                        let bytes = runs.len() * std::mem::size_of::<Run>();
                        w.stale.remove(&row);
                        if let Some((_, old)) = w.output.push(row, runs) {
                            w.output_bytes -= old.len() * std::mem::size_of::<Run>();
                        }
                        w.output_bytes += bytes;
                        while w.output_bytes > shared.limits.cached_run_bytes {
                            if let Some((_, old)) = w.output.pop_lru() {
                                w.output_bytes -= old.len() * std::mem::size_of::<Run>();
                            } else {
                                break;
                            }
                        }
                    }
                }
                Err(e) => w.error = Some(e.to_string()),
            }
            let _ = shared.notify.try_send(());
        }
    }
    let w = shared.work.lock().unwrap();
    shared.queued.store(false, Ordering::Release);
    if !w.stop && w.request.is_some() {
        enqueue(shared);
    }
}
/// Per-editor parser state scheduled on a process-wide pool of at most two workers.
/// Pending viewports coalesce; no idle thread is reserved for an inactive editor.
pub struct SyntaxService {
    shared: Arc<Shared>,
    events: async_channel::Receiver<()>,
}
impl SyntaxService {
    pub fn new(language: String, limits: Limits) -> anyhow::Result<Self> {
        pool()?;
        let (notify, events) = async_channel::bounded(1);
        let shared = Arc::new(Shared {
            work: Mutex::new(Work {
                text: Rope::new(),
                revision: 0,
                invalid_from: Some(0),
                request: None,
                inflight: None,
                output: LruCache::new(NonZeroUsize::new(limits.cached_lines.max(1)).unwrap()),
                output_bytes: 0,
                stale: HashMap::new(),
                stop: false,
                error: None,
                stats: Stats::default(),
            }),
            engine: Mutex::new(SyntaxCache::new(language, limits.clone())),
            limits,
            epoch: AtomicU64::new(0),
            queued: AtomicBool::new(false),
            notify,
        });
        Ok(Self { shared, events })
    }
    pub fn events(&self) -> async_channel::Receiver<()> {
        self.events.clone()
    }
    pub fn update(&self, text: Rope, first_changed_row: Option<usize>) {
        let mut w = self.shared.work.lock().unwrap();
        let row = first_changed_row.unwrap_or(0);
        w.revision += 1;
        self.shared.epoch.fetch_add(1, Ordering::Relaxed);
        let lines = text.len_lines(LineType::LF);
        let delta = lines as isize - w.text.len_lines(LineType::LF) as isize;
        w.text = text;
        w.invalid_from = Some(w.invalid_from.map_or(row, |old| old.min(row)));
        // Lines after the edited one move by the change in line count; one
        // that lands on or above the edit was deleted.
        let moved = |r: usize| match r {
            r if r <= row => Some(r),
            r => usize::try_from(r as isize + delta)
                .ok()
                .filter(|&to| to > row && to < lines),
        };
        let mut stale = HashMap::new();
        for (r, runs) in std::mem::take(&mut w.stale) {
            if let Some(to) = moved(r) {
                stale.insert(to, runs);
            }
        }
        let keys = w
            .output
            .iter()
            .filter_map(|(&r, _)| (r >= row).then_some(r))
            .collect::<Vec<_>>();
        for r in keys {
            if let Some(old) = w.output.pop(&r) {
                w.output_bytes -= old.len() * std::mem::size_of::<Run>();
                if let Some(to) = moved(r) {
                    stale.insert(to, old);
                }
            }
        }
        // Never more than the fresh cache holds.
        if stale.len() > self.shared.limits.cached_lines {
            stale.clear();
        }
        w.stale = stale;
        w.request = None;
        w.error = None;
    }
    /// Reprioritize a changed viewport, cancelling obsolete scans between lines.
    pub fn viewport(&self, rows: Range<usize>) {
        let mut w = self.shared.work.lock().unwrap();
        let rows = rows.start..rows.end.min(w.text.len_lines(LineType::LF));
        if rows.is_empty() || rows.clone().all(|r| w.output.contains(&r)) {
            return;
        }
        if w.request.as_ref() == Some(&rows)
            || (w.request.is_none()
                && w.inflight
                    .as_ref()
                    .is_some_and(|(rev, r)| *rev == w.revision && r == &rows))
        {
            return;
        }
        w.request = Some(rows);
        self.shared.epoch.fetch_add(1, Ordering::Relaxed);
        enqueue(&self.shared);
    }
    /// Whether every row in `rows` has fresh colours; one lock, no copies.
    pub fn fresh(&self, rows: Range<usize>) -> bool {
        let w = self.shared.work.lock().unwrap();
        rows.into_iter().all(|row| w.output.contains(&row))
    }
    pub fn error(&self) -> Option<String> {
        self.shared.work.lock().unwrap().error.clone()
    }
    pub fn stats(&self) -> Stats {
        self.shared.work.lock().unwrap().stats
    }
    /// Colours to draw `row` with: fresh ones, or else the last ones it had
    /// while fresh ones are parsed.
    pub fn colours(&self, row: usize) -> Option<Arc<Vec<Run>>> {
        self.line(row)
            .or_else(|| self.shared.work.lock().unwrap().stale.get(&row).cloned())
    }
    pub fn line(&self, row: usize) -> Option<Arc<Vec<Run>>> {
        let mut w = self.shared.work.lock().unwrap();
        if let Some(runs) = w.output.get(&row) {
            return Some(runs.clone());
        }
        if w.error.is_some() {
            return None;
        }
        if w.inflight
            .as_ref()
            .is_some_and(|(rev, r)| *rev == w.revision && r.contains(&row))
        {
            return None;
        }
        let start = row / 64 * 64;
        let range = start..(start + 64).min(w.text.len_lines(LineType::LF));
        if !range.is_empty() && w.request.is_none() {
            w.request = Some(range);
            enqueue(&self.shared);
        }
        None
    }
}
impl Drop for SyntaxService {
    fn drop(&mut self) {
        self.shared.work.lock().unwrap().stop = true;
        self.shared.epoch.fetch_add(1, Ordering::Relaxed);
    }
}
