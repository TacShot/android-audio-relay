//! Codec abstraction, starting with raw PCM16.
//!
//! The `Codec` trait lets the session swap between raw PCM (zero CPU, high
//! bandwidth) and Opus (lower bandwidth, small encode/decode cost) without
//! touching the core session loop.

pub trait Codec: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;

    /// Encode `samples` (interleaved i16) into `out`.
    fn encode(&self, samples: &[i16], out: &mut Vec<u8>) -> Result<(), Self::Error>;
    /// Decode `data` into `out` (interleaved i16).
    fn decode(&self, data: &[u8], out: &mut Vec<i16>) -> Result<(), Self::Error>;
    /// Number of samples per frame this codec expects/produces.
    fn frame_size_samples(&self) -> usize;
}

/// Raw PCM16 passthrough: encode is a memory copy, decode is a memory copy.
#[derive(Debug, Clone, Copy, Default)]
pub struct RawPcm16;

impl Codec for RawPcm16 {
    type Error = std::io::Error;

    fn encode(&self, samples: &[i16], out: &mut Vec<u8>) -> Result<(), Self::Error> {
        let bytes = unsafe {
            std::slice::from_raw_parts(samples.as_ptr() as *const u8, samples.len() * 2)
        };
        out.extend_from_slice(bytes);
        Ok(())
    }

    fn decode(&self, data: &[u8], out: &mut Vec<i16>) -> Result<(), Self::Error> {
        if data.len() % 2 != 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "PCM16 data length must be even",
            ));
        }
        let samples = unsafe {
            std::slice::from_raw_parts(data.as_ptr() as *const i16, data.len() / 2)
        };
        out.extend_from_slice(samples);
        Ok(())
    }

    fn frame_size_samples(&self) -> usize {
        relay_proto::DEFAULT_FRAME_SAMPLES as usize
    }
}
