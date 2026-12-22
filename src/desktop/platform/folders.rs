//! The system folder picker, opened on a chosen folder. GPUI's own picker
//! has no start folder; it stays in use off Linux and without one.
use anyhow::Result;
use gpui::{App, PathPromptOptions, SharedString, Window};
use std::path::PathBuf;

/// Ask for one folder, starting in `start` if that is a folder. `None` when
/// the picker was cancelled.
pub(crate) fn pick(
    start: PathBuf,
    accept: &'static str,
    window: &Window,
    cx: &App,
) -> impl Future<Output = Result<Option<PathBuf>>> + use<> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    let handles = portal::handles(window);
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    let _ = window;
    let plain = !cfg!(any(target_os = "linux", target_os = "freebsd")) || !start.is_dir();
    let picked = plain.then(|| {
        cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(SharedString::from(accept)),
        })
    });
    async move {
        if let Some(picked) = picked {
            return match picked.await {
                Ok(paths) => Ok(paths?.and_then(|paths| paths.into_iter().next())),
                Err(_) => Ok(None),
            };
        }
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        return portal::pick(start, accept, handles).await;
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        Ok(None)
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod portal {
    use anyhow::Result;
    use ashpd::{WindowIdentifier, desktop::file_chooser::OpenFileRequest};
    use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
    use std::path::PathBuf;

    pub type Handles = Option<(RawWindowHandle, RawDisplayHandle)>;

    /// The window the picker belongs to.
    pub fn handles(window: &gpui::Window) -> Handles {
        // GPUI's inherent `window_handle` is its own id, not the raw one.
        Some((
            HasWindowHandle::window_handle(window).ok()?.as_raw(),
            HasDisplayHandle::display_handle(window).ok()?.as_raw(),
        ))
    }

    pub async fn pick(
        start: PathBuf,
        accept: &'static str,
        handles: Handles,
    ) -> Result<Option<PathBuf>> {
        let parent = match &handles {
            Some((window, display)) => {
                WindowIdentifier::from_raw_handle(window, Some(display)).await
            }
            None => None,
        };
        let request = OpenFileRequest::default()
            .identifier(parent)
            .modal(true)
            .title("Open Folder")
            .accept_label(accept)
            .multiple(false)
            .directory(true)
            .current_folder(start)?
            .send()
            .await?;
        match request.response() {
            Ok(files) => Ok(files
                .uris()
                .first()
                .map(|uri| crate::desktop::editor::servers::uri_path(uri.as_str()))),
            Err(ashpd::Error::Response(_)) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
}
