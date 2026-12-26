//! What Annotate needs from the OS: the pointer, its buttons and Shift, the
//! displays, and screenshots that leave Annotate's own windows out.
//!
//! macOS: the pointer and keys are polled (no Accessibility or Input
//! Monitoring needed) and screenshots come from ScreenCaptureKit (macOS 14+,
//! Screen Recording). Windows: polled too, GDI screenshots, per-monitor DPI
//! (`windows.rs`). Linux: X11 directly, or on Wayland the screenshot portal
//! (`linux/`).
use crate::{Display, Pt};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;
// Pure, so its tests run everywhere.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) mod windows_geometry;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod other;
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub use other::*;

/// Tightly packed opaque RGBA.
#[derive(Debug, Clone)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The pointer and the keys Annotate reads, polled.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Input {
    /// Global points.
    pub pointer: Pt,
    pub primary_down: bool,
    /// Shift held with no other modifier: Shift draws, like Scrawl's ink key.
    pub shift_alone: bool,
}

/// Why Annotate can't record here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unavailable {
    /// This OS isn't supported yet.
    Platform,
    /// macOS older than 14 (no ScreenCaptureKit screenshots), or Windows
    /// older than 10 version 2004 (can't leave its own windows out).
    OsVersion,
    /// Screen Recording hasn't been granted.
    ScreenRecording,
    /// Linux: neither an X11 nor a Wayland session to record.
    NoSession,
    /// Linux Wayland: no screenshot portal to take the screen from.
    ScreenshotPortal,
}

impl std::fmt::Display for Unavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Platform => "Annotate works on macOS, Windows and Linux for now",
            Self::OsVersion if cfg!(windows) => {
                "Annotate needs Windows 10 version 2004 or later"
            }
            Self::OsVersion => "Annotate needs macOS 14 or later",
            Self::ScreenRecording => {
                "Allow Screen Recording for Halterio in System Settings → Privacy & Security, then try again"
            }
            Self::NoSession => "Annotate needs an X11 or Wayland desktop session",
            Self::ScreenshotPortal => {
                "Your desktop has no screenshot portal. Install xdg-desktop-portal with your desktop’s backend (wlr, GNOME or KDE), then try again"
            }
        })
    }
}

impl Unavailable {
    /// What's missing, as a Settings row title.
    pub fn title(&self) -> &'static str {
        match self {
            Self::ScreenRecording => "Screen Recording",
            Self::OsVersion | Self::Platform => "Not supported",
            Self::NoSession | Self::ScreenshotPortal => "Screen capture",
        }
    }
}

impl std::error::Error for Unavailable {}

/// The display holding `global`, else the first one.
pub fn display_at(global: Pt) -> Option<Display> {
    let all = displays();
    all.iter()
        .copied()
        .find(|d| d.contains(global))
        .or_else(|| all.first().copied())
}
