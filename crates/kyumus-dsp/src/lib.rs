//! Sound analysis and processing shared by the desktop and Android apps.
//! Plain Rust with no audio framework, so it builds everywhere.

pub mod analog;
pub mod deemphasis;
pub mod equalizer;
pub mod sample;
pub mod spectrum;

#[cfg(test)]
mod golden;
