use super::{Docs, Problem};
use crate::desktop::editor::{CodeEditor, core::positions::*, language_server::Session};
use gpui::{Context, Task};
use serde_json::json;
use std::ops::Range;

pub(crate) struct Shown {
    pub range: Range<usize>,
    pub problems: Vec<Problem>,
    pub docs: Option<Docs>,
}

struct Request {
    session: Session,
    revision: u64,
    target: Range<usize>,
    position: lsp_types::Position,
}

#[derive(Default)]
pub(crate) struct Tracker {
    pub shown: Option<Shown>,
    waiting_for: Option<Option<Range<usize>>>,
    generation: u64,
    task: Option<Task<()>>,
    over_popup: bool,
}

impl Tracker {
    pub fn hide(&mut self) {
        self.shown = None;
        self.over_popup = false;
        self.cancel();
    }

    fn cancel(&mut self) {
        self.waiting_for = None;
        self.task = None;
        self.generation += 1;
    }

    fn covers(&self, target: &Range<usize>) -> bool {
        self.shown
            .as_ref()
            .is_some_and(|shown| shown.range.start <= target.start && target.end <= shown.range.end)
    }

    fn current(&self, generation: u64) -> bool {
        self.generation == generation
    }
}

impl CodeEditor {
    pub(crate) fn hover_at(&mut self, target: Option<Range<usize>>, cx: &mut Context<Self>) {
        if !self.options.assist.hover {
            return;
        }
        let delay = self.options.assist.hover_delay;
        let hover = &mut self.hover;
        if target.as_ref().is_some_and(|t| hover.covers(t)) {
            if hover.waiting_for.is_some() {
                hover.cancel();
            }
            return;
        }
        if hover.waiting_for.as_ref() == Some(&target) {
            return;
        }
        if target.is_none() && hover.shown.is_none() {
            hover.cancel();
            return;
        }
        hover.cancel();
        hover.waiting_for = Some(target.clone());
        let generation = hover.generation;
        hover.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let Ok(Some(Request {
                session,
                revision,
                target,
                position,
            })) = this.update(cx, |this, cx| this.show_hover(generation, target, cx))
            else {
                return;
            };
            let params = json!({
                "textDocument": {"uri": session.document_uri()},
                "position": position,
            });
            let executor = cx.background_executor().clone();
            let found = session
                .request("textDocument/hover", params, revision, executor)
                .await
                .ok()
                .and_then(|value| serde_json::from_value::<Option<lsp_types::Hover>>(value).ok())
                .flatten();
            let _ = this.update(cx, |this, cx| {
                if this.hover.current(generation) && this.revision() == revision {
                    this.fill_hover(target, found, cx);
                }
            });
        }));
    }

    pub(crate) fn popup_hover(&mut self, over: bool, cx: &mut Context<Self>) {
        self.hover.over_popup = over;
        self.hover.cancel();
        if !over {
            self.hover_at(None, cx);
        }
    }

    fn show_hover(
        &mut self,
        generation: u64,
        target: Option<Range<usize>>,
        cx: &mut Context<Self>,
    ) -> Option<Request> {
        if !self.hover.current(generation) || self.hover.over_popup {
            return None;
        }
        self.hover.waiting_for = None;
        let Some(target) = target else {
            self.hover.shown = None;
            cx.notify();
            return None;
        };
        let problems = self.problems_in(&target);
        let session = self.session();
        if !problems.is_empty() || session.is_none() {
            self.hover.shown = (!problems.is_empty()).then(|| Shown {
                range: target.clone(),
                problems,
                docs: None,
            });
            cx.notify();
        }
        Some(Request {
            session: session?,
            revision: self.revision(),
            position: byte_to_utf16(self.text(), target.start),
            target,
        })
    }

    fn fill_hover(
        &mut self,
        target: Range<usize>,
        found: Option<lsp_types::Hover>,
        cx: &mut Context<Self>,
    ) {
        let problems = self
            .hover
            .shown
            .take()
            .filter(|shown| shown.range == target)
            .map(|shown| shown.problems)
            .unwrap_or_default();
        let range = found
            .as_ref()
            .and_then(|h| h.range)
            .map(|r| utf16_range_to_bytes(self.text(), r))
            .filter(|r| r.start <= target.start && target.end <= r.end)
            .unwrap_or(target);
        let docs = found.and_then(|h| super::from_lsp(h.contents, &self.options.language));
        self.hover.shown = (docs.is_some() || !problems.is_empty()).then_some(Shown {
            range,
            problems,
            docs,
        });
        cx.notify();
    }

    fn problems_in(&self, range: &Range<usize>) -> Vec<Problem> {
        self.diagnostics
            .query(range.clone())
            .into_iter()
            .map(|d| Problem {
                severity: d.severity,
                message: d.message.clone(),
            })
            .collect()
    }
}
