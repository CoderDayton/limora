//! The window's log: records from Limora's libraries (GPUI among them),
//! down to Settings → Advanced → Log level. The window runs detached with
//! stderr discarded, so records go to `limora.log` in the data folder,
//! started fresh each launch; stderr only if that file can't be opened.
use log::{LevelFilter, Log, Metadata, Record};
use std::{fs::File, io::Write, sync::Mutex};

struct Logger(Mutex<Option<File>>);

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = format!(
            "limora: {} {}: {}",
            record.level(),
            record.target(),
            record.args()
        );
        match self.0.lock().ok().as_deref_mut().and_then(Option::as_mut) {
            Some(file) => {
                let _ = writeln!(file, "{line}");
            }
            None => eprintln!("{line}"),
        }
    }

    fn flush(&self) {
        if let Some(file) = self.0.lock().ok().as_deref_mut().and_then(Option::as_mut) {
            let _ = file.flush();
        }
    }
}

fn level(name: &str) -> LevelFilter {
    match name {
        "Error" => LevelFilter::Error,
        "Info" => LevelFilter::Info,
        "Debug" => LevelFilter::Debug,
        _ => LevelFilter::Warn,
    }
}

/// Log from here on, at the setting's level.
pub(crate) fn init(name: &str) {
    static LOGGER: Logger = Logger(Mutex::new(None));
    let file = limora_core::default_root()
        .ok()
        .and_then(|root| std::fs::create_dir_all(&root).ok().map(|_| root))
        .and_then(|root| File::create(root.join("limora.log")).ok());
    if let Ok(mut slot) = LOGGER.0.lock() {
        *slot = file;
    }
    let _ = log::set_logger(&LOGGER);
    set_level(name);
}

pub(crate) fn set_level(name: &str) {
    log::set_max_level(level(name));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_choice_has_its_level_and_anything_else_warns() {
        assert_eq!(level("Error"), LevelFilter::Error);
        assert_eq!(level("Info"), LevelFilter::Info);
        assert_eq!(level("Debug"), LevelFilter::Debug);
        assert_eq!(level("Warn"), LevelFilter::Warn);
        assert_eq!(level("bogus"), LevelFilter::Warn);
    }
}
