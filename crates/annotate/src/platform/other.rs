use super::{Image, Input, Unavailable};
use crate::Display;

pub fn availability() -> Result<(), Unavailable> {
    Err(Unavailable::Platform)
}

pub fn request_screen_recording() {}

pub fn input() -> Input {
    Input::default()
}

pub fn displays() -> Vec<Display> {
    Vec::new()
}

/// Screenshots of one display.
pub struct ScreenSource;

impl ScreenSource {
    pub fn new(_display: Display) -> Self {
        Self
    }
    pub fn capture(&mut self, _exclude: &[u32], _long_edge: u32) -> anyhow::Result<Image> {
        Err(Unavailable::Platform.into())
    }
}
