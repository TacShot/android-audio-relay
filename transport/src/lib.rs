//! Transport abstraction and WiFi TCP/UDP implementation.
//!
//! The `Transport` trait unifies WiFi, USB tethering, and future Bluetooth
//! links behind a single interface: one reliable control channel (TCP) and
//! two unordered audio datagram channels (UDP downlink + uplink).

use std::net::SocketAddr;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};

pub trait Transport: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;

    /// Establish the control channel to `addr`.
    async fn connect_control(&mut self, addr: SocketAddr) -> Result<(), Self::Error>;
    /// Bind and prepare the audio sockets for downlink/uplink.
    async fn bind_audio(&mut self, downlink_port: u16, uplink_port: u16) -> Result<(), Self::Error>;
    /// Send a whole control message (framed externally by the caller).
    async fn send_control(&mut self, data: &[u8]) -> Result<(), Self::Error>;
    /// Send one audio datagram on the downlink socket.
    async fn send_downlink(&mut self, data: &[u8]) -> Result<(), Self::Error>;
    /// Send one audio datagram on the uplink socket.
    async fn send_uplink(&mut self, data: &[u8]) -> Result<(), Self::Error>;
    /// Receive one control message into `buf`.
    async fn recv_control(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error>;
    /// Receive one downlink audio datagram into `buf`.
    async fn recv_downlink(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error>;
    /// Receive one uplink audio datagram into `buf`.
    async fn recv_uplink(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error>;
    async fn close(&mut self) -> Result<(), Self::Error>;
}

/// WiFi implementation: one TCP stream for control, two UDP sockets for audio.
pub struct WifiTcpUdp {
    control: Option<TcpStream>,
    downlink: Option<UdpSocket>,
    uplink: Option<UdpSocket>,
    remote_downlink: Option<SocketAddr>,
    remote_uplink: Option<SocketAddr>,
}

impl WifiTcpUdp {
    pub fn new() -> Self {
        Self {
            control: None,
            downlink: None,
            uplink: None,
            remote_downlink: None,
            remote_uplink: None,
        }
    }
}

impl Default for WifiTcpUdp {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum WifiError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("not connected")]
    NotConnected,
    #[error("remote address not yet negotiated")]
    RemoteNotNegotiated,
}

impl Transport for WifiTcpUdp {
    type Error = WifiError;

    async fn connect_control(&mut self, addr: SocketAddr) -> Result<(), Self::Error> {
        let stream = TcpStream::connect(addr).await?;
        self.control = Some(stream);
        Ok(())
    }

    async fn bind_audio(
        &mut self,
        downlink_port: u16,
        uplink_port: u16,
    ) -> Result<(), Self::Error> {
        let downlink = UdpSocket::bind(("0.0.0.0", downlink_port)).await?;
        let uplink = UdpSocket::bind(("0.0.0.0", uplink_port)).await?;
        self.downlink = Some(downlink);
        self.uplink = Some(uplink);
        Ok(())
    }

    async fn send_control(&mut self, data: &[u8]) -> Result<(), Self::Error> {
        let stream = self.control.as_mut().ok_or(WifiError::NotConnected)?;
        stream.write_all(data).await?;
        Ok(())
    }

    async fn send_downlink(&mut self, data: &[u8]) -> Result<(), Self::Error> {
        let sock = self.downlink.as_ref().ok_or(WifiError::NotConnected)?;
        let addr = self.remote_downlink.ok_or(WifiError::RemoteNotNegotiated)?;
        sock.send_to(data, addr).await.map_err(WifiError::Io)?;
        Ok(())
    }

    async fn send_uplink(&mut self, data: &[u8]) -> Result<(), Self::Error> {
        let sock = self.uplink.as_ref().ok_or(WifiError::NotConnected)?;
        let addr = self.remote_uplink.ok_or(WifiError::RemoteNotNegotiated)?;
        sock.send_to(data, addr).await.map_err(WifiError::Io)?;
        Ok(())
    }

    async fn recv_control(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error> {
        let stream = self.control.as_mut().ok_or(WifiError::NotConnected)?;
        // Control messages are always 32 bytes (28 header + 4 CRC, no payload)
        stream.read_exact(&mut buf[..32]).await.map_err(WifiError::Io)?;
        Ok(32)
    }

    async fn recv_downlink(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error> {
        let sock = self.downlink.as_ref().ok_or(WifiError::NotConnected)?;
        let (n, addr) = sock.recv_from(buf).await.map_err(WifiError::Io)?;
        self.remote_downlink = Some(addr);
        Ok(n)
    }

    async fn recv_uplink(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error> {
        let sock = self.uplink.as_ref().ok_or(WifiError::NotConnected)?;
        let (n, addr) = sock.recv_from(buf).await.map_err(WifiError::Io)?;
        self.remote_uplink = Some(addr);
        Ok(n)
    }

    async fn close(&mut self) -> Result<(), Self::Error> {
        if let Some(mut stream) = self.control.take() {
            let _ = stream.shutdown().await;
        }
        self.downlink = None;
        self.uplink = None;
        Ok(())
    }
}

impl WifiTcpUdp {
    /// Set the remote address for the downlink socket (Mac -> Android audio).
    pub fn set_remote_downlink(&mut self, addr: SocketAddr) {
        self.remote_downlink = Some(addr);
    }

    /// Set the remote address for the uplink socket (Android -> Mac audio).
    pub fn set_remote_uplink(&mut self, addr: SocketAddr) {
        self.remote_uplink = Some(addr);
    }
}

impl Drop for WifiTcpUdp {
    fn drop(&mut self) {
        // Best-effort: sockets are closed when dropped by the runtime.
    }
}
