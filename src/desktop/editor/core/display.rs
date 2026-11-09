//! Tab expansion with reversible byte mapping. Mapping work is proportional to tabs, not columns.
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
#[derive(Clone, Debug)]
struct Tab {
    source: usize,
    display: usize,
    width: usize,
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
