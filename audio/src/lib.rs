//! Audio input/output trait abstractions.
//!
//! The `AudioInput` and `AudioOutput` traits let the session core stay
//! agnostic about the underlying audio backend (cpal, AVAudioEngine, etc.).
//! Each trait is implemented as a swappable slot.

pub trait AudioInput: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;

    /// Open the default input device and begin capturing.
    async fn start(&mut self) -> Result<(), Self::Error>;
    /// Read up to `buf.len()` samples (interleaved i16) into `buf`.
    /// Returns the number of samples written.
    async fn read_frame(&mut self, buf: &mut [i16]) -> Result<usize, Self::Error>;
    /// Stop capturing and release the device.
    async fn stop(&mut self) -> Result<(), Self::Error>;
}

pub trait AudioOutput: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;

    /// Open the default output device and begin playback.
    async fn start(&mut self) -> Result<(), Self::Error>;
    /// Write `samples` (interleaved i16) to the output device.
    async fn write_frame(&mut self, samples: &[i16]) -> Result<(), Self::Error>;
    /// Stop playback and release the device.
    async fn stop(&mut self) -> Result<(), Self::Error>;
}

/// Placeholder error type for audio slots that have not yet been wired to a
/// concrete backend on this platform.
#[derive(Debug, thiserror::Error)]
#[error("audio backend not yet implemented: {0}")]
pub struct NotImplemented(pub String);
