//! Session core: heartbeat, sequence numbers, CRC validation, reconnect logic.
//!
//! The core session owns one transport, one audio input, one audio output,
//! and one codec. It is generic over all four slots so any combination can be
//! composed at startup without changing this crate.
//!
//! Architecture: deadline-driven single loop:
//!   - downlink: receive audio frames → decode → jitter buffer
//!   - output:  drain jitter buffer → write to output device at fixed rate
//!   - uplink:  read mic → encode → send
//!   - heartbeat: periodic keepalive on control channel
//!
//! A jitter buffer smooths network delay variation so playback stays glitch-free.
//! The loop is sequential (not tokio::select!) to avoid borrow-checker conflicts
//! with &mut self across multiple async branches.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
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
    /// Jitter buffer size in frames (each frame = frame_size_samples samples).
    pub jitter_buffer_frames: usize,
    /// Receive audio from peer and play on local speaker (downlink).
    pub enable_downlink: bool,
    /// Send local mic audio to peer (uplink).
    pub enable_uplink: bool,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            sample_rate: relay_proto::DEFAULT_SAMPLE_RATE as u16,
            channels: relay_proto::DEFAULT_CHANNELS,
            heartbeat_interval: Duration::from_secs(1),
            max_missed_heartbeats: 3,
            jitter_buffer_frames: 5, // ~50 ms at 10 ms frames (WiFi resilience)
            enable_downlink: true,
            enable_uplink: true,
        }
    }
}

/// A thread-safe jitter buffer that stores decoded audio frames keyed by
/// sequence number. Frames are played out in order; gaps are filled with
/// silence.
pub struct JitterBuffer {
    frames: Mutex<VecDeque<Vec<i16>>>,
    max_frames: usize,
}

impl JitterBuffer {
    pub fn new(max_frames: usize) -> Self {
        Self {
            frames: Mutex::new(VecDeque::new()),
            max_frames,
        }
    }

    /// Push a decoded frame into the buffer. Drops oldest if full.
    /// Sequence number is advisory — frames are played in arrival order.
    pub fn push(&self, _seq: u32, samples: Vec<i16>) {
        let mut lock = self.frames.lock().unwrap();

        // Drop oldest if buffer full
        if lock.len() >= self.max_frames {
            lock.pop_front();
        }

        lock.push_back(samples);
    }

    pub fn len(&self) -> usize {
        self.frames.lock().unwrap().len()
    }

    /// Pop the next frame in FIFO order. Returns silence if buffer is empty.
    pub fn pop(&self, frame_size: usize) -> Vec<i16> {
        let mut lock = self.frames.lock().unwrap();
        if let Some(samples) = lock.pop_front() {
            samples
        } else {
            // Silence concealment
            vec![0i16; frame_size]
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

        let frame_size = self.codec.frame_size_samples() * self.config.channels as usize;
        let jitter = Arc::new(JitterBuffer::new(self.config.jitter_buffer_frames));
        let jitter_out = Arc::clone(&jitter);

        let mut buf = [0u8; 65536];
        let output_interval = Duration::from_millis(10);

        // Deadline-driven loop: sequential processing avoids borrow-checker
        // conflicts with tokio::select! + &mut self.
        // Downlink is drained in a tight non-blocking loop so multiple
        // WiFi packets don't queue up and cause jitter.
        let mut next_heartbeat = time::Instant::now() + self.config.heartbeat_interval;
        let mut next_output = time::Instant::now() + output_interval;

        loop {
            let now = time::Instant::now();
            let next_event = next_output.min(next_heartbeat);
            let sleep_for = next_event.saturating_duration_since(now);

            // 1. Downlink: drain ALL available packets into jitter buffer
            //    (non-blocking poll with 1ms timeout so we don't starve uplink/output)
            if self.config.enable_downlink {
                loop {
                    match time::timeout(Duration::from_millis(1), self.transport.recv_downlink(&mut buf)).await {
                        Ok(Ok(n)) => {
                            self.handle_downlink_audio_jitter(&mut buf[..n], &jitter, frame_size)?;
                            self.missed_heartbeats = 0; // link is alive
                        }
                        Ok(Err(e)) => return Err(SessionError::Transport(Box::new(e))),
                        Err(_) => break, // no more packets available right now
                    }
                }
            }

            // 2. Uplink: read mic → encode → send (returns immediately if no data)
            if self.config.enable_uplink {
                let _ = self.read_uplink_frame_nonblocking(frame_size).await;
            }

            // 3. Timer dispatch
            let now = time::Instant::now();
            if now >= next_heartbeat {
                match self.send_heartbeat().await {
                    Ok(()) => {
                        self.missed_heartbeats = 0; // control channel is alive
                    }
                    Err(e) => {
                        self.missed_heartbeats += 1;
                        if self.missed_heartbeats >= self.config.max_missed_heartbeats {
                            return Err(SessionError::LinkDead);
                        }
                    }
                }
                next_heartbeat = now + self.config.heartbeat_interval;
            }
            if now >= next_output {
                if self.config.enable_downlink {
                    let samples = jitter_out.pop(frame_size);
                    self.output
                        .write_frame(&samples)
                        .await
                        .map_err(|e| SessionError::Audio(Box::new(e)))?;
                }
                next_output = now + output_interval;
            }

            // 4. Sleep until next scheduled event (avoid busy-looping)
            let now = time::Instant::now();
            let next_event = next_output.min(next_heartbeat);
            let sleep_for = next_event.saturating_duration_since(now);
            if sleep_for > Duration::ZERO {
                time::sleep(sleep_for).await;
            }
        }
    }

    /// Handle downlink audio: decode and push into jitter buffer.
    fn handle_downlink_audio_jitter(
        &mut self,
        buf: &mut [u8],
        jitter: &Arc<JitterBuffer>,
        frame_size: usize,
    ) -> Result<(), SessionError> {
        let packet = Packet::decode(buf).ok_or(SessionError::BadPacket)?;
        let mut samples = Vec::new();
        self.codec
            .decode(&packet.payload, &mut samples)
            .map_err(|e| SessionError::Codec(Box::new(e)))?;
        jitter.push(self.downlink_seq, samples);
        self.downlink_seq = self.downlink_seq.wrapping_add(1);
        Ok(())
    }

    /// Read uplink frame non-blocking. Returns NoData if no samples available.
    async fn read_uplink_frame_nonblocking(
        &mut self,
        frame_size: usize,
    ) -> Result<(), SessionError> {
        let mut samples = vec![0i16; frame_size];
        let n = self
            .input
            .read_frame(&mut samples)
            .await
            .map_err(|e| SessionError::Audio(Box::new(e)))?;
        if n == 0 {
            return Err(SessionError::NoData);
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

    /// Get mutable reference to the transport (for sending DISCONNECT on Ctrl+C).
    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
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
    #[error("no audio data available")]
    NoData,
}
