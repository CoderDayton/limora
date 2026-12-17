//! Raising the window for a click that happened outside it.
use gpui::Window;

/// Focuses and unminimizes `window`. On Wayland only `token`, issued for the
/// click, is allowed to: GPUI's own request has no press to show and only
/// marks the window as demanding attention.
pub(crate) fn activate(window: &Window, token: Option<String>) {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if token.is_some_and(|token| wayland::activate(window, token).is_some()) {
        return;
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    let _ = token;
    window.activate_window();
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod wayland {
    use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
    use wayland_backend::client::{Backend, ObjectId};
    use wayland_client::{
        Connection, Dispatch, Proxy, QueueHandle, delegate_noop,
        globals::{GlobalListContents, registry_queue_init},
        protocol::{wl_registry, wl_surface::WlSurface},
    };
    use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

    struct State;

    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
        fn event(
            _: &mut Self,
            _: &wl_registry::WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    delegate_noop!(State: XdgActivationV1);

    pub fn activate(window: &Window, token: String) -> Option<()> {
        // GPUI's inherent `window_handle` is its own id, not the raw one.
        let RawWindowHandle::Wayland(surface) =
            HasWindowHandle::window_handle(window).ok()?.as_raw()
        else {
            return None;
        };
        let RawDisplayHandle::Wayland(display) =
            HasDisplayHandle::display_handle(window).ok()?.as_raw()
        else {
            return None;
        };
        // SAFETY: both pointers are GPUI's live display and this window's live
        // surface, and nothing made from them outlives this call.
        let (connection, id) = unsafe {
            let backend = Backend::from_foreign_display(display.display.as_ptr().cast());
            let id = ObjectId::from_ptr(WlSurface::interface(), surface.surface.as_ptr().cast());
            (Connection::from_backend(backend), id.ok()?)
        };
        let surface = WlSurface::from_id(&connection, id).ok()?;
        let (globals, queue) = registry_queue_init::<State>(&connection).ok()?;
        let activation: XdgActivationV1 = globals.bind(&queue.handle(), 1..=1, ()).ok()?;
        activation.activate(token, &surface);
        activation.destroy();
        connection.flush().ok()
    }

    use gpui::Window;
}
