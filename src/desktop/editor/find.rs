//! Find and replace inside the editor. The host draws the query box; the
//! editor keeps the matches current as the text changes and highlights them.
use super::{
    CodeEditor,
    core::{
        buffer::Selection,
        search::{self, Matcher, SearchOptions},
    },
};
use gpui::{Context, Window};
use std::{ops::Range, sync::Arc};

impl CodeEditor {
    /// Search for `query`, selecting the first match from the caret on, as
    /// typing in a find box does. An empty query clears the highlights; a
    /// bad pattern clears them and returns why.
    pub fn set_search(
        &mut self,
        query: &str,
        options: SearchOptions,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let compiled = Matcher::new(query, options);
        self.search = compiled.clone().ok().flatten();
        self.refresh_matches();
        let from = self.buffer.primary().range().start;
        if let Some(index) = search::next_match(&self.matches, from, true) {
            self.select_match(index, window, cx);
        }
        cx.notify();
        compiled.map(|_| ())
    }

    /// Recount the matches after the text or the query changed.
    pub(crate) fn refresh_matches(&mut self) {
        let matches = match &self.search {
            Some(matcher) => search::find_all(self.text(), matcher),
            None => Vec::new(),
        };
        self.matches = Arc::new(matches);
    }

    /// Select the next match after the selection, or the previous one.
    pub fn find_next(&mut self, forward: bool, window: &Window, cx: &mut Context<Self>) {
        let primary = self.buffer.primary().range();
        let from = if forward { primary.end } else { primary.start };
        if let Some(index) = search::next_match(&self.matches, from, forward) {
            self.select_match(index, window, cx);
        }
    }

    /// A caret on every match, each selecting it.
    pub fn select_all_matches(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.matches.is_empty() {
            return;
        }
        let selections = self
            .matches
            .iter()
            .map(|m| Selection {
                anchor: m.start,
                head: m.end,
            })
            .collect();
        let _ = self.set_selections(selections, window, cx);
    }

    /// Replace the selected match and go to the next; with no match
    /// selected, only go to it.
    pub fn replace_next(&mut self, with: &str, window: &mut Window, cx: &mut Context<Self>) {
        let primary = self.buffer.primary().range();
        if self.options.read_only || !self.matches.contains(&primary) {
            self.find_next(true, window, cx);
            return;
        }
        let with = self.replacement(&self.text().to_string(), &primary, with);
        if let Ok(change) = self.buffer.apply(vec![(primary.clone(), with.clone())]) {
            self.changed(change, window, cx);
        }
        let after = primary.start + with.len();
        if let Some(index) = search::next_match(&self.matches, after, true) {
            self.select_match(index, window, cx);
        }
    }

    /// Replace every match in one undoable step; returns how many.
    pub fn replace_all(
        &mut self,
        with: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        let Some(matcher) = self.search.clone() else {
            return 0;
        };
        if self.options.read_only || self.matches.is_empty() {
            return 0;
        }
        // Every match, not only the highlighted ones the listing caps.
        let text = self.text().to_string();
        let edits: Vec<(Range<usize>, String)> = matcher
            .find_in(&text, usize::MAX)
            .into_iter()
            .map(|m| {
                let with = matcher.replacement(&text, &m, with);
                (m, with)
            })
            .collect();
        let count = edits.len();
        match self.buffer.apply(edits) {
            Ok(change) => {
                self.changed(change, window, cx);
                count
            }
            Err(_) => 0,
        }
    }

    /// Which match is selected (1-based) and how many there are.
    pub fn match_status(&self) -> (Option<usize>, usize) {
        let primary = self.buffer.primary().range();
        let index = self
            .matches
            .binary_search_by_key(&primary.start, |m| m.start)
            .ok()
            .filter(|&i| self.matches[i] == primary);
        (index.map(|i| i + 1), self.matches.len())
    }

    /// The selected text when it is short and on one line: a find box
    /// starts with it.
    pub fn selected_text(&self) -> Option<String> {
        let range = self.buffer.primary().range();
        if range.is_empty() || range.len() > 256 {
            return None;
        }
        let text = self.text().slice(range).to_string();
        (!text.contains('\n')).then_some(text)
    }

    /// `with` for the match at `range`, with a regex's groups filled in.
    fn replacement(&self, text: &str, range: &Range<usize>, with: &str) -> String {
        match &self.search {
            Some(matcher) => matcher.replacement(text, range, with),
            None => with.to_owned(),
        }
    }

    fn select_match(&mut self, index: usize, window: &Window, cx: &mut Context<Self>) {
        let m = self.matches[index].clone();
        let _ = self.set_selections(
            vec![Selection {
                anchor: m.start,
                head: m.end,
            }],
            window,
            cx,
        );
    }
}
