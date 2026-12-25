//! Terminal emulation and complete-state snapshots, without host side effects.

#[cfg(unix)]
pub mod find;
pub mod marks;
#[cfg(unix)]
pub mod placeholders;
#[cfg(unix)]
pub mod presentation;
mod sixel;
pub mod status;
#[cfg(unix)]
pub mod surface;

use anyhow::{Context, Result, ensure};
use ghostty_vt::fmt::{Format, Formatter, FormatterOptions};
use ghostty_vt::screen::RowSemanticPrompt;
use ghostty_vt::selection::Selection;
use ghostty_vt::style::RgbColor;
use ghostty_vt::terminal::{
    ClipboardWritePolicy, ColorScheme, CompressionActivity, CompressionMode, CompressionResult,
    ConformanceLevel, DeviceAttributeFeature, DeviceAttributes, Mode, Point, PointCoordinate,
    PrimaryDeviceAttributes,
};
use ghostty_vt::{Terminal, TerminalOptions, snapshot};
use serde::{Deserialize, Serialize};

/// Maximum output batch accepted as one durable event.
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024;
pub const DEFAULT_FOREGROUND: u32 = 0xe2e3e8;
pub const DEFAULT_BACKGROUND: u32 = 0x1d1e22;
const CONTINUATION_BYTES: usize = 65 * 1024 * 1024;
const MAX_CELLS: u32 = 1_000_000;
/// Rows of scrollback an engine holds; older ones are rebuilt from the
/// recording. Ghostty drops whole pages, so it holds a little more.
pub const HELD_ROWS: usize = 50_000;
/// Oldest rows left out when comparing engines that dropped rows: a line cut
/// off at the top wraps differently after a resize.
const CUT_ROWS: usize = 1_000;
/// Kitty images kept per terminal, and the largest one accepted, as Orca.
const IMAGE_STORAGE: u64 = 32 * 1024 * 1024;
const IMAGE_MAX_BYTES: usize = 8 * 1024 * 1024;
// DECCOLM resizes inside Ghostty without an Event::Resize or a host callback.
// Its widest grid is 132 columns. Reserve that width even for narrow requests
// so every accepted size stays bounded before any output-driven allocation.
const OUTPUT_RESIZE_COLS: u16 = 132;

/// Emulator dimensions, bounded before allocation, including DECCOLM resizes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
}

impl Size {
    pub fn new(cols: u16, rows: u16) -> Result<Self> {
        let size = Self { cols, rows };
        size.validate()?;
        Ok(size)
    }

    pub fn validate(self) -> Result<()> {
        ensure!(
            self.cols > 0 && self.rows > 0,
            "terminal dimensions must be nonzero"
        );
        ensure!(
            u32::from(self.cols.max(OUTPUT_RESIZE_COLS)) * u32::from(self.rows) <= MAX_CELLS,
            "terminal dimensions exceed the prototype's 1,000,000-cell limit (reserving at least 132 columns for output-driven resizes)"
        );
        Ok(())
    }
}

/// The default text and background colours programs are told when they ask.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ground {
    pub foreground: u32,
    pub background: u32,
}

impl Ground {
    fn scheme(self) -> ColorScheme {
        let brightness = |value: u32| {
            let color = rgb8(value);
            u32::from(color.r) * 299 + u32::from(color.g) * 587 + u32::from(color.b) * 114
        };
        if brightness(self.background) > brightness(self.foreground) {
            ColorScheme::Light
        } else {
            ColorScheme::Dark
        }
    }
}

/// Ordered, replayable terminal mutations. These never execute a command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    Output(Vec<u8>),
    Resize(Size),
}

impl Event {
    /// Bytes of output it carries.
    pub fn output(&self) -> usize {
        match self {
            Self::Output(bytes) => bytes.len(),
            Self::Resize(_) => 0,
        }
    }

    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Output(bytes) => ensure!(
                !bytes.is_empty() && bytes.len() <= MAX_OUTPUT_BYTES,
                "output events must contain 1..={MAX_OUTPUT_BYTES} bytes"
            ),
            Self::Resize(size) => size.validate()?,
        }
        Ok(())
    }
}

/// Exact adapter and engine identity required to read this prototype's stores.
pub fn codec_id() -> String {
    format!(
        "limora-ghostty-v1:{}",
        ghostty_vt::build_info::pinned_commit()
    )
}

/// A terminal whose queued effects are discarded. Safe for offline replay.
pub struct Engine {
    // Dropped before the terminal it points into.
    marks: marks::Marks,
    terminal: Terminal,
    reported_size: Size,
    /// Live output only; replay never answers or reports.
    status: status::Scanner,
    /// Set on a window's replica once it is live: bells, clipboard writes
    /// and notifications from then on queue in `effects`.
    watch: bool,
    effects: Vec<Effect>,
    /// A cell's size in pixels, as the window draws it; 0 until a window
    /// says. Kitty images and pixel size reports use it.
    cell: (u32, u32),
    /// Light or dark, once a window says.
    scheme: Option<ColorScheme>,
    sixel: sixel::Scanner,
}

/// Something output asked the window to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    Bell,
    /// OSC 52 text for the clipboard, or the primary selection.
    Clipboard {
        text: String,
        primary: bool,
    },
    /// OSC 9 or OSC 777.
    Notify {
        title: String,
        body: String,
    },
}

/// What live output asks of the worker.
#[derive(Debug, Default)]
pub(crate) struct Live {
    /// Bytes for the program, in the order its queries came.
    pub replies: Vec<Vec<u8>>,
    pub signals: Vec<status::Signal>,
    /// The window title after the event; empty when none is set.
    pub title: String,
}

impl Engine {
    pub fn new(size: Size) -> Result<Self> {
        size.validate()?;
        let terminal = Terminal::new(TerminalOptions {
            cols: size.cols,
            rows: size.rows,
            ..Default::default()
        })
        .context("create terminal emulator")?;
        let mut engine = Self::from_terminal(terminal)?;
        engine.set_scrollback_lines(Some(HELD_ROWS))?;
        engine.mark_start()?;
        engine.applied(0, 0)?;
        Ok(engine)
    }

    fn from_terminal(mut terminal: Terminal) -> Result<Self> {
        let reported_size = configure(&mut terminal)?;
        Ok(Self {
            marks: marks::Marks::default(),
            terminal,
            reported_size,
            status: status::Scanner::default(),
            watch: false,
            effects: Vec::new(),
            cell: (0, 0),
            scheme: None,
            sixel: sixel::Scanner::new(IMAGE_MAX_BYTES),
        })
    }

    /// Set a cell's size in pixels, keeping the grid.
    pub fn set_cell_pixels(&mut self, width: u32, height: u32) -> Result<()> {
        if self.cell != (width, height) {
            self.cell = (width, height);
            self.reported_size = refresh_geometry(&mut self.terminal, self.cell)?;
        }
        Ok(())
    }

    /// Set the colours programs are told. The bytes returned tell a program
    /// that asked to hear of it (mode 2031) that light and dark swapped.
    pub fn set_ground(&mut self, ground: Ground) -> Result<Vec<u8>> {
        self.terminal
            .set_default_fg_color(Some(rgb8(ground.foreground)))?
            .set_default_bg_color(Some(rgb8(ground.background)))?;
        let scheme = ground.scheme();
        self.terminal.set_color_scheme(Some(scheme));
        let changed = self.scheme.replace(scheme) != Some(scheme);
        if !changed || !self.terminal.mode(Mode::COLOR_SCHEME_REPORT)? {
            return Ok(Vec::new());
        }
        let mut report = [0; 16];
        let length = scheme.encode_report(&mut report)?;
        Ok(report[..length].to_vec())
    }

    /// Queue effects of output from now on; see [`Engine::take_effects`].
    pub fn watch(&mut self) {
        self.watch = true;
        self.terminal
            .set_clipboard_write_policy(ClipboardWritePolicy::Allow);
    }

    /// Effects queued since the last call.
    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    /// Keep at most `lines` rows of scrollback, or all of them.
    pub fn set_scrollback_lines(&mut self, lines: Option<usize>) -> Result<()> {
        self.terminal.set_scrollback_max_lines(lines)?;
        Ok(())
    }

    /// Compress cold scrollback pages; storage only, the logical state is
    /// untouched. `full` scans every eligible page, else one bounded step.
    pub fn compress(&mut self, full: bool) -> Result<CompressionResult> {
        let mode = if full {
            CompressionMode::Full
        } else {
            CompressionMode::Incremental
        };
        Ok(self.terminal.compress(mode)?)
    }

    /// Changes whenever a pass could find new work: output, or history read back.
    pub fn compression_activity(&self) -> Result<CompressionActivity> {
        Ok(self.terminal.compression_activity()?)
    }

    pub fn restore(bytes: &[u8]) -> Result<Self> {
        let mut engine = Self::restore_whole(bytes)?;
        engine.set_scrollback_lines(Some(HELD_ROWS))?;
        Ok(engine)
    }

    /// Restore with every row, however many, and keep all that follow.
    pub fn restore_whole(bytes: &[u8]) -> Result<Self> {
        let mut decoder = snapshot::Decoder::from_slice(bytes);
        decoder.set_max_continuation_bytes(CONTINUATION_BYTES)?;
        decoder.set_retain_continuation(true)?;
        let terminal = decoder.decode().context("decode terminal snapshot")?;
        Size::new(terminal.cols()?, terminal.rows()?)?;
        let mut engine = Self::from_terminal(terminal)?;
        engine.terminal.events().for_each(drop);
        engine.set_scrollback_lines(None)?;
        Ok(engine)
    }

    pub fn apply(&mut self, event: &Event) -> Result<()> {
        self.apply_with_replies(event, false).map(|_| ())
    }

    pub(crate) fn apply_live(&mut self, event: &Event) -> Result<Live> {
        self.apply_with_replies(event, true)
    }

    fn apply_with_replies(&mut self, event: &Event, live: bool) -> Result<Live> {
        event.validate()?;
        let mut effects = Live::default();
        match event {
            Event::Output(bytes) => {
                let found = if live {
                    self.status.scan(bytes)
                } else {
                    Vec::new()
                };
                // Feed up to each status sequence, so a status reply follows
                // the replies to queries before it and precedes later ones.
                let mut start = 0;
                for (end, signal) in found {
                    self.write(&bytes[start..end])?;
                    effects.replies.extend(self.replies(live));
                    if signal == status::Signal::Query {
                        effects.replies.push(status::REPLY.to_vec());
                    }
                    effects.signals.push(signal);
                    start = end;
                }
                self.write(&bytes[start..])?;
            }
            Event::Resize(size) => {
                if size.cols != self.terminal.cols()? {
                    self.clear_prompt()?;
                }
                self.terminal
                    .resize(size.cols, size.rows, self.cell.0, self.cell.1)?;
                self.reported_size = *size;
            }
        }
        effects.replies.extend(self.replies(live));
        ensure!(
            !self.terminal.has_vt_processing_error()?,
            "terminal processing failed; reopen from the durable journal"
        );
        // Also enforce the invariant during journal replay, so verification
        // cannot report success for a terminal that inspection would reject.
        self.size()?;
        if live {
            effects.title = self.terminal.title()?.to_owned();
        }
        Ok(effects)
    }

    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        let mut start = 0;
        for (end, body) in self.sixel.feed(bytes) {
            self.feed(&bytes[start..end])?;
            self.show_sixel(&body)?;
            start = end;
        }
        self.feed(&bytes[start..])
    }

    fn show_sixel(&mut self, body: &[u8]) -> Result<()> {
        let Some(image) = sixel::decode(body) else {
            return Ok(());
        };
        let col = self.terminal.cursor_x()?;
        self.terminal.vt_write(&sixel::kitty(&image));
        self.terminal
            .vt_write(format!("\n\x1b[{}G", u32::from(col) + 1).as_bytes());
        Ok(())
    }

    fn feed(&mut self, bytes: &[u8]) -> Result<()> {
        // The pinned engine changes columns on SM/RM and mode restore
        // (CSI h/l/r). Split at those action boundaries so a query later
        // in this same batch sees the new geometry. A CSI opens only at `[`
        // or 0x9b and ends at its first byte in 0x40..=0x7e, so other text is
        // written whole. One may already be open from the previous event.
        //
        // Erasing the scrollback (CSI 3 J, or a full reset, ESC c) splits too:
        // the marks start over there.
        let mut open = true;
        let mut start = 0;
        for (index, &byte) in bytes.iter().enumerate() {
            let before = |byte| index == 0 || bytes[index - 1] == byte;
            if (byte == b'J' && open && before(b'3')) || (byte == b'c' && before(0x1b)) {
                self.feed_chunk(&bytes[start..=index])?;
                start = index + 1;
                self.erased()?;
            }
            match byte {
                b'[' | 0x9b => open = true,
                0x40..=0x7e if open => {
                    open = false;
                    if matches!(byte, b'h' | b'l' | b'r') {
                        self.feed_chunk(&bytes[start..=index])?;
                        start = index + 1;
                    }
                }
                _ => {}
            }
        }
        if start < bytes.len() {
            self.feed_chunk(&bytes[start..])?;
        }
        Ok(())
    }

    fn feed_chunk(&mut self, bytes: &[u8]) -> Result<()> {
        self.terminal.vt_write(bytes);
        if self.size()? != self.reported_size {
            self.reported_size = refresh_geometry(&mut self.terminal, self.cell)?;
        }
        Ok(())
    }

    /// Drain queued effects. Query replies, clipboard writes, bells, and
    /// notifications must never escape offline replay.
    fn replies(&mut self, live: bool) -> Vec<Vec<u8>> {
        let events: Vec<_> = self.terminal.events().collect();
        let mut replies = Vec::new();
        for event in events {
            match event {
                ghostty_vt::Event::PtyWrite(bytes) if live => replies.push(bytes),
                event if self.watch => self.effects.extend(effect(event)),
                _ => {}
            }
        }
        replies
    }

    /// Blank the shell prompt under the cursor before a width change, as kitty
    /// does. Reflow would wrap its padding onto extra rows, and the shell's
    /// redraw, which moves up by the prompt's old height, leaves them behind.
    /// Ghostty clears only after reflowing, and its C API disables even that.
    fn clear_prompt(&mut self) -> Result<()> {
        let terminal = &mut self.terminal;
        if !terminal.is_cursor_at_prompt()?
            || terminal.is_cursor_pending_wrap()?
            || terminal.mode(Mode::ORIGIN)?
        {
            return Ok(());
        }
        let (x, y) = (terminal.cursor_x()?, terminal.cursor_y()?);
        let mut top = y;
        loop {
            let row = terminal
                .grid_ref(Point::Active(PointCoordinate {
                    x: 0,
                    y: top.into(),
                }))?
                .row()?;
            match row.semantic_prompt()? {
                RowSemanticPrompt::Prompt => break,
                RowSemanticPrompt::Continuation if top > 0 => top -= 1,
                RowSemanticPrompt::Continuation => break,
                RowSemanticPrompt::None => return Ok(()),
            }
        }
        let clear = format!("\x1b[{};1H\x1b[J\x1b[{};{}H", top + 1, y + 1, x + 1);
        terminal.vt_write(clear.as_bytes());
        Ok(())
    }

    pub fn snapshot(&self) -> Result<Vec<u8>> {
        self.size()?;
        Ok(snapshot::encode(&self.terminal)
            .context("encode terminal snapshot")?
            .to_vec())
    }

    #[cfg(unix)]
    pub(crate) fn attachment_snapshot(&self) -> Result<Vec<u8>> {
        struct Limited(Vec<u8>);
        impl std::io::Write for Limited {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                let limit = crate::limits::limits().max_snapshot;
                if self.0.len() + bytes.len() > limit {
                    return Err(std::io::Error::other(format!(
                        "attachment snapshot exceeds {limit} bytes"
                    )));
                }
                self.0.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut bytes = Limited(Vec::new());
        snapshot::encode_to(&self.terminal, &mut bytes)
            .context("encode attachment snapshot (max_snapshot limit)")?;
        Ok(bytes.0)
    }

    /// Whether `other`, a restored copy or another replay, is in the same
    /// state. Once this engine is full they may have dropped different
    /// numbers of old rows, so only the rows both hold are compared.
    pub fn matches(&self, other: &Self) -> Result<bool> {
        let rows = self.terminal.total_rows()?;
        if self.holds_all() && rows <= HELD_ROWS {
            return Ok(self.view()? == other.view()?
                && self.comparison_state()? == other.comparison_state()?);
        }
        let screen = usize::from(self.size()?.rows);
        let rows = rows
            .min(other.terminal.total_rows()?)
            .saturating_sub(CUT_ROWS)
            .max(screen);
        Ok(self.size()? == other.size()?
            && self.cursor()? == other.cursor()?
            && self.terminal.active_screen()? == other.terminal.active_screen()?
            && self.terminal.title()? == other.terminal.title()?
            && self.state_of(Some(rows))? == other.state_of(Some(rows))?)
    }

    /// Rich comparison representation, not a persistence codec.
    pub fn comparison_state(&self) -> Result<Vec<u8>> {
        self.state_of(None)
    }

    /// [`Engine::comparison_state`] with only the newest `rows` rows.
    fn state_of(&self, rows: Option<usize>) -> Result<Vec<u8>> {
        let total = self.terminal.total_rows()?;
        let corner = |x: u16, y: usize| -> Result<_> {
            let y = u32::try_from(y)?;
            Ok(self
                .terminal
                .grid_ref(Point::Screen(PointCoordinate { x, y }))?)
        };
        let newest = rows
            .map(|rows| -> Result<_> {
                let first = corner(0, total.saturating_sub(rows))?;
                let last = corner(self.terminal.cols()? - 1, total - 1)?;
                Ok(Selection::new(first, last, false))
            })
            .transpose()?;
        let options = FormatterOptions::new()
            .with_format(Format::Vt)
            .with_palette(true)
            .with_modes(true)
            .with_scrolling_region(true)
            .with_tabstops(true)
            .with_pwd(true)
            .with_keyboard(true)
            .with_cursor(true)
            .with_style(true)
            .with_hyperlink(true)
            .with_protection(true)
            .with_kitty_keyboard(true)
            .with_charsets(true);
        let options = match &newest {
            Some(newest) => options.with_selection(newest),
            None => options,
        };
        let mut bytes = Vec::new();
        Formatter::new(&self.terminal, options)?.format_to(&mut bytes)?;
        bytes.extend(self.terminal.continuation()?);
        Ok(bytes)
    }

    pub fn view(&self) -> Result<TerminalView> {
        let size = self.size()?;
        let options = FormatterOptions::new()
            .with_format(Format::Plain)
            .with_trim(true);
        // Streaming also handles a blank screen: the binding's allocating
        // formatter treats a valid null/zero-length result as an allocation error.
        let mut text = Vec::new();
        Formatter::new(&self.terminal, options)?.format_to(&mut text)?;
        Ok(TerminalView {
            size,
            cursor_col: self.terminal.cursor_x()?,
            cursor_row: self.terminal.cursor_y()?,
            alternate_screen: self.terminal.active_screen()?
                == ghostty_vt::screen::Screen::Alternate,
            title: self.terminal.title()?.to_owned(),
            text: String::from_utf8_lossy(&text).into_owned(),
        })
    }

    /// The cursor's column and row on the screen, from 0.
    pub fn cursor(&self) -> Result<(u16, u16)> {
        Ok((self.terminal.cursor_x()?, self.terminal.cursor_y()?))
    }

    pub fn size(&self) -> Result<Size> {
        Size::new(self.terminal.cols()?, self.terminal.rows()?)
    }
}

/// A window-side effect of `event`, if it has one. Only OSC 52 writes reach
/// the clipboard: OSC 5522 carries a program name and expects a reply the
/// window cannot give.
fn effect(event: ghostty_vt::Event) -> Option<Effect> {
    match event {
        ghostty_vt::Event::Bell => Some(Effect::Bell),
        ghostty_vt::Event::ClipboardWrite(write) if write.name.is_empty() => {
            let text = write
                .contents
                .iter()
                .find(|content| content.mime.starts_with("text/plain"))
                .or(write.contents.first())
                .map(|content| String::from_utf8_lossy(&content.data).into_owned())
                .unwrap_or_default();
            Some(Effect::Clipboard {
                text,
                primary: write.location != ghostty_vt::terminal::ClipboardLocation::Standard,
            })
        }
        ghostty_vt::Event::DesktopNotification { title, body } => {
            Some(Effect::Notify { title, body })
        }
        _ => None,
    }
}

/// Install the PNG decoder once per thread: Ghostty keeps it per thread.
fn png_decoder() -> Result<()> {
    thread_local! {
        static SET: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if !SET.get() {
        ghostty_vt::kitty::graphics::set_png_decoder(Some(Box::new(
            ghostty_vt::kitty::graphics::RustPngDecoder::new(),
        )))?;
        SET.set(true);
    }
    Ok(())
}

fn configure(terminal: &mut Terminal) -> Result<Size> {
    // Applications query these colors even when no desktop viewer is attached.
    if terminal.default_fg_color()?.is_none() {
        terminal.set_default_fg_color(Some(rgb8(DEFAULT_FOREGROUND)))?;
    }
    if terminal.default_bg_color()?.is_none() {
        terminal.set_default_bg_color(Some(rgb8(DEFAULT_BACKGROUND)))?;
    }
    // Clipboard effects are unsupported. Deny at the protocol boundary so
    // acknowledged writes receive EPERM rather than a misleading DONE reply.
    terminal.set_clipboard_write_policy(ClipboardWritePolicy::Deny);
    terminal.set_continuation_max_bytes(CONTINUATION_BYTES)?;
    // Scrollback is bounded by rows, not bytes; see `HELD_ROWS`.
    terminal.set_scrollback_max_bytes(None)?;
    terminal.set_scrollback_max_lines(None)?;
    // Kitty graphics, with PNG decoded on whichever thread writes output.
    png_decoder()?;
    terminal.set_kitty_image_storage_limit(IMAGE_STORAGE)?;
    terminal.set_apc_max_bytes_kitty(Some(IMAGE_MAX_BYTES))?;
    terminal.set_kitty_image_from_file_allowed(true)?;
    terminal.set_device_attributes(Some(DeviceAttributes {
        primary: PrimaryDeviceAttributes::new(
            ConformanceLevel::LEVEL_2,
            &[
                DeviceAttributeFeature::SIXEL,
                DeviceAttributeFeature::ANSI_COLOR,
            ],
        ),
        ..DeviceAttributes::default()
    }));
    refresh_geometry(terminal, (0, 0))
}

const fn rgb8(value: u32) -> RgbColor {
    RgbColor {
        r: (value >> 16) as u8,
        g: (value >> 8) as u8,
        b: value as u8,
    }
}

fn refresh_geometry(terminal: &mut Terminal, cell: (u32, u32)) -> Result<Size> {
    let size = Size::new(terminal.cols()?, terminal.rows()?)?;
    // The binding caches size-query geometry outside the serialized terminal.
    // A same-grid resize initializes/refreshes it without reflow. Preserve
    // synchronized-output mode, which the resize API otherwise clears even
    // when merely restoring a snapshot or refreshing callback geometry.
    let synchronized = terminal.mode(Mode::SYNC_OUTPUT)?;
    terminal.resize(size.cols, size.rows, cell.0, cell.1)?;
    terminal.set_mode(Mode::SYNC_OUTPUT, synchronized)?;
    Ok(size)
}

/// Safe JSON inspection; escape sequences are never written to the host terminal.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct TerminalView {
    pub size: Size,
    pub cursor_col: u16,
    pub cursor_row: u16,
    pub alternate_screen: bool,
    pub title: String,
    pub text: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use ghostty_vt::terminal::Mode;

    #[test]
    fn terminal_color_queries_report_defaults_and_preserve_program_overrides() -> Result<()> {
        let mut engine = Engine::new(Size::new(80, 24)?)?;
        let query = Event::Output(b"\x1b]10;?\x07\x1b]11;?\x07".to_vec());
        let defaults = engine.apply_live(&query)?.replies.concat();
        assert_eq!(
            defaults,
            b"\x1b]10;rgb:e2e2/e3e3/e8e8\x07\x1b]11;rgb:1d1d/1e1e/2222\x07"
        );

        engine.apply(&Event::Output(b"\x1b]11;#123456\x07".to_vec()))?;
        let mut restored = Engine::restore(&engine.snapshot()?)?;
        assert_eq!(
            restored.apply_live(&query)?.replies.concat(),
            b"\x1b]10;rgb:e2e2/e3e3/e8e8\x07\x1b]11;rgb:1212/3434/5656\x07"
        );
        restored.apply(&Event::Output(b"\x1b]111\x07".to_vec()))?;
        assert_eq!(restored.apply_live(&query)?.replies.concat(), defaults);
        Ok(())
    }

    #[test]
    fn programs_are_told_the_windows_colors_and_when_they_swap() -> Result<()> {
        const LIGHT: Ground = Ground {
            foreground: 0x23242b,
            background: 0xfbfbfd,
        };
        let mut engine = Engine::new(Size::new(80, 24)?)?;
        assert!(engine.set_ground(LIGHT)?.is_empty(), "nobody asked");
        let query = Event::Output(b"\x1b]11;?\x07\x1b[?996n".to_vec());
        assert_eq!(
            engine.apply_live(&query)?.replies.concat(),
            b"\x1b]11;rgb:fbfb/fbfb/fdfd\x07\x1b[?997;2n"
        );

        engine.apply(&Event::Output(b"\x1b[?2031h".to_vec()))?;
        assert!(engine.set_ground(LIGHT)?.is_empty(), "nothing changed");
        let dark = Ground {
            foreground: DEFAULT_FOREGROUND,
            background: DEFAULT_BACKGROUND,
        };
        assert_eq!(engine.set_ground(dark)?, b"\x1b[?997;1n");

        // The colours are the window's, so a saved recording still matches.
        let restored = Engine::restore(&engine.snapshot()?)?;
        assert_eq!(engine.comparison_state()?, restored.comparison_state()?);
        Ok(())
    }

    #[test]
    fn size_reports_work_on_creation_and_after_restore_without_resetting_modes() -> Result<()> {
        let mut engine = Engine::new(Size::new(80, 24)?)?;
        let query = Event::Output(b"\x1b[18t".to_vec());
        assert_eq!(
            engine.apply_live(&query)?.replies.concat(),
            b"\x1b[8;24;80t"
        );
        engine.apply(&Event::Output(b"\x1b[?2026h\x1b[18".to_vec()))?;
        let mut restored = Engine::restore(&engine.snapshot()?)?;
        assert!(restored.terminal.mode(Mode::SYNC_OUTPUT)?);
        assert_eq!(
            restored
                .apply_live(&Event::Output(b"t".to_vec()))?
                .replies
                .concat(),
            b"\x1b[8;24;80t"
        );
        assert!(restored.terminal.mode(Mode::SYNC_OUTPUT)?);
        Ok(())
    }

    #[test]
    fn status_queries_are_answered_in_order_and_only_live() -> Result<()> {
        // Claude Code sends the status query, then a cursor report as a
        // sentinel: the status reply has to arrive first.
        let probe = b"\x1b[6n\x1b]7501;?\x1b\\\x1b[6n\x1b]7501;state=working:app=claude-code\x07";
        let mut engine = Engine::new(Size::new(80, 24)?)?;
        let live = engine.apply_live(&Event::Output(probe.to_vec()))?;
        assert_eq!(
            live.replies.concat(),
            [&b"\x1b[1;1R"[..], status::REPLY, b"\x1b[1;1R"].concat()
        );
        assert!(matches!(
            live.signals.as_slice(),
            [status::Signal::Query, status::Signal::Report(report)]
                if report.state == Some(status::State::Working)
        ));
        // Replay neither answers nor reports.
        let mut replay = Engine::new(Size::new(80, 24)?)?;
        replay.apply(&Event::Output(probe.to_vec()))?;
        assert_eq!(replay.view()?, engine.view()?);
        Ok(())
    }

    #[test]
    fn size_reports_follow_output_resizes_within_the_same_batch() -> Result<()> {
        let stream = b"\x1b[?40h\x1b[?3h\x1b[18t\x1b[?3l\x1b[18t\x1b[?3s\x1b[?3h\x1b[?3r\x1b[18t";
        for cut in 0..=stream.len() {
            let mut engine = Engine::new(Size::new(80, 24)?)?;
            engine.apply(&Event::Resize(Size::new(100, 40)?))?;
            let mut replies = Vec::new();
            for bytes in [&stream[..cut], &stream[cut..]] {
                if !bytes.is_empty() {
                    replies.extend(
                        engine
                            .apply_live(&Event::Output(bytes.to_vec()))?
                            .replies
                            .concat(),
                    );
                }
            }
            assert_eq!(
                replies, b"\x1b[8;40;132t\x1b[8;40;80t\x1b[8;40;80t",
                "cut {cut}"
            );
        }
        Ok(())
    }

    /// Streams of sequence fragments, plain text and stray bytes, cut anywhere.
    fn fragments(seed: u64) -> Vec<Vec<u8>> {
        const PARTS: [&[u8]; 24] = [
            b"hello world",
            b"\x1b[?40h",
            b"\x1b[?3h",
            b"\x1b[?3l",
            b"\x1b[?3s",
            b"\x1b[?3r",
            b"\x1b[18t",
            b"\x1b[?3",
            b"\x1b[",
            b"\x1b",
            b"h",
            b"l",
            b"r",
            b"[",
            b"\x9b?3h",
            b"\x7f",
            b"\x18",
            b"\r\n",
            b"\x1bc",
            b"\x1b]7501;?\x07",
            b"\x1b]0;[h\x07",
            b"\x1bPq~\x1b\\",
            b"\x1b\\",
            "雛é".as_bytes(),
        ];
        let mut state = seed;
        let mut next = |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as usize % below
        };
        let bytes: Vec<u8> = (0..60)
            .flat_map(|_| PARTS[next(PARTS.len())])
            .copied()
            .collect();
        let mut rest = &bytes[..];
        let mut chunks = Vec::new();
        while !rest.is_empty() {
            let (chunk, after) = rest.split_at((next(40) + 1).min(rest.len()));
            chunks.push(chunk.to_vec());
            rest = after;
        }
        chunks
    }

    #[test]
    fn splitting_only_at_sequence_ends_matches_splitting_at_every_letter() -> Result<()> {
        for seed in 1..=300 {
            let mut engine = Engine::new(Size::new(100, 10)?)?;
            let mut every = Engine::new(Size::new(100, 10)?)?;
            for chunk in fragments(seed) {
                engine.feed(&chunk)?;
                for part in chunk.split_inclusive(|byte| matches!(byte, b'h' | b'l' | b'r')) {
                    every.feed_chunk(part)?;
                }
                assert_eq!(engine.replies(true), every.replies(true), "seed {seed}");
            }
            assert_eq!(
                engine.comparison_state()?,
                every.comparison_state()?,
                "seed {seed}"
            );
        }
        Ok(())
    }

    #[test]
    fn scanners_find_the_same_in_a_chunk_as_byte_by_byte() {
        for seed in 1..=300 {
            let (mut status, mut status_slow) =
                (status::Scanner::default(), status::Scanner::default());
            let (mut sixel, mut sixel_slow) = (sixel::Scanner::new(64), sixel::Scanner::new(64));
            for chunk in fragments(seed) {
                let bytes = || chunk.chunks(1).enumerate();
                let signals: Vec<_> = bytes()
                    .flat_map(|(at, byte)| {
                        status_slow
                            .scan(byte)
                            .into_iter()
                            .map(move |f| (at + 1, f.1))
                    })
                    .collect();
                assert_eq!(status.scan(&chunk), signals, "seed {seed}");
                let images: Vec<_> = bytes()
                    .flat_map(|(at, byte)| {
                        sixel_slow
                            .feed(byte)
                            .into_iter()
                            .map(move |f| (at + 1, f.1))
                    })
                    .collect();
                assert_eq!(sixel.feed(&chunk), images, "seed {seed}");
            }
        }
    }

    /// zsh's redraw after SIGWINCH for a two-line prompt whose first line is
    /// padded to the full width, as captured from a live session.
    fn zsh_prompt(cols: usize, redraw: bool) -> Vec<u8> {
        let start: &[u8] = if redraw {
            b"\r\r\x1b[A\x1b[A"
        } else {
            b"\x1b]133;A\x07\r"
        };
        [
            start,
            b"\x1b[0m\x1b[J\r\n\x1b[1;34m~\x1b[0m \x1b[1;30m",
            " ".repeat(cols - 2).as_bytes(),
            b"\x1b[0m\r\n\x1b[32m\xe2\x9d\xaf\x1b[0m ",
        ]
        .concat()
    }

    #[test]
    fn resizing_at_a_full_width_prompt_adds_no_lines() -> Result<()> {
        let mut engine = Engine::new(Size::new(80, 24)?)?;
        engine.apply(&Event::Output(b"output\r\n".to_vec()))?;
        engine.apply(&Event::Output(zsh_prompt(80, false)))?;
        let before = engine.view()?;
        for cols in [70, 50, 60, 80] {
            engine.apply(&Event::Resize(Size::new(cols, 24)?))?;
            engine.apply(&Event::Output(zsh_prompt(usize::from(cols), true)))?;
        }
        let after = engine.view()?;
        assert_eq!(after.text, before.text);
        assert_eq!(after.cursor_row, before.cursor_row);
        Ok(())
    }

    #[test]
    fn resizing_keeps_command_output_and_earlier_prompts() -> Result<()> {
        let mut engine = Engine::new(Size::new(20, 10)?)?;
        engine.apply(&Event::Output(
            b"\x1b]133;A\x07$ ls\r\n\x1b]133;C\x07wide output line here\r\n".to_vec(),
        ))?;
        engine.apply(&Event::Output(b"\x1b]133;A\x07$ ".to_vec()))?;
        let running = b"\r$ top\r\n\x1b]133;C\x07still running";
        for (cols, output) in [(12, &b"\r$ "[..]), (30, running), (15, b"!")] {
            engine.apply(&Event::Resize(Size::new(cols, 10)?))?;
            engine.apply(&Event::Output(output.to_vec()))?;
        }
        let text = engine.view()?.text.replace('\n', "");
        assert_eq!(text, "$ lswide output line here$ topstill running!");
        Ok(())
    }

    #[test]
    fn unsupported_clipboard_writes_are_denied_instead_of_acknowledged() -> Result<()> {
        let transaction = concat!(
            "\x1b]5522;type=write:id=blocked\x1b\\",
            "\x1b]5522;type=wdata:mime=dGV4dC9wbGFpbg==;aGk=\x1b\\",
            "\x1b]5522;type=wdata\x1b\\"
        );
        let fresh = Engine::new(Size::new(80, 24)?)?;
        for mut engine in [
            Engine::new(Size::new(80, 24)?)?,
            Engine::restore(&fresh.snapshot()?)?,
        ] {
            let replies = engine
                .apply_live(&Event::Output(transaction.as_bytes().to_vec()))?
                .replies
                .concat();
            assert_eq!(
                replies,
                b"\x1b]5522;type=write:status=EPERM:id=blocked\x1b\\"
            );
            engine.apply(&Event::Output(transaction.as_bytes().to_vec()))?;
            assert_eq!(
                engine
                    .apply_live(&Event::Output(b"\x1b[6n".to_vec()))?
                    .replies
                    .concat(),
                b"\x1b[1;1R"
            );
        }
        Ok(())
    }
}
