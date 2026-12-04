//! LineIn Core: Audio engine for multi-channel line-in routing and mixing.

pub mod device;
pub mod engine;
pub mod meter;
pub mod mixer;
#[cfg(windows)]
pub mod notifications;
pub mod resampler;
pub mod ring_buffer;
mod routing;
mod stream;
