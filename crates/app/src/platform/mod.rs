//! What depends on the operating system: media keys, screen and keyboard light, keeping the computer awake.
//! Every system offers the same three types; where one isn't written yet, it does nothing.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{mpris::MediaKeys, screen::ScreenControl, stay_awake::StayAwake};

#[cfg(not(target_os = "linux"))]
mod other;
#[cfg(not(target_os = "linux"))]
pub use other::{MediaKeys, ScreenControl, StayAwake};
