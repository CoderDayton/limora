use clipboard_rs::{Clipboard, ClipboardContext};
use std::sync::{Mutex, OnceLock};

static SYSTEM: OnceLock<Option<Mutex<ClipboardContext>>> = OnceLock::new();

pub(crate) fn copy_image(image: &gpui::Image) -> Result<(), String> {
    let system = SYSTEM
        .get_or_init(|| ClipboardContext::new().ok().map(Mutex::new))
        .as_ref()
        .ok_or("no system clipboard")?;
    let system = system.lock().map_err(|_| "the clipboard is busy")?;
    system
        .set_buffer(image.format.mime_type(), image.bytes.clone())
        .map_err(|error| error.to_string())
}
