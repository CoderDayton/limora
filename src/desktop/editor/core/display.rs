//! Tab expansion with reversible byte mapping. Mapping work is proportional to tabs, not columns.
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
#[derive(Clone, Debug)]
struct Tab {
    source: usize,
    display: usize,
    width: usize,
}
/// Byte indices where a line `columns` wide wraps: after the last space
/// that fits, else mid-word. Spaces at a break stay on the row before it.
pub fn wrap_breaks(text: &str, columns: usize) -> Vec<usize> {
    // Printable ASCII is a column a byte, so it skips grapheme segmentation.
    if text.bytes().all(|b| (b' '..=b'~').contains(&b)) {
        return wrap_ascii(text.as_bytes(), columns);
    }
    wrap_graphemes(text, columns)
}
fn wrap_ascii(text: &[u8], columns: usize) -> Vec<usize> {
    let columns = columns.max(1);
    let mut breaks = Vec::new();
    let (mut col, mut after_space) = (0usize, None::<(usize, usize)>);
    for (at, &byte) in text.iter().enumerate() {
        if byte != b' ' && col + 1 > columns && col > 0 {
            match after_space.take() {
                Some((byte, used)) => {
                    breaks.push(byte);
                    col -= used;
                }
                None => {
                    breaks.push(at);
                    col = 0;
                }
            }
            if col + 1 > columns && col > 0 {
                breaks.push(at);
                col = 0;
            }
        }
        col += 1;
        if byte == b' ' {
            after_space = Some((at + 1, col));
        }
    }
    breaks
}
pub(crate) fn wrap_graphemes(text: &str, columns: usize) -> Vec<usize> {
    let columns = columns.max(1);
    let mut breaks = Vec::new();
    // Columns used on this row; just after its last space, and the columns
    // used up to there.
    let (mut col, mut after_space) = (0usize, None::<(usize, usize)>);
    for (at, g) in text.grapheme_indices(true) {
        let width = g.width();
        if g != " " && col + width > columns && col > 0 {
            match after_space.take() {
                Some((byte, used)) => {
                    breaks.push(byte);
                    col -= used;
                }
                None => {
                    breaks.push(at);
                    col = 0;
                }
            }
            // A word wider than a row breaks mid-word.
            if col + width > columns && col > 0 {
                breaks.push(at);
                col = 0;
            }
        }
        col += width;
        if g == " " {
            after_space = Some((at + 1, col));
        }
    }
    breaks
}
#[derive(Clone, Debug)]
pub struct DisplayLine {
    pub text: String,
    tabs: Vec<Tab>,
    source_len: usize,
}
impl DisplayLine {
    pub fn new(source: &str, tab_size: usize) -> Self {
        let mut text = String::with_capacity(source.len());
        let mut tabs = vec![];
        let mut col = 0;
        for (byte, c) in source.grapheme_indices(true) {
            if c == "\t" {
                let width = tab_size.max(1) - col % tab_size.max(1);
                tabs.push(Tab {
                    source: byte,
                    display: text.len(),
                    width,
                });
                text.extend(std::iter::repeat_n(' ', width));
                col += width;
            } else {
                text.push_str(c);
                col += c.width();
            }
        }
        Self {
            text,
            tabs,
            source_len: source.len(),
        }
    }
    /// Where this line's wrapped rows start, as display indices after the
    /// first row's 0; see [`wrap_breaks`].
    pub fn wrap(&self, columns: usize) -> Vec<usize> {
        wrap_breaks(&self.text, columns)
    }
    /// Display ranges of each space and tab, tabs marked true.
    pub fn whitespace(&self) -> Vec<(std::ops::Range<usize>, bool)> {
        let mut found = Vec::new();
        let mut tabs = self.tabs.iter().peekable();
        let bytes = self.text.as_bytes();
        let mut at = 0;
        while at < bytes.len() {
            if let Some(tab) = tabs.next_if(|tab| tab.display == at) {
                found.push((at..at + tab.width, true));
                at += tab.width;
                continue;
            }
            if bytes[at] == b' ' {
                found.push((at..at + 1, false));
            }
            at += 1;
        }
        found
    }
    pub fn estimated_bytes(&self) -> usize {
        self.text.capacity() + self.tabs.capacity() * std::mem::size_of::<Tab>()
    }
    pub fn to_display(&self, byte: usize) -> usize {
        let index = self.tabs.partition_point(|t| t.source < byte);
        let extra = if index == 0 {
            0
        } else {
            let t = &self.tabs[index - 1];
            t.display + t.width - t.source - 1
        };
        (byte.min(self.source_len) + extra).min(self.text.len())
    }
    pub fn to_source(&self, byte: usize) -> usize {
        let index = self.tabs.partition_point(|t| t.display < byte);
        if index == 0 {
            return byte.min(self.source_len);
        }
        let t = &self.tabs[index - 1];
        if byte < t.display + t.width {
            return t.source + usize::from(byte - t.display >= t.width.div_ceil(2));
        }
        (byte - (t.display + t.width - t.source - 1)).min(self.source_len)
    }
}
