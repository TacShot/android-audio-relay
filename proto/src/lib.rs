//! Wire protocol types, framing, CRC, and protocol constants.
//!
//! Packet format (28-byte fixed header + payload + trailing CRC32):
//!   0..4    Magic      u32  = 0x41554452 ("AUDR") little-endian
//!   4..6    Version    u16
//!   6..7    MsgType    u8
//!   7..8    Flags      u8
//!   8..12   SeqNum     u32
//!   12..20  TimestampNS u64  monotonic nanoseconds, sender clock
//!   20..22  SampleRate u16
//!   22..23  Channels   u8
//!   23..24  Format     u8
//!   24..28  PayloadLen u32
//!   28..    Payload    bytes
//!   ..      CRC32      u32  CRC32 of bytes [0..28+payload_len)

use std::convert::{TryFrom, TryInto};

pub const MAGIC: u32 = 0x41554452; // "AUDR"
pub const VERSION: u16 = 1;
pub const HEADER_LEN: usize = 28;
pub const CRC_LEN: usize = 4;

/// Recommended 10 ms frame at 48 kHz mono S16LE = 960 bytes payload.
pub const DEFAULT_FRAME_SAMPLES: u32 = 480;
pub const DEFAULT_SAMPLE_RATE: u32 = 48_000;
pub const DEFAULT_CHANNELS: u8 = 1;

/// Network ports used by the control and audio channels.
pub const CONTROL_PORT: u16 = 47_111;
pub const DOWNLINK_PORT: u16 = 47_112; // Android mic -> Mac speaker
pub const UPLINK_PORT: u16 = 47_113;   // Mac mic -> Android speaker

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum MsgType {
    Hello = 0x00,
    HelloAck = 0x01,
    AudioFrame = 0x02,
    Heartbeat = 0x03,
    Disconnect = 0x04,
    Error = 0x05,
}

impl TryFrom<u8> for MsgType {
    type Error = ();
    fn try_from(v: u8) -> Result<Self, ()> {
        match v {
            0x00 => Ok(MsgType::Hello),
            0x01 => Ok(MsgType::HelloAck),
            0x02 => Ok(MsgType::AudioFrame),
            0x03 => Ok(MsgType::Heartbeat),
            0x04 => Ok(MsgType::Disconnect),
            0x05 => Ok(MsgType::Error),
            _ => Err(()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Format {
    S16Le = 0x00,
    F32Le = 0x01,
    Opus = 0x02,
}

impl TryFrom<u8> for Format {
    type Error = ();
    fn try_from(v: u8) -> Result<Self, ()> {
        match v {
            0x00 => Ok(Format::S16Le),
            0x01 => Ok(Format::F32Le),
            0x02 => Ok(Format::Opus),
            _ => Err(()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Header {
    pub version: u16,
    pub msg_type: MsgType,
    pub flags: u8,
    pub seq_num: u32,
    pub timestamp_ns: u64,
    pub sample_rate: u16,
    pub channels: u8,
    pub format: Format,
    pub payload_len: u32,
}

impl Header {
    pub fn encode(&self, buf: &mut [u8; HEADER_LEN]) {
        buf[0..4].copy_from_slice(&MAGIC.to_le_bytes());
        buf[4..6].copy_from_slice(&self.version.to_le_bytes());
        buf[6] = self.msg_type as u8;
        buf[7] = self.flags;
        buf[8..12].copy_from_slice(&self.seq_num.to_le_bytes());
        buf[12..20].copy_from_slice(&self.timestamp_ns.to_le_bytes());
        buf[20..22].copy_from_slice(&self.sample_rate.to_le_bytes());
        buf[22] = self.channels;
        buf[23] = self.format as u8;
        buf[24..28].copy_from_slice(&self.payload_len.to_le_bytes());
    }

    pub fn decode(buf: &[u8; HEADER_LEN]) -> Option<Self> {
        if u32::from_le_bytes(buf[0..4].try_into().ok()?) != MAGIC {
            return None;
        }
        Some(Header {
            version: u16::from_le_bytes(buf[4..6].try_into().ok()?),
            msg_type: MsgType::try_from(buf[6]).ok()?,
            flags: buf[7],
            seq_num: u32::from_le_bytes(buf[8..12].try_into().ok()?),
            timestamp_ns: u64::from_le_bytes(buf[12..20].try_into().ok()?),
            sample_rate: u16::from_le_bytes(buf[20..22].try_into().ok()?),
            channels: buf[22],
            format: Format::try_from(buf[23]).ok()?,
            payload_len: u32::from_le_bytes(buf[24..28].try_into().ok()?),
        })
    }
}

#[derive(Debug, Clone)]
pub struct Packet {
    pub header: Header,
    pub payload: Vec<u8>,
}

impl Packet {
    pub fn encode(&self, out: &mut Vec<u8>) {
        let mut header_buf = [0u8; HEADER_LEN];
        self.header.encode(&mut header_buf);
        out.extend_from_slice(&header_buf);
        out.extend_from_slice(&self.payload);
        let crc = crc32(&out);
        out.extend_from_slice(&crc.to_le_bytes());
    }

    pub fn decode(buf: &[u8]) -> Option<Self> {
        if buf.len() < HEADER_LEN + CRC_LEN {
            return None;
        }
        let header = Header::decode(buf[..HEADER_LEN].try_into().ok()?)?;
        let payload_len = header.payload_len as usize;
        if buf.len() < HEADER_LEN + payload_len + CRC_LEN {
            return None;
        }
        let payload = buf[HEADER_LEN..HEADER_LEN + payload_len].to_vec();
        let expected = u32::from_le_bytes(
            buf[HEADER_LEN + payload_len..HEADER_LEN + payload_len + CRC_LEN]
                .try_into()
                .ok()?,
        );
        let actual = crc32(&buf[..HEADER_LEN + payload_len]);
        if expected != actual {
            return None;
        }
        Some(Packet { header, payload })
    }
}

/// Simple CRC32 (ISO-HDLC reflected, polynomial 0xEDB88320).
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            if crc & 1 == 1 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_roundtrip() {
        let pkt = Packet {
            header: Header {
                version: VERSION,
                msg_type: MsgType::AudioFrame,
                flags: 0,
                seq_num: 42,
                timestamp_ns: 1_000_000_000,
                sample_rate: DEFAULT_SAMPLE_RATE as u16,
                channels: DEFAULT_CHANNELS,
                format: Format::S16Le,
                payload_len: 4,
            },
            payload: vec![1, 2, 3, 4],
        };
        let mut buf = Vec::new();
        pkt.encode(&mut buf);
        let decoded = Packet::decode(&buf).unwrap();
        assert_eq!(decoded.header.seq_num, 42);
        assert_eq!(decoded.payload, vec![1, 2, 3, 4]);
    }

    #[test]
    fn crc_catches_corruption() {
        let pkt = Packet {
            header: Header {
                version: VERSION,
                msg_type: MsgType::Hello,
                flags: 0,
                seq_num: 1,
                timestamp_ns: 0,
                sample_rate: DEFAULT_SAMPLE_RATE as u16,
                channels: DEFAULT_CHANNELS,
                format: Format::S16Le,
                payload_len: 0,
            },
            payload: Vec::new(),
        };
        let mut buf = Vec::new();
        pkt.encode(&mut buf);
        buf[10] ^= 0xFF; // corrupt header
        assert!(Packet::decode(&buf).is_none());
    }
}
