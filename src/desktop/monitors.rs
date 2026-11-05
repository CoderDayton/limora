//! Physical monitor sizes, which GPUI 0.2.2 does not expose: on Wayland it drops
//! `wl_output`'s millimetres, and on X11 it reports all monitors as one screen.
//! Each is read over a second connection: `wl_output` on Wayland, RandR on X11.
use gpui::{App, Window};

/// One monitor as the display server reports it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Monitor {
    /// Connector name, such as `DP-3` or `eDP-1`.
    pub name: String,
    /// Current mode in device pixels.
    pub pixels: (u32, u32),
    /// Physical size; zero or nonsense when the EDID is missing or wrong.
    pub millimetres: (u32, u32),
}

/// Finds the monitor a window is on. Holds what it can between calls so window
/// moves stay cheap.
pub(super) enum Probe {
    /// Known outputs, and the last display id a relist failed to find.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    Wayland(Vec<Monitor>, Option<uuid::Uuid>),
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    X11(Box<x11::Session>),
    Unavailable,
}

impl Probe {
    pub fn new() -> Self {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        {
            if gpui::guess_compositor() == "Wayland" {
                return Self::Wayland(wayland::monitors().unwrap_or_default(), None);
            }
            if let Ok(session) = x11::Session::connect() {
                return Self::X11(Box::new(session));
            }
        }
        Self::Unavailable
    }

    pub fn monitor(&mut self, window: &Window, cx: &App) -> Option<Monitor> {
        match self {
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            Self::Wayland(monitors, missed) => {
                let id = window.display(cx)?.uuid().ok()?;
                let find = |monitors: &[Monitor]| {
                    monitors
                        .iter()
                        .find(|monitor| wayland::display_id(&monitor.name) == id)
                        .cloned()
                };
                find(monitors).or_else(|| {
                    // A monitor plugged in after start; list again once per id.
                    if *missed == Some(id) {
                        return None;
                    }
                    *monitors = wayland::monitors().unwrap_or_default();
                    let found = find(monitors);
                    *missed = found.is_none().then_some(id);
                    found
                })
            }
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            Self::X11(session) => session.monitor().ok().flatten(),
            Self::Unavailable => {
                let _ = (window, cx);
                None
            }
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod wayland {
    use super::Monitor;
    use anyhow::Result;
    use wayland_client::{
        Connection, Dispatch, QueueHandle, WEnum,
        globals::{GlobalListContents, registry_queue_init},
        protocol::{wl_output, wl_registry},
    };

    /// GPUI's id for a Wayland display, derived from the output name.
    pub fn display_id(name: &str) -> uuid::Uuid {
        uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_DNS, name.as_bytes())
    }

    #[derive(Default)]
    struct Outputs(Vec<Partial>);

    #[derive(Default)]
    struct Partial {
        name: Option<String>,
        pixels: Option<(i32, i32)>,
        millimetres: (i32, i32),
    }

    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Outputs {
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

    impl Dispatch<wl_output::WlOutput, usize> for Outputs {
        fn event(
            outputs: &mut Self,
            _: &wl_output::WlOutput,
            event: wl_output::Event,
            index: &usize,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            let Some(output) = outputs.0.get_mut(*index) else {
                return;
            };
            match event {
                wl_output::Event::Geometry {
                    physical_width,
                    physical_height,
                    ..
                } => output.millimetres = (physical_width, physical_height),
                wl_output::Event::Mode {
                    flags: WEnum::Value(flags),
                    width,
                    height,
                    ..
                } if flags.contains(wl_output::Mode::Current) => {
                    output.pixels = Some((width, height));
                }
                wl_output::Event::Name { name } => output.name = Some(name),
                _ => {}
            }
        }
    }

    /// Every output with a name (`wl_output` v4), which is how GPUI identifies them.
    pub fn monitors() -> Result<Vec<Monitor>> {
        let connection = Connection::connect_to_env()?;
        let (globals, mut queue) = registry_queue_init::<Outputs>(&connection)?;
        let handle = queue.handle();
        let mut outputs = Outputs::default();
        for global in globals.contents().clone_list() {
            if global.interface == "wl_output" && global.version >= 4 {
                let index = outputs.0.len();
                outputs.0.push(Partial::default());
                globals.registry().bind::<wl_output::WlOutput, _, _>(
                    global.name,
                    4,
                    &handle,
                    index,
                );
            }
        }
        queue.roundtrip(&mut outputs)?;
        Ok(outputs
            .0
            .into_iter()
            .filter_map(|output| {
                let (width, height) = output.pixels?;
                Some(Monitor {
                    name: output.name?,
                    pixels: (width.max(0) as u32, height.max(0) as u32),
                    millimetres: (
                        output.millimetres.0.max(0) as u32,
                        output.millimetres.1.max(0) as u32,
                    ),
                })
            })
            .collect())
    }

    #[cfg(test)]
    mod tests {
        /// Needs a Wayland session: `cargo test --features desktop -- --ignored`.
        #[test]
        #[ignore]
        fn lists_live_outputs() {
            let monitors = super::monitors().unwrap();
            eprintln!("{monitors:#?}");
            assert!(monitors.iter().all(|monitor| !monitor.name.is_empty()));
            assert!(!monitors.is_empty());
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod x11 {
    use super::Monitor;
    use anyhow::{Context, Result};
    use x11rb::{
        connection::Connection,
        protocol::{
            randr::ConnectionExt as _,
            xproto::{AtomEnum, ConnectionExt as _, Window},
        },
        rust_connection::RustConnection,
    };

    pub struct Session {
        connection: RustConnection,
        root: Window,
        /// This process's top-level window, once found.
        window: Option<Window>,
    }

    impl Session {
        pub fn connect() -> Result<Self> {
            let (connection, screen) = x11rb::connect(None)?;
            let root = connection.setup().roots[screen].root;
            Ok(Self {
                connection,
                root,
                window: None,
            })
        }

        /// GPUI 0.2.2's X11 window has no raw handle (it panics), so find the
        /// window by the `_NET_WM_PID` GPUI sets on it. Limora opens one window
        /// per process.
        fn find_window(&self) -> Result<Option<Window>> {
            let connection = &self.connection;
            let atom = |name: &[u8]| -> Result<u32> {
                Ok(connection.intern_atom(false, name)?.reply()?.atom)
            };
            let (clients, pid) = (atom(b"_NET_CLIENT_LIST")?, atom(b"_NET_WM_PID")?);
            let listed = connection
                .get_property(false, self.root, clients, AtomEnum::WINDOW, 0, u32::MAX)?
                .reply()?;
            let mut windows: Vec<Window> = listed.value32().into_iter().flatten().collect();
            if windows.is_empty() {
                windows = connection.query_tree(self.root)?.reply()?.children;
            }
            for window in windows {
                let owner = connection
                    .get_property(false, window, pid, AtomEnum::CARDINAL, 0, 1)?
                    .reply()?;
                if owner.value32().and_then(|mut values| values.next()) == Some(std::process::id())
                {
                    return Ok(Some(window));
                }
            }
            Ok(None)
        }

        /// The RandR monitor holding the window's center, read fresh each time
        /// so hotplug and layout changes are seen.
        pub fn monitor(&mut self) -> Result<Option<Monitor>> {
            let connection = &self.connection;
            let geometry = match self.window.map(|id| connection.get_geometry(id)) {
                Some(Ok(cookie)) => cookie.reply().ok(),
                _ => None,
            };
            let (id, geometry) = match (self.window, geometry) {
                (Some(id), Some(geometry)) => (id, geometry),
                _ => {
                    let Some(id) = self.find_window()? else {
                        return Ok(None);
                    };
                    self.window = Some(id);
                    (id, self.connection.get_geometry(id)?.reply()?)
                }
            };
            let connection = &self.connection;
            let origin = connection
                .translate_coordinates(id, self.root, 0, 0)?
                .reply()?;
            let center = (
                i32::from(origin.dst_x) + i32::from(geometry.width) / 2,
                i32::from(origin.dst_y) + i32::from(geometry.height) / 2,
            );
            let monitors = connection
                .randr_get_monitors(self.root, true)?
                .reply()
                .context("RandR 1.5 monitors")?
                .monitors;
            let Some(info) = monitors.iter().find(|monitor| {
                let (x, y) = (i32::from(monitor.x), i32::from(monitor.y));
                (x..x + i32::from(monitor.width)).contains(&center.0)
                    && (y..y + i32::from(monitor.height)).contains(&center.1)
            }) else {
                return Ok(None);
            };
            let name = connection.get_atom_name(info.name)?.reply()?.name;
            Ok(Some(Monitor {
                name: String::from_utf8_lossy(&name).into_owned(),
                pixels: (u32::from(info.width), u32::from(info.height)),
                millimetres: (info.width_in_millimeters, info.height_in_millimeters),
            }))
        }
    }
}
