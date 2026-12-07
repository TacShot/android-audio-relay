//! macOS client entry point composing all relay slots.
//!
//! This is the minimal TUI/CLI client for `main` branch. The `full-apps`
//! branch adds a full GUI here.
//!
//! Slots are wired together in `main`:
//!   WifiTcpUdp  +  MacDefaultInput  +  MacDefaultOutput  +  RawPcm16

use clap::Parser;
use relay_core::{Session, SessionConfig};
use relay_transport::WifiTcpUdp;

/// Placeholder error for audio slots not yet wired to a real backend.
#[derive(Debug, thiserror::Error)]
#[error("macOS audio backend not yet implemented")]
pub struct MacAudioError;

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

    let transport = WifiTcpUdp::new();
    let input = MacDefaultInput::new(cli.sample_rate, 1)?;
    let output = MacDefaultOutput::new(cli.sample_rate, 1)?;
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

/// Placeholder audio input slot for macOS default input device.
/// The real implementation binds `cpal` or `AVAudioEngine` here.
pub struct MacDefaultInput {
    sample_rate: u32,
    channels: u8,
}

impl MacDefaultInput {
    pub fn new(sample_rate: u32, channels: u8) -> Result<Self, MacAudioError> {
        Ok(Self { sample_rate, channels })
    }
}

impl relay_audio::AudioInput for MacDefaultInput {
    type Error = MacAudioError;

    async fn start(&mut self) -> Result<(), Self::Error> {
        eprintln!("relay-mac: audio input started (placeholder)");
        Ok(())
    }

    async fn read_frame(&mut self, _buf: &mut [i16]) -> Result<usize, Self::Error> {
        // Silence placeholder: returns zero samples until cpal/AVAudioEngine is wired.
        Ok(0)
    }

    async fn stop(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

/// Placeholder audio output slot for macOS default output device.
pub struct MacDefaultOutput {
    sample_rate: u32,
    channels: u8,
}

impl MacDefaultOutput {
    pub fn new(sample_rate: u32, channels: u8) -> Result<Self, MacAudioError> {
        Ok(Self { sample_rate, channels })
    }
}

impl relay_audio::AudioOutput for MacDefaultOutput {
    type Error = MacAudioError;

    async fn start(&mut self) -> Result<(), Self::Error> {
        eprintln!("relay-mac: audio output started (placeholder)");
        Ok(())
    }

    async fn write_frame(&mut self, _samples: &[i16]) -> Result<(), Self::Error> {
        Ok(())
    }

    async fn stop(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}
