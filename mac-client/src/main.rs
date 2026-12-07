//! macOS client entry point composing all relay slots.
//!
//! This is the minimal TUI/CLI client for `main` branch. The `full-apps`
//! branch adds a full GUI here.
//!
//! Slots are wired together in `main`:
//!   WifiTcpUdp  +  MacDefaultInput (cpal)  +  MacDefaultOutput (cpal)  +  RawPcm16

use std::sync::{Arc, Mutex};
use std::collections::VecDeque;

use clap::Parser;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use relay_core::{Session, SessionConfig};
use relay_transport::WifiTcpUdp;

/// Placeholder error for audio slots not yet wired to a real backend.
#[derive(Debug, thiserror::Error)]
#[error("macOS audio backend not yet implemented")]
pub struct MacAudioError;

/// Shared ring buffer bridging cpal's synchronous callback model with the
/// async session loop. Producers push samples; consumers drain them.
struct AudioRing {
    buf: Mutex<VecDeque<i16>>,
}

impl AudioRing {
    fn new() -> Self {
        Self {
            buf: Mutex::new(VecDeque::new()),
        }
    }

    /// Push interleaved i16 samples into the ring. Drops oldest samples if
    /// the ring would grow unbounded (backpressure for a prototype).
    fn push(&self, samples: &[i16]) {
        let mut lock = self.buf.lock().unwrap();
        let cap = 9600; // ~200 ms at 48 kHz mono
        while lock.len() + samples.len() > cap {
            lock.pop_front();
        }
        lock.extend(samples.iter().copied());
    }

    /// Drain up to `n` interleaved i16 samples from the ring.
    fn drain(&self, n: usize, out: &mut Vec<i16>) {
        let mut lock = self.buf.lock().unwrap();
        out.clear();
        for _ in 0..n.min(lock.len()) {
            if let Some(s) = lock.pop_front() {
                out.push(s);
            }
        }
    }

    fn len(&self) -> usize {
        self.buf.lock().unwrap().len()
    }
}

#[derive(Parser, Debug)]
#[command(author = "TacShot", about = "android-audio-relay macOS client")]
struct Cli {
    /// Android device IP address (WiFi) or tethering interface address (USB)
    #[arg(long, short = 'i')]
    android_ip: String,

    /// Control port (default 47111)
    #[arg(long, default_value_t = 47111)]
    control_port: u16,

    /// Audio sample rate (default 48000)
    #[arg(long, default_value_t = 48000)]
    sample_rate: u32,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();

    let _addr: std::net::SocketAddr = format!("{}:{}", cli.android_ip, cli.control_port).parse()?;

    // Shared rings: input ring fills from cpal mic callback, session drains.
    // Output ring fills from session, cpal speaker callback drains.
    let input_ring = Arc::new(AudioRing::new());
    let output_ring = Arc::new(AudioRing::new());

    let input_ring_clone = Arc::clone(&input_ring);
    let output_ring_clone = Arc::clone(&output_ring);
    let sample_rate = cli.sample_rate;

    // ---- cpal input stream (Mac microphone) ----
    let host = cpal::default_host();
    let input_device = host.default_input_device().ok_or("no default input device")?;
    let input_config = input_device
        .default_input_config()
        .map_err(|e| format!("input config error: {e}"))?;
    let input_config = input_config.into();

    let input_stream = input_device.build_input_stream(
        input_config,
        move |data: &[f32], _: &cpal::InputCallbackInfo| {
            // Convert f32 -> i16 and push into the input ring.
            let samples: Vec<i16> = data
                .iter()
                .map(|&s| (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)
                .collect();
            input_ring_clone.push(&samples);
        },
        |err| eprintln!("cpal input error: {err}"),
        None,
    )?;
    input_stream.play()?;

    // ---- cpal output stream (Mac default speaker) ----
    let output_device = host.default_output_device().ok_or("no default output device")?;
    let output_config = output_device
        .default_output_config()
        .map_err(|e| format!("output config error: {e}"))?;
    let output_config = output_config.into();

    let output_stream = output_device.build_output_stream(
        output_config,
        move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
            // Pull i16 from output ring, convert i16 -> f32, fill silence if empty.
            let mut out = Vec::new();
            output_ring_clone.drain(data.len(), &mut out);
            for (i, chunk) in data.chunks_mut(2).enumerate() {
                if i < out.len() {
                    let s = out[i] as f32 / i16::MAX as f32;
                    for slot in chunk.iter_mut() {
                        *slot = s;
                    }
                } else {
                    for slot in chunk.iter_mut() {
                        *slot = 0.0;
                    }
                }
            }
        },
        |err| eprintln!("cpal output error: {err}"),
        None,
    )?;
    output_stream.play()?;

    let transport = WifiTcpUdp::new();
    let input = MacDefaultInput::new(input_ring, sample_rate, 1)?;
    let output = MacDefaultOutput::new(output_ring, sample_rate, 1)?;
    let codec = relay_codec::RawPcm16::default();

    let config = SessionConfig {
        sample_rate: cli.sample_rate as u16,
        channels: 1,
        ..Default::default()
    };

    let mut session = Session::new(config, transport, input, output, codec);

    eprintln!("relay-mac: connecting to {}", cli.android_ip);
    session.run().await?;

    Ok(())
}

/// Real macOS audio input slot backed by cpal default input device.
/// Samples arrive via cpal callback into `ring`; `read_frame()` drains them.
pub struct MacDefaultInput {
    ring: Arc<AudioRing>,
    sample_rate: u32,
    channels: u8,
}

impl MacDefaultInput {
    pub fn new(ring: Arc<AudioRing>, sample_rate: u32, channels: u8) -> Result<Self, MacAudioError> {
        Ok(Self { ring, sample_rate, channels })
    }
}

impl relay_audio::AudioInput for MacDefaultInput {
    type Error = MacAudioError;

    async fn start(&mut self) -> Result<(), Self::Error> {
        eprintln!("relay-mac: audio input started (cpal default input)");
        Ok(())
    }

    async fn read_frame(&mut self, buf: &mut [i16]) -> Result<usize, Self::Error> {
        let mut out = Vec::new();
        self.ring.drain(buf.len(), &mut out);
        buf[..out.len()].copy_from_slice(&out);
        Ok(out.len())
    }

    async fn stop(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

/// Real macOS audio output slot backed by cpal default output device.
/// `write_frame()` pushes samples into `ring`; cpal callback drains them.
pub struct MacDefaultOutput {
    ring: Arc<AudioRing>,
    sample_rate: u32,
    channels: u8,
}

impl MacDefaultOutput {
    pub fn new(ring: Arc<AudioRing>, sample_rate: u32, channels: u8) -> Result<Self, MacAudioError> {
        Ok(Self { ring, sample_rate, channels })
    }
}

impl relay_audio::AudioOutput for MacDefaultOutput {
    type Error = MacAudioError;

    async fn start(&mut self) -> Result<(), Self::Error> {
        eprintln!("relay-mac: audio output started (cpal default output)");
        Ok(())
    }

    async fn write_frame(&mut self, samples: &[i16]) -> Result<(), Self::Error> {
        self.ring.push(samples);
        Ok(())
    }

    async fn stop(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}
