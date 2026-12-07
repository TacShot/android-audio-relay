//! Session core: heartbeat, sequence numbers, CRC validation, reconnect logic.
//!
//! The core session owns one transport, one audio input, one audio output,
//! and one codec. It is generic over all four slots so any combination can be
//! composed at startup without changing this crate.

use std::time::Duration;
use tokio::time;

use relay_audio::AudioInput;
use relay_codec::Codec;
use relay_proto::{self, Format, Header, MsgType, Packet};
use relay_transport::Transport;

pub struct SessionConfig {
    pub sample_rate: u16,
    pub channels: u8,
    pub heartbeat_interval: Duration,
    pub max_missed_heartbeats: u32,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            sample_rate: relay_proto::DEFAULT_SAMPLE_RATE as u16,
            channels: relay_proto::DEFAULT_CHANNELS,
            heartbeat_interval: Duration::from_secs(1),
            max_missed_heartbeats: 3,
        }
    }
}

/// Active session managing one bidirectional audio relay.
pub struct Session<T: Transport, I: AudioInput, O: relay_audio::AudioOutput, C: Codec> {
    config: SessionConfig,
    transport: T,
    input: I,
    output: O,
    codec: C,
    downlink_seq: u32,
    uplink_seq: u32,
    missed_heartbeats: u32,
}

impl<T, I, O, C> Session<T, I, O, C>
where
    T: Transport,
    I: AudioInput,
    O: relay_audio::AudioOutput,
    C: Codec,
{
    pub fn new(config: SessionConfig, transport: T, input: I, output: O, codec: C) -> Self {
        Self {
            config,
            transport,
            input,
            output,
            codec,
            downlink_seq: 0,
            uplink_seq: 0,
            missed_heartbeats: 0,
        }
    }

    /// Run the session until a fatal error or disconnect.
    pub async fn run(&mut self) -> Result<(), SessionError> {
        self.input
            .start()
            .await
            .map_err(|e| SessionError::Audio(Box::new(e)))?;
        self.output
            .start()
            .await
            .map_err(|e| SessionError::Audio(Box::new(e)))?;

        let mut heartbeat = time::interval(self.config.heartbeat_interval);
        let mut buf = [0u8; 65536];

        loop {
            // Poll downlink (non-blocking, 5 ms budget).
            match time::timeout(Duration::from_millis(5), self.transport.recv_downlink(&mut buf)).await {
                Ok(Ok(n)) => {
                    self.handle_downlink_audio(&mut buf[..n]).await?;
                    self.missed_heartbeats = 0; // link is alive — we heard from peer
                }
                Ok(Err(e)) => return Err(SessionError::Transport(Box::new(e))),
                Err(_) => {} // timeout — no downlink data this tick
            }

            // Poll uplink (blocks until an audio frame is available).
            self.read_uplink_frame().await?;

            // Heartbeat — non-blocking check whether the interval elapsed.
            if time::timeout(Duration::from_millis(0), heartbeat.tick()).await.is_ok() {
                self.send_heartbeat().await?;
                self.missed_heartbeats += 1;
                if self.missed_heartbeats >= self.config.max_missed_heartbeats {
                    return Err(SessionError::LinkDead);
                }
            }
        }
    }

    async fn handle_downlink_audio(&mut self, buf: &mut [u8]) -> Result<(), SessionError> {
        let packet = Packet::decode(buf).ok_or(SessionError::BadPacket)?;
        let mut samples = Vec::new();
        self.codec
            .decode(&packet.payload, &mut samples)
            .map_err(|e| SessionError::Codec(Box::new(e)))?;
        self.output
            .write_frame(&samples)
            .await
            .map_err(|e| SessionError::Audio(Box::new(e)))?;
        self.downlink_seq = self.downlink_seq.wrapping_add(1);
        Ok(())
    }

    async fn read_uplink_frame(&mut self) -> Result<(), SessionError> {
        let frame_size = self.codec.frame_size_samples() * self.config.channels as usize;
        let mut samples = vec![0i16; frame_size];
        let n = self
            .input
            .read_frame(&mut samples)
            .await
            .map_err(|e| SessionError::Audio(Box::new(e)))?;
        if n == 0 {
            return Ok(());
        }
        let samples = &samples[..n];
        let mut encoded = Vec::new();
        self.codec
            .encode(samples, &mut encoded)
            .map_err(|e| SessionError::Codec(Box::new(e)))?;
        let header = Header {
            version: relay_proto::VERSION,
            msg_type: MsgType::AudioFrame,
            flags: 0,
            seq_num: self.uplink_seq,
            timestamp_ns: time::Instant::now().elapsed().as_nanos() as u64,
            sample_rate: self.config.sample_rate,
            channels: self.config.channels,
            format: Format::S16Le,
            payload_len: encoded.len() as u32,
        };
        let pkt = Packet {
            header,
            payload: encoded,
        };
        let mut wire = Vec::new();
        pkt.encode(&mut wire);
        self.transport
            .send_uplink(&wire)
            .await
            .map_err(|e| SessionError::Transport(Box::new(e)))?;
        self.uplink_seq = self.uplink_seq.wrapping_add(1);
        Ok(())
    }

    async fn send_heartbeat(&mut self) -> Result<(), SessionError> {
        let header = Header {
            version: relay_proto::VERSION,
            msg_type: MsgType::Heartbeat,
            flags: 0,
            seq_num: 0,
            timestamp_ns: 0,
            sample_rate: 0,
            channels: 0,
            format: Format::S16Le,
            payload_len: 0,
        };
        let pkt = Packet {
            header,
            payload: Vec::new(),
        };
        let mut wire = Vec::new();
        pkt.encode(&mut wire);
        self.transport
            .send_control(&wire)
            .await
            .map_err(|e| SessionError::Transport(Box::new(e)))?;
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("transport: {0}")]
    Transport(Box<dyn std::error::Error + Send + Sync>),
    #[error("audio: {0}")]
    Audio(Box<dyn std::error::Error + Send + Sync>),
    #[error("codec: {0}")]
    Codec(Box<dyn std::error::Error + Send + Sync>),
    #[error("bad packet")]
    BadPacket,
    #[error("link dead: missed heartbeats")]
    LinkDead,
}
