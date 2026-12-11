//! Whether `r-interface play`'s window runs on a Windows desktop of its own rather than the one on the monitors (the input
//! desktop): a check that runs while someone works at the PC starts the window there (CreateDesktop, the process started
//! with `STARTUPINFO.lpDesktop`), where nothing of it is shown and nothing reaches it but the window messages posted to it.
//!
//! The cursor, its clip and the gamepads belong to the window station, which that desktop shares with the one on the
//! monitors, so such a window leaves them alone ([`OwnDesktop`]): it opens without being activated (winit clips the
//! shared cursor for an active window), never grabs or moves the cursor (a locked mouse's), and reads no gamepads. And
//! as no display paces a present there, it paces its own frames at the monitor's rate, as vsync does on the monitors.
//!
//! `R_INTERFACE_PLAY_OWN_DESKTOP=0`: the window behaves as on the monitors wherever it runs.

use std::time::Duration;

/// The window's desktop when it isn't the one on the monitors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnDesktop {
    pub name: String,
}

impl OwnDesktop {
    /// The calling thread's desktop, when it is a desktop of its own (the module's docs). The desktop the PC's user works
    /// on (`Default`) never is, even when the input desktop can't be read (a locked PC's).
    pub fn of_this_thread() -> Option<Self> {
        if std::env::var("R_INTERFACE_PLAY_OWN_DESKTOP").as_deref() == Ok("0") {
            return None;
        }
        let (mine, shown) = imp::desktops()?;
        own(&mine, shown.as_deref()).then_some(Self { name: mine })
    }
}

/// Whether a thread on desktop `mine` is on one of its own, the input desktop being `shown` (None: unreadable).
fn own(mine: &str, shown: Option<&str>) -> bool {
    !mine.eq_ignore_ascii_case("Default") && shown.is_none_or(|shown| !mine.eq_ignore_ascii_case(shown))
}

/// The time a frame takes at the monitor's rate (`millihertz`, winit's refresh rate; none or 0: 60 Hz).
pub fn frame_period(millihertz: Option<u32>) -> Duration {
    let hertz = millihertz.filter(|&rate| rate >= 1000).map_or(60.0, |rate| f64::from(rate) / 1000.0);
    Duration::from_secs_f64(1.0 / hertz)
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::System::{
        StationsAndDesktops::{CloseDesktop, DESKTOP_READOBJECTS, GetThreadDesktop, GetUserObjectInformationW, HDESK, OpenInputDesktop, UOI_NAME},
        Threading::GetCurrentThreadId,
    };

    fn name(desktop: HDESK) -> Option<String> {
        if desktop.is_null() {
            return None;
        }
        let mut buffer = [0u16; 256];
        let mut needed = 0u32;
        // SAFETY: a desktop handle, and the buffer's size in bytes
        let read = unsafe { GetUserObjectInformationW(desktop, UOI_NAME, buffer.as_mut_ptr().cast(), (buffer.len() * 2) as u32, &mut needed) };
        if read == 0 {
            return None;
        }
        let end = buffer.iter().position(|&unit| unit == 0).unwrap_or(buffer.len());
        Some(String::from_utf16_lossy(&buffer[..end]))
    }

    /// The calling thread's desktop's name, and the input desktop's (None when it can't be opened).
    pub(super) fn desktops() -> Option<(String, Option<String>)> {
        // SAFETY: the thread's own desktop handle, which isn't closed
        let mine = name(unsafe { GetThreadDesktop(GetCurrentThreadId()) })?;
        // SAFETY: opened only to read its name, then closed
        let input = unsafe { OpenInputDesktop(0, 0, DESKTOP_READOBJECTS) };
        let shown = name(input);
        if !input.is_null() {
            // SAFETY: the handle opened above
            unsafe { CloseDesktop(input) };
        }
        Some((mine, shown))
    }
}

#[cfg(not(windows))]
mod imp {
    pub(super) fn desktops() -> Option<(String, Option<String>)> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A desktop made for a check is the window's own; the user's desktop never is, readable input desktop or not.
    #[test]
    fn only_a_desktop_other_than_the_users_is_the_windows_own() {
        assert!(own("r-interface-hidden-7", Some("Default")));
        assert!(own("r-interface-hidden-7", None));
        assert!(!own("Default", Some("Default")));
        assert!(!own("Default", None));
        assert!(!own("Default", Some("Winlogon")));
        // (a desktop switcher's desktop that is on the monitors is the user's)
        assert!(!own("Desktop 2", Some("Desktop 2")));
    }

    #[test]
    fn frames_keep_the_monitors_rate() {
        assert_eq!(frame_period(Some(120_000)), Duration::from_secs_f64(1.0 / 120.0));
        assert_eq!(frame_period(Some(59_940)), Duration::from_secs_f64(1.0 / 59.94));
        assert_eq!(frame_period(None), Duration::from_secs_f64(1.0 / 60.0));
        assert_eq!(frame_period(Some(0)), Duration::from_secs_f64(1.0 / 60.0));
    }
}
