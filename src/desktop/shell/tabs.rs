//! Tabs as layouts: a tab arranges one or more sessions' panes and
//! remembers which pane has focus. Sessions are keyed by selector.
//!
//! A tab shows its panes one of two ways over the same tree: tiled, splitting
//! the area in nested rows and columns, or scrolling, as full-height columns
//! in reading order on a strip that scrolls sideways.
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Mode {
    #[default]
    Tiled,
    Scrolling,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Axis {
    /// Side by side.
    Row,
    /// Stacked.
    Column,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Layout {
    Pane(String),
    /// Always two or more parts, none of them a split along the same axis.
    Split(Axis, Vec<Part>),
}

/// A split's part. Its share of the split is its weight over the sum of
/// its siblings' weights.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Part {
    pub weight: f32,
    pub layout: Layout,
}

impl Part {
    fn new(layout: Layout) -> Self {
        Self { weight: 1., layout }
    }
}

/// A pane's place in its tab, as fractions of the tab's area.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Tab {
    /// Stays with the tab as others open and close around it; per run.
    #[serde(skip, default = "next_id")]
    pub id: u64,
    pub layout: Layout,
    pub focus: String,
    #[serde(default)]
    pub mode: Mode,
    /// The space it belongs to; unknown until its first session is seen.
    pub space: Option<PathBuf>,
    /// Pinned tabs lead the strip and have no close button or middle-click
    /// close; their menu and the close-pane key still close them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<TabColor>,
}

/// The colours a tab can be marked with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum TabColor {
    Blue,
    Purple,
    Pink,
    Red,
    Orange,
    Yellow,
    Green,
    Teal,
    Gray,
}

impl TabColor {
    pub const ALL: [TabColor; 9] = [
        TabColor::Blue,
        TabColor::Purple,
        TabColor::Pink,
        TabColor::Red,
        TabColor::Orange,
        TabColor::Yellow,
        TabColor::Green,
        TabColor::Teal,
        TabColor::Gray,
    ];

    pub fn rgb(self) -> u32 {
        match self {
            TabColor::Blue => 0x6aa4f7,
            TabColor::Purple => 0xb08cf5,
            TabColor::Pink => 0xf08cc8,
            TabColor::Red => 0xf27a7a,
            TabColor::Orange => 0xf5a05c,
            TabColor::Yellow => 0xe8c15a,
            TabColor::Green => 0x7fcf8a,
            TabColor::Teal => 0x5fcfc0,
            TabColor::Gray => 0x9a9ba3,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            TabColor::Blue => "Blue",
            TabColor::Purple => "Purple",
            TabColor::Pink => "Pink",
            TabColor::Red => "Red",
            TabColor::Orange => "Orange",
            TabColor::Yellow => "Yellow",
            TabColor::Green => "Green",
            TabColor::Teal => "Teal",
            TabColor::Gray => "Gray",
        }
    }
}

/// Keep pinned tabs ahead of the rest, each group in its own order.
pub(super) fn settle(tabs: &mut [Tab]) {
    tabs.sort_by_key(|tab| !tab.pinned);
}

/// Move tab `id` next to `target`, after it when `after`. Dropped among the
/// other group, it lands at the near edge of its own.
pub(super) fn move_tab(tabs: &mut Vec<Tab>, id: u64, target: u64, after: bool) {
    if id == target {
        return;
    }
    let Some(from) = tabs.iter().position(|tab| tab.id == id) else {
        return;
    };
    let tab = tabs.remove(from);
    let at = tabs
        .iter()
        .position(|tab| tab.id == target)
        .map_or(from, |to| to + usize::from(after));
    tabs.insert(at.min(tabs.len()), tab);
    settle(tabs);
}

/// Pin or unpin tab `id`: pinning puts it last among the pinned, unpinning
/// first among the rest.
pub(super) fn set_pinned(tabs: &mut [Tab], id: u64, pinned: bool) {
    let Some(tab) = tabs.iter_mut().find(|tab| tab.id == id) else {
        return;
    };
    tab.pinned = pinned;
    settle(tabs);
}

fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Layout {
    /// Panes in reading order.
    pub fn panes(&self) -> Vec<&str> {
        match self {
            Layout::Pane(selector) => vec![selector],
            Layout::Split(_, parts) => parts.iter().flat_map(|part| part.layout.panes()).collect(),
        }
    }

    pub fn contains(&self, selector: &str) -> bool {
        match self {
            Layout::Pane(pane) => pane == selector,
            Layout::Split(_, parts) => parts.iter().any(|part| part.layout.contains(selector)),
        }
    }

    /// Put `new` right after the pane `at` (before it when `before`), along
    /// `axis`, in half its room.
    fn split(&mut self, at: &str, new: String, axis: Axis, before: bool) -> bool {
        match self {
            Layout::Pane(pane) if pane == at => {
                let old = Part::new(Layout::Pane(std::mem::take(pane)));
                let new = Part::new(Layout::Pane(new));
                let parts = if before {
                    vec![new, old]
                } else {
                    vec![old, new]
                };
                *self = Layout::Split(axis, parts);
                true
            }
            Layout::Pane(_) => false,
            Layout::Split(own, parts) => {
                let Some(index) = parts.iter().position(|part| part.layout.contains(at)) else {
                    return false;
                };
                if *own == axis && parts[index].layout == Layout::Pane(at.to_owned()) {
                    let half = parts[index].weight / 2.;
                    parts[index].weight = half;
                    let layout = Layout::Pane(new);
                    parts.insert(
                        index + usize::from(!before),
                        Part {
                            weight: half,
                            layout,
                        },
                    );
                    true
                } else {
                    parts[index].layout.split(at, new, axis, before)
                }
            }
        }
    }

    /// Whether both nest rows and columns the same way, whichever panes sit
    /// where and whatever their weights.
    fn same_skeleton(&self, other: &Layout) -> bool {
        match (self, other) {
            (Layout::Pane(_), Layout::Pane(_)) => true,
            (Layout::Split(a, parts), Layout::Split(b, others)) => {
                a == b
                    && parts.len() == others.len()
                    && parts
                        .iter()
                        .zip(others)
                        .all(|(part, other)| part.layout.same_skeleton(&other.layout))
            }
            _ => false,
        }
    }

    /// Take out the pane `selector` from a split, collapsing what is left.
    fn remove(&mut self, selector: &str) -> bool {
        let Layout::Split(axis, parts) = self else {
            return false;
        };
        let found = match parts
            .iter()
            .position(|part| part.layout == Layout::Pane(selector.to_owned()))
        {
            Some(index) => {
                // The part taking its place, as focus does, takes its room.
                let gone = parts.remove(index);
                let heir = index.min(parts.len() - 1);
                parts[heir].weight += gone.weight;
                true
            }
            None => parts.iter_mut().any(|part| part.layout.remove(selector)),
        };
        if found {
            // A part that collapsed into a split along this axis joins it,
            // each of its parts keeping its share of the whole.
            let axis = *axis;
            *parts = std::mem::take(parts)
                .into_iter()
                .flat_map(|part| match part.layout {
                    Layout::Split(inner, inner_parts) if inner == axis => {
                        let inner_shares = shares(&inner_parts);
                        inner_parts
                            .into_iter()
                            .zip(inner_shares)
                            .map(|(inner, share)| Part {
                                weight: share * part.weight,
                                layout: inner.layout,
                            })
                            .collect()
                    }
                    layout => vec![Part {
                        weight: part.weight,
                        layout,
                    }],
                })
                .collect();
            if parts.len() == 1 {
                *self = parts.remove(0).layout;
            }
        }
        found
    }

    /// Each pane's area, with a split's parts sharing it by weight.
    pub fn rects(&self) -> Vec<(&str, Rect)> {
        let mut out = Vec::new();
        self.place(Rect::WHOLE, &mut out);
        out
    }

    fn place<'a>(&'a self, area: Rect, out: &mut Vec<(&'a str, Rect)>) {
        match self {
            Layout::Pane(selector) => out.push((selector, area)),
            Layout::Split(axis, parts) => {
                let mut at = 0.;
                for (part, share) in parts.iter().zip(shares(parts)) {
                    part.layout.place(area.part(*axis, at, share), out);
                    at += share;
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
            Layout::Split(_, parts) => parts.iter_mut().for_each(|part| part.layout.refill(panes)),
        }
    }

    /// Rename a pane, such as a session id becoming its selector.
    pub fn rename(&mut self, from: &str, to: &str) {
        match self {
            Layout::Pane(pane) if pane == from => *pane = to.to_owned(),
            Layout::Pane(_) => {}
            Layout::Split(_, parts) => parts
                .iter_mut()
                .for_each(|part| part.layout.rename(from, to)),
        }
    }

    /// Move divider `index`, between parts `index` and `index + 1` of the
    /// split at `path`, to `at`: a fraction of that split along its axis.
    /// Both parts keep at least `min` of it.
    pub fn resize(&mut self, path: &[usize], index: usize, at: f32, min: f32) -> bool {
        let Some(parts) = self.parts_at(path) else {
            return false;
        };
        if index + 1 >= parts.len() || !at.is_finite() {
            return false;
        }
        let shares = shares(parts);
        let before: f32 = shares[..index].iter().sum();
        let pair = shares[index] + shares[index + 1];
        // Too little room for two minimums: the pair splits within it.
        let min = min.min(pair / 2.);
        let first = (at - before).clamp(min, pair - min);
        for (part, share) in parts.iter_mut().zip(shares) {
            part.weight = share;
        }
        parts[index].weight = first;
        parts[index + 1].weight = pair - first;
        true
    }

    /// Share the split at `path` equally again.
    pub fn even(&mut self, path: &[usize]) -> bool {
        let Some(parts) = self.parts_at(path) else {
            return false;
        };
        parts.iter_mut().for_each(|part| part.weight = 1.);
        true
    }

    /// Whether every split has two or more parts, as editing assumes.
    fn sound(&self) -> bool {
        match self {
            Layout::Pane(_) => true,
            Layout::Split(_, parts) => {
                parts.len() >= 2 && parts.iter().all(|part| part.layout.sound())
            }
        }
    }

    /// The parts of the split reached by taking part `path[0]`, then
    /// `path[1]` within it, and so on.
    fn parts_at(&mut self, path: &[usize]) -> Option<&mut Vec<Part>> {
        let mut node = self;
        for &step in path {
            node = match node {
                Layout::Split(_, parts) => &mut parts.get_mut(step)?.layout,
                Layout::Pane(_) => return None,
            };
        }
        match node {
            Layout::Split(_, parts) => Some(parts),
            Layout::Pane(_) => None,
        }
    }
}

/// Each part's fraction of its split; equal when the weights are unusable.
pub(super) fn shares(parts: &[Part]) -> Vec<f32> {
    let total: f32 = parts.iter().map(|part| part.weight.max(0.)).sum();
    if !(total.is_finite() && total > 0.) {
        return vec![1. / parts.len() as f32; parts.len()];
    }
    parts
        .iter()
        .map(|part| part.weight.max(0.) / total)
        .collect()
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
        Self {
            id: next_id(),
            layout: Layout::Pane(selector.clone()),
            focus: selector,
            mode: Mode::default(),
            space,
            pinned: false,
            color: None,
        }
    }

    pub fn panes(&self) -> Vec<&str> {
        self.layout.panes()
    }

    /// Whether a tab read from disk keeps the shape the rest relies on.
    pub fn sound(&self) -> bool {
        self.layout.sound() && self.contains(&self.focus)
    }

    pub fn contains(&self, selector: &str) -> bool {
        self.layout.contains(selector)
    }

    /// Add `new` beside the focused pane and focus it.
    pub fn split(&mut self, new: String, axis: Axis) {
        if self.layout.split(&self.focus, new.clone(), axis, false) {
            self.focus = new;
        }
    }

    /// Where a pane split off the focused one along `axis` would sit, as
    /// shares of the tab's area.
    pub fn split_rect(&self, axis: Axis) -> Option<Rect> {
        const PROBE: &str = "\0probe";
        let mut layout = self.layout.clone();
        if !layout.split(&self.focus, PROBE.to_owned(), axis, false) {
            return None;
        }
        layout
            .rects()
            .into_iter()
            .find(|(pane, _)| *pane == PROBE)
            .map(|(_, rect)| rect)
    }

    /// The layout with the pane `moved` taken out and put beside `target`
    /// along `axis`, before it when `before`. `None` when that is no split:
    /// the layout would keep its shape and only the panes change places.
    fn placed(&self, moved: &str, target: &str, axis: Axis, before: bool) -> Option<Layout> {
        if moved == target || !self.contains(moved) || !self.contains(target) {
            return None;
        }
        let mut layout = self.layout.clone();
        if !layout.remove(moved) || !layout.split(target, moved.to_owned(), axis, before) {
            return None;
        }
        (!layout.same_skeleton(&self.layout)).then_some(layout)
    }

    /// Where the pane `moved` would end up if dropped beside `target` this
    /// way, as shares of the tab's area; `None` when it would not split.
    pub fn place_rect(&self, moved: &str, target: &str, axis: Axis, before: bool) -> Option<Rect> {
        let layout = self.placed(moved, target, axis, before)?;
        layout
            .rects()
            .into_iter()
            .find(|(pane, _)| *pane == moved)
            .map(|(_, rect)| rect)
    }

    /// Take the pane `moved` out and put it beside `target` along `axis`,
    /// before it when `before`, in half its room. The moved pane keeps focus.
    pub fn place_beside(&mut self, moved: &str, target: &str, axis: Axis, before: bool) -> bool {
        let Some(layout) = self.placed(moved, target, axis, before) else {
            return false;
        };
        self.layout = layout;
        self.focus = moved.to_owned();
        true
    }

    /// Where a pane not in the tab would sit if put beside `target` along
    /// `axis`, as shares of the tab's area.
    pub fn insert_rect(&self, new: &str, target: &str, axis: Axis, before: bool) -> Option<Rect> {
        if self.contains(new) {
            return None;
        }
        let mut layout = self.layout.clone();
        if !layout.split(target, new.to_owned(), axis, before) {
            return None;
        }
        layout
            .rects()
            .into_iter()
            .find(|(pane, _)| *pane == new)
            .map(|(_, rect)| rect)
    }

    /// Put a pane not in the tab beside `target` along `axis`, before it when
    /// `before`, in half its room, and focus it.
    pub fn insert_beside(&mut self, new: String, target: &str, axis: Axis, before: bool) -> bool {
        if self.contains(&new) || !self.layout.split(target, new.clone(), axis, before) {
            return false;
        }
        self.focus = new;
        true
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

    /// Keep only the panes `keep` accepts. Returns whether any is left.
    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) -> bool {
        let gone: Vec<String> = self
            .panes()
            .into_iter()
            .filter(|pane| !keep(pane))
            .map(str::to_owned)
            .collect();
        gone.iter().all(|pane| self.remove(pane))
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

    fn split(axis: Axis, parts: Vec<(f32, Layout)>) -> Layout {
        Layout::Split(
            axis,
            parts
                .into_iter()
                .map(|(weight, layout)| Part { weight, layout })
                .collect(),
        )
    }

    #[test]
    fn splitting_halves_the_pane_and_another_way_nests() {
        let mut tab = Tab::new("a".into(), None);
        tab.split("b".into(), Axis::Row);
        assert_eq!(tab.focus, "b");
        tab.split("c".into(), Axis::Row);
        assert_eq!(
            tab.layout,
            split(
                Axis::Row,
                vec![(1., pane("a")), (0.5, pane("b")), (0.5, pane("c"))]
            )
        );
        tab.focus = "b".into();
        tab.split("d".into(), Axis::Column);
        assert_eq!(
            tab.layout,
            split(
                Axis::Row,
                vec![
                    (1., pane("a")),
                    (
                        0.5,
                        split(Axis::Column, vec![(1., pane("b")), (1., pane("d"))])
                    ),
                    (0.5, pane("c")),
                ]
            )
        );
        assert_eq!(tab.panes(), ["a", "b", "d", "c"]);
    }

    #[test]
    fn a_new_pane_goes_beside_any_pane_and_takes_focus() {
        let mut tab = Tab::new("a".into(), None);
        tab.split("b".into(), Axis::Row);
        let rect = tab.insert_rect("f", "a", Axis::Column, true).unwrap();
        assert!(tab.insert_beside("f".into(), "a", Axis::Column, true));
        assert_eq!(tab.focus, "f");
        assert_eq!(tab.panes(), ["f", "a", "b"]);
        assert_eq!(
            tab.layout
                .rects()
                .into_iter()
                .find(|(pane, _)| *pane == "f")
                .map(|(_, r)| r),
            Some(rect)
        );
        // A pane already there, or a target that is not, is no insert.
        assert!(tab.insert_rect("b", "a", Axis::Row, false).is_none());
        assert!(!tab.insert_beside("b".into(), "a", Axis::Row, false));
        assert!(!tab.insert_beside("g".into(), "zz", Axis::Row, false));
    }

    #[test]
    fn removing_collapses_and_merges_and_moves_focus_to_the_next_pane() {
        let mut tab = Tab::new("a".into(), None);
        tab.split("b".into(), Axis::Row);
        tab.split("c".into(), Axis::Column);
        tab.split("d".into(), Axis::Row);
        // Row[a, Column[b, Row[c, d]]]
        assert!(tab.remove("b"));
        // The column collapsed into Row[c, d], which merges into the outer row
        // keeping each pane's width.
        assert_eq!(
            tab.layout,
            split(
                Axis::Row,
                vec![(1., pane("a")), (0.5, pane("c")), (0.5, pane("d"))]
            )
        );
        assert!(tab.remove("d"));
        assert_eq!(
            tab.layout,
            split(Axis::Row, vec![(1., pane("a")), (1., pane("c"))])
        );
        tab.split("d".into(), Axis::Row);
        assert_eq!(tab.focus, "d");
        assert!(tab.remove("d"));
        assert_eq!(tab.focus, "c");
        assert!(tab.remove("c"));
        assert_eq!(tab.layout, pane("a"));
        assert!(!tab.remove("a"));
    }

    #[test]
    fn a_probe_split_halves_the_focused_pane_without_changing_the_tab() {
        let mut tab = Tab::new("a".into(), None);
        let rect = tab.split_rect(Axis::Column).unwrap();
        assert_eq!((rect.w, rect.h), (1., 0.5));
        tab.split("b".into(), Axis::Row);
        let rect = tab.split_rect(Axis::Column).unwrap();
        assert_eq!((rect.w, rect.h), (0.5, 0.5));
        assert_eq!(tab.panes(), vec!["a", "b"]);
    }

    #[test]
    fn rects_follow_the_weights() {
        let mut tab = Tab::new("a".into(), None);
        tab.split("b".into(), Axis::Row);
        tab.split("c".into(), Axis::Column);
        let rect = |x, y, w, h| Rect { x, y, w, h };
        let at = |tab: &Tab, name: &str| {
            let rects = tab.layout.rects();
            rects.iter().find(|(pane, _)| *pane == name).unwrap().1
        };
        assert_eq!(at(&tab, "a"), rect(0., 0., 0.5, 1.));
        assert_eq!(at(&tab, "b"), rect(0.5, 0., 0.5, 0.5));
        assert_eq!(at(&tab, "c"), rect(0.5, 0.5, 0.5, 0.5));
        assert!(tab.layout.resize(&[], 0, 0.25, 0.1));
        assert_eq!(at(&tab, "a"), rect(0., 0., 0.25, 1.));
        assert_eq!(at(&tab, "b"), rect(0.25, 0., 0.75, 0.5));
    }

    #[test]
    fn resizing_moves_one_divider_and_keeps_a_minimum() {
        let mut layout = split(
            Axis::Row,
            vec![(1., pane("a")), (1., pane("b")), (2., pane("c"))],
        );
        // Divider 1 sits between b and c, at 0.5; c is half the row.
        assert!(layout.resize(&[], 1, 0.6, 0.1));
        let shares = |layout: &Layout| match layout {
            Layout::Split(_, parts) => parts.iter().map(|part| part.weight).collect::<Vec<_>>(),
            Layout::Pane(_) => Vec::new(),
        };
        let close = |got: Vec<f32>, want: [f32; 3]| {
            got.iter()
                .zip(want)
                .all(|(got, want)| (got - want).abs() < 1e-5)
        };
        assert!(close(shares(&layout), [0.25, 0.35, 0.4]));
        // Past the next divider it stops at the minimum.
        assert!(layout.resize(&[], 1, 0.99, 0.1));
        assert!(close(shares(&layout), [0.25, 0.65, 0.1]));
        // Too little room for two minimums: the pair splits within it.
        assert!(layout.resize(&[], 1, 0.5, 0.45));
        assert!(close(shares(&layout), [0.25, 0.375, 0.375]));
        assert!(!layout.resize(&[], 2, 0.5, 0.1));
        assert!(!layout.resize(&[0], 0, 0.5, 0.1));
    }

    #[test]
    fn a_restored_tab_is_sound_only_with_whole_splits() {
        let mut tab = Tab::new("a".into(), None);
        tab.split("b".into(), Axis::Row);
        assert!(tab.sound());
        tab.layout = split(Axis::Row, vec![(1., pane("b"))]);
        assert!(!tab.sound());
        tab.layout = split(Axis::Row, Vec::new());
        assert!(!tab.sound());
        tab.layout = pane("a");
        assert!(!tab.sound());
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
            split(
                Axis::Row,
                vec![
                    (1., pane("c")),
                    (
                        1.,
                        split(Axis::Column, vec![(1., pane("a")), (1., pane("b"))])
                    )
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
    fn dropping_on_an_edge_splits_beside_the_target() {
        let mut tab = Tab::new("a".into(), None);
        tab.split("b".into(), Axis::Row);
        tab.split("c".into(), Axis::Row);
        assert!(tab.place_beside("c", "a", Axis::Column, true));
        assert_eq!(
            tab.layout,
            split(
                Axis::Row,
                vec![
                    (
                        1.,
                        split(Axis::Column, vec![(1., pane("c")), (1., pane("a"))])
                    ),
                    (1., pane("b")),
                ]
            )
        );
        assert_eq!(tab.focus, "c");
        assert!(tab.place_beside("a", "b", Axis::Row, true));
        assert_eq!(tab.panes().len(), 3);
        assert!(tab.sound());
        // Next to its neighbour in the same row changes nothing.
        let mut tab = Tab::new("a".into(), None);
        tab.split("b".into(), Axis::Row);
        assert!(tab.place_rect("a", "b", Axis::Row, true).is_none());
        // So does a drop that only swaps them.
        assert!(tab.place_rect("a", "b", Axis::Row, false).is_none());
        assert!(!tab.place_beside("b", "a", Axis::Row, false));
        // Above b it spans the whole width, with b under it.
        let rect = tab.place_rect("a", "b", Axis::Column, true).unwrap();
        assert_eq!((rect.x, rect.y, rect.w, rect.h), (0., 0., 1., 0.5));
        assert!(!tab.place_beside("a", "a", Axis::Row, false));
        assert!(!tab.place_beside("a", "z", Axis::Row, false));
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

    fn strip(names: &[&str]) -> Vec<Tab> {
        names
            .iter()
            .map(|name| Tab::new((*name).into(), None))
            .collect()
    }

    fn order(tabs: &[Tab]) -> Vec<&str> {
        tabs.iter().map(|tab| tab.focus.as_str()).collect()
    }

    #[test]
    fn tabs_move_before_or_after_another() {
        let mut tabs = strip(&["a", "b", "c", "d"]);
        let id = |tabs: &[Tab], name: &str| tabs.iter().find(|t| t.focus == name).unwrap().id;
        let (a, c, d) = (id(&tabs, "a"), id(&tabs, "c"), id(&tabs, "d"));
        move_tab(&mut tabs, a, c, true);
        assert_eq!(order(&tabs), ["b", "c", "a", "d"]);
        let b = id(&tabs, "b");
        move_tab(&mut tabs, d, b, false);
        assert_eq!(order(&tabs), ["d", "b", "c", "a"]);
        move_tab(&mut tabs, a, a, false);
        assert_eq!(order(&tabs), ["d", "b", "c", "a"]);
    }

    #[test]
    fn pinned_tabs_stay_ahead_of_the_rest() {
        let mut tabs = strip(&["a", "b", "c", "d"]);
        let id = |tabs: &[Tab], name: &str| tabs.iter().find(|t| t.focus == name).unwrap().id;
        let (b, c, d) = (id(&tabs, "b"), id(&tabs, "c"), id(&tabs, "d"));
        set_pinned(&mut tabs, c, true);
        set_pinned(&mut tabs, d, true);
        assert_eq!(order(&tabs), ["c", "d", "a", "b"]);
        // A pinned tab dropped among the rest stays at the pinned end.
        move_tab(&mut tabs, c, b, true);
        assert_eq!(order(&tabs), ["d", "c", "a", "b"]);
        // An unpinned tab dropped among the pinned goes first of the rest.
        move_tab(&mut tabs, b, d, false);
        assert_eq!(order(&tabs), ["d", "c", "b", "a"]);
        // Unpinning goes first among the rest.
        set_pinned(&mut tabs, d, false);
        assert_eq!(order(&tabs), ["c", "d", "b", "a"]);
    }

    #[test]
    fn pin_and_colour_survive_a_save_and_old_state_still_loads() {
        let mut tab = Tab::new("a".into(), None);
        tab.pinned = true;
        tab.color = Some(TabColor::Teal);
        let json = serde_json::to_string(&tab).unwrap();
        let back: Tab = serde_json::from_str(&json).unwrap();
        assert!(back.pinned);
        assert_eq!(back.color, Some(TabColor::Teal));
        let plain = serde_json::to_string(&Tab::new("b".into(), None)).unwrap();
        assert!(!plain.contains("pinned") && !plain.contains("color"));
        let old: Tab =
            serde_json::from_str(r#"{"layout":{"pane":"x"},"focus":"x","space":null}"#).unwrap();
        assert!(!old.pinned && old.color.is_none());
    }
}
