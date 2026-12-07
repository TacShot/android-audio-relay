//! macOS client entry point composing all relay slots.
//!
//! This is the minimal TUI/CLI client for `main` branch. The `full-apps`
//! branch adds a full GUI here.
//!
//! Slots are wired together in `main`:
//!   WifiTcpUdp  +  MacDefaultInput (cpal)  +  MacDefaultOutput (cpal)  +  RawPcm16

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::collections::VecDeque;

use clap::Parser;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use relay_core::{Session, SessionConfig};
use relay_proto::{self, Format, Header, MsgType, Packet};
use relay_transport::{Transport, WifiTcpUdp};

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

    fn push(&self, samples: &[i16]) {
        let mut lock = self.buf.lock().unwrap();
        let cap = 9600; // ~200 ms at 48 kHz mono
        while lock.len() + samples.len() > cap {
            lock.pop_front();
        }
        lock.extend(samples.iter().copied());
    }

    fn drain(&self, n: usize, out: &mut Vec<i16>) {
        let mut lock = self.buf.lock().unwrap();
        out.clear();
        for _ in 0..n.min(lock.len()) {
            if let Some(s) = lock.pop_front() {
                out.push(s);
            }
        }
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

    /// Receive Android audio and play on Mac speakers (downlink)
    #[arg(long, default_value_t = true)]
    downlink: bool,

    /// Send Mac mic audio to Android speaker (uplink)
    #[arg(long, default_value_t = true)]
    uplink: bool,

    /// Disable downlink (Android mic → Mac speaker)
    #[arg(long = "no-downlink")]
    no_downlink: bool,

    /// Disable uplink (Mac mic → Android speaker)
    #[arg(long = "no-uplink")]
    no_uplink: bool,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();

    let android_ip: std::net::IpAddr = cli.android_ip.parse()?;
    let control_addr: SocketAddr = SocketAddr::new(android_ip, cli.control_port);
    eprintln!("relay-mac: connecting to {} ({})", cli.android_ip, control_addr);

    // Shared rings: input ring fills from cpal mic callback, session drains.
    // Output ring fills from session, cpal speaker callback drains.
    let input_ring = Arc::new(AudioRing::new());
    let output_ring = Arc::new(AudioRing::new());

    let input_ring_clone = Arc::clone(&input_ring);
    let output_ring_clone = Arc::clone(&output_ring);

    // ---- cpal input stream (Mac microphone) ----
    let host = cpal::default_host();
    let input_device = host.default_input_device().ok_or("no default input device")?;
    let input_config = input_device
        .default_input_config()
        .map_err(|e| format!("input config error: {e}"))?;
    let input_config: cpal::StreamConfig = input_config.into();

    let input_stream = input_device.build_input_stream(
        input_config,
        move |data: &[f32], _: &cpal::InputCallbackInfo| {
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
    let output_config: cpal::StreamConfig = output_config.into();

    let output_stream = output_device.build_output_stream(
        output_config,
        move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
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

    // ---- Protocol handshake ----
    let mut transport = WifiTcpUdp::new();
    transport.connect_control(control_addr).await?;

    // Send HELLO
    let hello = Packet {
        header: Header {
            version: relay_proto::VERSION,
            msg_type: MsgType::Hello,
            flags: 0,
            seq_num: 0,
            timestamp_ns: 0,
            sample_rate: cli.sample_rate as u16,
            channels: 1,
            format: Format::S16Le,
            payload_len: 0,
        },
        payload: Vec::new(),
    };
    let mut wire = Vec::new();
    hello.encode(&mut wire);
    transport.send_control(&wire).await?;
    eprintln!("relay-mac: HELLO sent to {}", cli.android_ip);

    // Receive HELLO_ACK
    let mut buf = [0u8; 2048];
    let n = transport.recv_control(&mut buf).await?;
    eprintln!(
        "relay-mac: received {} bytes: {:02x?}",
        n, &buf[..n.min(32)]
    );
    let _ack = Packet::decode(&buf[..n]).ok_or("invalid HELLO_ACK")?;
    eprintln!("relay-mac: HELLO_ACK received");

    // Bind UDP audio sockets:
    //   downlink socket (Mac receives Android->Mac audio) on port 47113
    //   uplink socket (Mac sends Mac->Android audio) on port 47112
    let downlink_port = relay_proto::DOWNLINK_PORT; // 47112 - Android listens here for Mac->Android
    let uplink_port = relay_proto::UPLINK_PORT;     // 47113 - Android sends here for Android->Mac

    // Mac binds downlink (receive) to UPLINK_PORT (47113) because Android sends uplink audio there
    // Mac binds uplink (send) to DOWNLINK_PORT (47112) because Android listens on downlink port
    transport.bind_audio(uplink_port, downlink_port).await?;

    // Pre-set remote uplink so Mac can send audio to Android before receiving anything
    transport.set_remote_uplink(SocketAddr::new(android_ip, downlink_port));
    eprintln!(
        "relay-mac: audio sockets bound (downlink rx on {}, uplink tx to {}:{})",
        uplink_port, cli.android_ip, downlink_port
    );

    let input = MacDefaultInput::new(input_ring, cli.sample_rate, 1)?;
    let output = MacDefaultOutput::new(output_ring, cli.sample_rate, 1)?;
    let codec = relay_codec::RawPcm16::default();

    let config = SessionConfig {
        sample_rate: cli.sample_rate as u16,
        channels: 1,
        enable_downlink: if cli.no_downlink { false } else { cli.downlink },
        enable_uplink: if cli.no_uplink { false } else { cli.uplink },
        ..Default::default()
    };

    let mut session = Session::new(config, transport, input, output, codec);

    eprintln!("relay-mac: session started, audio flowing both ways");
    session.run().await?;

    Ok(())
}

/// Real macOS audio input slot backed by cpal default input device.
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
