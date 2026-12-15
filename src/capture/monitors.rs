//! The monitors of the X server (XWayland under Wayland) and the one the game is on.
//!
//! The layer-shell overlay must go on the game's monitor and place Snap-it labels in its
//! coordinates. Warframe is an X window, so its position is known in X pixels only. XWayland
//! names each RandR monitor after its Wayland output (such as `DP-1`), which links the two.

/// A monitor in the coordinates of the X server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XMonitor {
    /// The RandR monitor name; under XWayland the name of the Wayland output.
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl XMonitor {
    /// The area shared with the rectangle at `(x, y)` of size `width` × `height`, in pixels.
    fn overlap(&self, x: i32, y: i32, width: u32, height: u32) -> i64 {
        let span = |start: i32, size: u32, other_start: i32, other_size: u32| {
            let end = i64::from(start) + i64::from(size);
            let other_end = i64::from(other_start) + i64::from(other_size);
            (end.min(other_end) - i64::from(start.max(other_start))).max(0)
        };
        span(self.x, self.width, x, width) * span(self.y, self.height, y, height)
    }
}

/// The monitor that shows the most of the rectangle at `(x, y)` of size `width` × `height`.
/// `None` if no monitor shows any of it.
pub fn monitor_of_rect(
    monitors: &[XMonitor],
    (x, y, width, height): (i32, i32, u32, u32),
) -> Option<&XMonitor> {
    monitors
        .iter()
        .map(|monitor| (monitor.overlap(x, y, width, height), monitor))
        .filter(|(area, _)| *area > 0)
        .max_by_key(|(area, _)| *area)
        .map(|(_, monitor)| monitor)
}

/// The active monitors of the X server, in RandR order (the order xcap lists them in).
///
/// # Errors
/// Fails if there is no X server or it has no RandR extension.
#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
pub fn x_monitors() -> anyhow::Result<Vec<XMonitor>> {
    use anyhow::Context as _;

    let (connection, screen) =
        xcb::Connection::connect_with_extensions(None, &[xcb::Extension::RandR], &[])
            .context("cannot connect to the X server")?;
    let root = usize::try_from(screen)
        .ok()
        .and_then(|screen| connection.get_setup().roots().nth(screen))
        .context("the X server has no such screen")?
        .root();
    let reply = connection
        .wait_for_reply(connection.send_request(&xcb::randr::GetMonitors {
            window: root,
            get_active: true,
        }))
        .context("RandR GetMonitors")?;
    let mut monitors = Vec::new();
    for info in reply.monitors() {
        let name = connection
            .wait_for_reply(connection.send_request(&xcb::x::GetAtomName { atom: info.name() }))
            .map_or_else(|_| String::new(), |name| name.name().to_utf8().into_owned());
        monitors.push(XMonitor {
            name,
            x: i32::from(info.x()),
            y: i32::from(info.y()),
            width: u32::from(info.width()),
            height: u32::from(info.height()),
        });
    }
    Ok(monitors)
}

/// There is no X server to ask elsewhere.
///
/// # Errors
/// Never fails.
#[cfg(not(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
)))]
pub fn x_monitors() -> anyhow::Result<Vec<XMonitor>> {
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(name: &str, x: i32) -> XMonitor {
        XMonitor {
            name: name.to_string(),
            x,
            y: 0,
            width: 1920,
            height: 1080,
        }
    }

    #[test]
    fn the_monitor_with_most_of_the_window_is_chosen() {
        let monitors = [monitor("DP-1", 0), monitor("HDMI-A-1", 1920)];
        let fullscreen_right = (1920, 0, 1920, 1080);
        assert_eq!(
            monitor_of_rect(&monitors, fullscreen_right).map(|m| m.name.as_str()),
            Some("HDMI-A-1")
        );
        // Mostly on the left monitor.
        let straddling = (1000, 100, 1200, 800);
        assert_eq!(
            monitor_of_rect(&monitors, straddling).map(|m| m.name.as_str()),
            Some("DP-1")
        );
        assert_eq!(monitor_of_rect(&monitors, (5000, 0, 100, 100)), None);
    }
}
