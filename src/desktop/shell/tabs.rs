//! Tabs as layouts: a tab arranges one or more sessions' panes and
//! remembers which pane has focus. Sessions are keyed by selector.
//!
//! A tab shows its panes one of two ways over the same tree: tiled, splitting
//! the area in nested rows and columns, or scrolling, as full-height columns
//! in reading order on a strip that scrolls sideways.
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Mode {
    #[default]
    Tiled,
    Scrolling,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Axis {
    /// Side by side.
    Row,
    /// Stacked.
    Column,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Layout {
    Pane(String),
    /// Always two or more parts, none of them a split along the same axis.
    Split(Axis, Vec<Layout>),
}

/// A pane's place in its tab, as fractions of the tab's area.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Tab {
    /// Stays with the tab as others open and close around it.
    pub id: u64,
    pub layout: Layout,
    pub focus: String,
    pub mode: Mode,
    /// The space it belongs to; unknown until its first session is seen.
    pub space: Option<PathBuf>,
}

impl Layout {
    /// Panes in reading order.
    pub fn panes(&self) -> Vec<&str> {
        match self {
            Layout::Pane(selector) => vec![selector],
            Layout::Split(_, parts) => parts.iter().flat_map(Layout::panes).collect(),
        }
    }

    pub fn contains(&self, selector: &str) -> bool {
        match self {
            Layout::Pane(pane) => pane == selector,
            Layout::Split(_, parts) => parts.iter().any(|part| part.contains(selector)),
        }
    }

    /// Put `new` right after the pane `at`, along `axis`.
    fn split(&mut self, at: &str, new: String, axis: Axis) -> bool {
        match self {
            Layout::Pane(pane) if pane == at => {
                let old = Layout::Pane(std::mem::take(pane));
                *self = Layout::Split(axis, vec![old, Layout::Pane(new)]);
                true
            }
            Layout::Pane(_) => false,
            Layout::Split(own, parts) => {
                let Some(index) = parts.iter().position(|part| part.contains(at)) else {
                    return false;
                };
                if *own == axis && parts[index] == Layout::Pane(at.to_owned()) {
                    parts.insert(index + 1, Layout::Pane(new));
                    true
                } else {
                    parts[index].split(at, new, axis)
                }
            }
        }
    }

    /// Take out the pane `selector` from a split, collapsing what is left.
    fn remove(&mut self, selector: &str) -> bool {
        let Layout::Split(axis, parts) = self else {
            return false;
        };
        let found = match parts
            .iter()
            .position(|part| *part == Layout::Pane(selector.to_owned()))
        {
            Some(index) => {
                parts.remove(index);
                true
            }
            None => parts.iter_mut().any(|part| part.remove(selector)),
        };
        if found {
            // A part that collapsed into a split along this axis joins it.
            let axis = *axis;
            *parts = std::mem::take(parts)
                .into_iter()
                .flat_map(|part| match part {
                    Layout::Split(inner, inner_parts) if inner == axis => inner_parts,
                    part => vec![part],
                })
                .collect();
            if parts.len() == 1 {
                *self = parts.remove(0);
            }
        }
        found
    }

    /// Each pane's area, with a split's parts sharing it equally.
    pub fn rects(&self) -> Vec<(&str, Rect)> {
        let mut out = Vec::new();
        self.place(Rect::WHOLE, &mut out);
        out
    }

    fn place<'a>(&'a self, area: Rect, out: &mut Vec<(&'a str, Rect)>) {
        match self {
            Layout::Pane(selector) => out.push((selector, area)),
            Layout::Split(axis, parts) => {
                let share = 1. / parts.len() as f32;
                for (index, part) in parts.iter().enumerate() {
                    part.place(area.part(*axis, index as f32 * share, share), out);
                }
            }
        }
    }

    /// Put panes into this layout's places in reading order, keeping its shape.
    fn refill(&mut self, panes: &mut impl Iterator<Item = String>) {
        match self {
            Layout::Pane(pane) => {
                if let Some(next) = panes.next() {
                    *pane = next;
                }
            }
            Layout::Split(_, parts) => parts.iter_mut().for_each(|part| part.refill(panes)),
        }
    }

    /// Rename a pane, such as a session id becoming its selector.
    pub fn rename(&mut self, from: &str, to: &str) {
        match self {
            Layout::Pane(pane) if pane == from => *pane = to.to_owned(),
            Layout::Pane(_) => {}
            Layout::Split(_, parts) => parts.iter_mut().for_each(|part| part.rename(from, to)),
        }
    }
}

impl Rect {
    /// The whole area.
    const WHOLE: Rect = Rect {
        x: 0.,
        y: 0.,
        w: 1.,
        h: 1.,
    };

    /// The slice of this area from `at` to `at + share` along `axis`.
    fn part(self, axis: Axis, at: f32, share: f32) -> Rect {
        match axis {
            Axis::Row => Rect {
                x: self.x + at * self.w,
                w: self.w * share,
                ..self
            },
            Axis::Column => Rect {
                y: self.y + at * self.h,
                h: self.h * share,
                ..self
            },
        }
    }
}

impl Tab {
    pub fn new(selector: String, space: Option<PathBuf>) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            layout: Layout::Pane(selector.clone()),
            focus: selector,
            mode: Mode::default(),
            space,
        }
    }

    pub fn panes(&self) -> Vec<&str> {
        self.layout.panes()
    }

    pub fn contains(&self, selector: &str) -> bool {
        self.layout.contains(selector)
    }

    /// Add `new` beside the focused pane and focus it.
    pub fn split(&mut self, new: String, axis: Axis) {
        if self.layout.split(&self.focus, new.clone(), axis) {
            self.focus = new;
        }
    }

    /// Move the pane `moved` into the place of the pane `target`, shifting
    /// the panes between them along in reading order. The layout keeps its
    /// shape; the moved pane keeps focus.
    pub fn move_pane(&mut self, moved: &str, target: &str) -> bool {
        let mut order: Vec<String> = self.panes().into_iter().map(str::to_owned).collect();
        let (Some(from), Some(to)) = (
            order.iter().position(|pane| pane == moved),
            order.iter().position(|pane| pane == target),
        ) else {
            return false;
        };
        if from == to {
            return false;
        }
        let pane = order.remove(from);
        order.insert(to, pane);
        self.layout.refill(&mut order.into_iter());
        self.focus = moved.to_owned();
        true
    }

    /// Take out a pane. Focus moves to the pane that takes its place in
    /// reading order. Returns whether any pane is left.
    pub fn remove(&mut self, selector: &str) -> bool {
        if self.layout == Layout::Pane(selector.to_owned()) {
            return false;
        }
        let before: Vec<String> = self.panes().into_iter().map(str::to_owned).collect();
        if !self.layout.remove(selector) {
            return true;
        }
        if self.focus == selector {
            let index = before.iter().position(|pane| pane == selector).unwrap_or(0);
            let after = self.panes();
            self.focus = after[index.min(after.len() - 1)].to_owned();
        }
        true
    }

    /// The pane `step` places after the focused one, wrapping around.
    pub fn neighbour(&self, step: isize) -> &str {
        let panes = self.panes();
        let index = panes
            .iter()
            .position(|pane| *pane == self.focus)
            .unwrap_or(0);
        panes[(index as isize + step).rem_euclid(panes.len() as isize) as usize]
    }

    pub fn toggle_mode(&mut self) {
        self.mode = match self.mode {
            Mode::Tiled => Mode::Scrolling,
            Mode::Scrolling => Mode::Tiled,
        };
    }

    /// Each pane's place for the tab's layout glyph: the tiling, or the
    /// scrolling strip's columns side by side.
    pub fn outline(&self) -> Vec<(&str, Rect)> {
        match self.mode {
            Mode::Tiled => self.layout.rects(),
            Mode::Scrolling => {
                let panes = self.panes();
                let share = 1. / panes.len() as f32;
                panes
                    .into_iter()
                    .enumerate()
                    .map(|(index, pane)| {
                        (
                            pane,
                            Rect::WHOLE.part(Axis::Row, index as f32 * share, share),
                        )
                    })
                    .collect()
            }
        }
    }

    pub fn rename(&mut self, from: &str, to: &str) {
        self.layout.rename(from, to);
        if self.focus == from {
            self.focus = to.to_owned();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(selector: &str) -> Layout {
        Layout::Pane(selector.into())
    }

    #[test]
    fn splitting_the_same_way_adds_siblings_and_another_way_nests() {
        let mut tab = Tab::new("a".into(), None);
        tab.split("b".into(), Axis::Row);
        assert_eq!(tab.focus, "b");
        tab.split("c".into(), Axis::Row);
        assert_eq!(
            tab.layout,
            Layout::Split(Axis::Row, vec![pane("a"), pane("b"), pane("c")])
        );
        tab.focus = "b".into();
        tab.split("d".into(), Axis::Column);
        assert_eq!(
            tab.layout,
            Layout::Split(
                Axis::Row,
                vec![
                    pane("a"),
                    Layout::Split(Axis::Column, vec![pane("b"), pane("d")]),
                    pane("c"),
                ]
            )
        );
        assert_eq!(tab.panes(), ["a", "b", "d", "c"]);
    }

    #[test]
    fn removing_collapses_and_merges_and_moves_focus_to_the_next_pane() {
        let mut tab = Tab::new("a".into(), None);
        tab.split("b".into(), Axis::Row);
        tab.split("c".into(), Axis::Column);
        tab.split("d".into(), Axis::Row);
        // Row[a, Column[b, Row[c, d]]]
        assert!(tab.remove("b"));
        // The column collapsed into Row[c, d], which merges into the outer row.
        assert_eq!(
            tab.layout,
            Layout::Split(Axis::Row, vec![pane("a"), pane("c"), pane("d")])
        );
        assert_eq!(tab.focus, "d");
        assert!(tab.remove("d"));
        assert_eq!(tab.focus, "c");
        assert!(tab.remove("c"));
        assert_eq!(tab.layout, pane("a"));
        assert!(!tab.remove("a"));
    }

    #[test]
    fn rects_share_each_split_equally() {
        let mut tab = Tab::new("a".into(), None);
        tab.split("b".into(), Axis::Row);
        tab.split("c".into(), Axis::Column);
        let rects = tab.layout.rects();
        let at = |name: &str| rects.iter().find(|(pane, _)| *pane == name).unwrap().1;
        let rect = |x, y, w, h| Rect { x, y, w, h };
        assert_eq!(at("a"), rect(0., 0., 0.5, 1.));
        assert_eq!(at("b"), rect(0.5, 0., 0.5, 0.5));
        assert_eq!(at("c"), rect(0.5, 0.5, 0.5, 0.5));
    }

    #[test]
    fn scrolling_outlines_every_pane_as_a_column() {
        let mut tab = Tab::new("a".into(), None);
        tab.split("b".into(), Axis::Row);
        tab.split("c".into(), Axis::Column);
        tab.toggle_mode();
        let outline = tab.outline();
        assert_eq!(outline.len(), 3);
        assert!(outline.iter().all(|(_, rect)| rect.h == 1. && rect.y == 0.));
        assert_eq!(outline[2].0, "c");
        tab.toggle_mode();
        assert_eq!(tab.mode, Mode::Tiled);
    }

    #[test]
    fn dragging_a_pane_takes_the_targets_place_and_keeps_the_shape() {
        let mut tab = Tab::new("a".into(), None);
        tab.split("b".into(), Axis::Row);
        tab.split("c".into(), Axis::Column);
        // Row[a, Column[b, c]]: c into a's place shifts a and b along.
        assert!(tab.move_pane("c", "a"));
        assert_eq!(
            tab.layout,
            Layout::Split(
                Axis::Row,
                vec![
                    pane("c"),
                    Layout::Split(Axis::Column, vec![pane("a"), pane("b")])
                ]
            )
        );
        assert_eq!(tab.focus, "c");
        // Forward: c into b's place, the last one.
        assert!(tab.move_pane("c", "b"));
        assert_eq!(tab.panes(), ["a", "b", "c"]);
        assert!(!tab.move_pane("b", "b"));
        assert!(!tab.move_pane("b", "z"));
    }

    #[test]
    fn neighbours_wrap_and_renames_follow_focus() {
        let mut tab = Tab::new("a".into(), None);
        tab.split("b".into(), Axis::Row);
        assert_eq!(tab.neighbour(1), "a");
        assert_eq!(tab.neighbour(-1), "a");
        tab.rename("b", "B");
        assert_eq!(tab.focus, "B");
        assert!(tab.contains("B") && !tab.contains("b"));
    }
}
