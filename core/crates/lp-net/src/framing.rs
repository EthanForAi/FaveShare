//! Length-prefixed framing: every frame is a 4-byte big-endian length followed by that many bytes.
//!
//! [`FrameWriter`] / [`FrameReader`] are generic over any tokio byte stream so they can be tested
//! on in-memory pipes; [`TcpFrameSender`] / [`TcpFrameReceiver`] are the TCP instantiations
//! (owned halves of a split `TcpStream`, so the two directions can be used from two tasks).

use lp_model::{CoreError, FrameReceiver, FrameSender, Result, MAX_FRAME_BYTES};
use std::io;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};

/// Extra room on top of [`MAX_FRAME_BYTES`] for encryption and protocol headers: frames on the
/// wire are larger than the plaintext they carry.
pub const FRAME_OVERHEAD_BYTES: usize = 64 * 1024;
/// Largest frame body accepted on the wire.
pub const MAX_WIRE_FRAME_BYTES: usize = MAX_FRAME_BYTES + FRAME_OVERHEAD_BYTES;

/// Frames up to this size are written with a single `write` (header and body together).
const COALESCE_LIMIT: usize = 16 * 1024;
/// The body buffer grows by at most this much per read, so a peer that announces a large frame
/// and then stalls cannot make us allocate the whole frame up front.
const READ_CHUNK: usize = 64 * 1024;
const READ_BUF_CAPACITY: usize = 64 * 1024;

/// Sending half of a TCP frame channel.
pub type TcpFrameSender = FrameWriter<OwnedWriteHalf>;
/// Receiving half of a TCP frame channel.
pub type TcpFrameReceiver = FrameReader<BufReader<OwnedReadHalf>>;

/// Maps an I/O error to a `CoreError`; connection-level failures become `Closed`.
pub(crate) fn map_io(e: io::Error) -> CoreError {
    use io::ErrorKind::*;
    match e.kind() {
        BrokenPipe | ConnectionReset | ConnectionAborted | UnexpectedEof | NotConnected => {
            CoreError::Closed
        }
        TimedOut => CoreError::Timeout,
        _ => CoreError::Io(os_error_text(&e)),
    }
}

/// The error's text. Windows words the connection errors differently ("No connection could be
/// made because the target machine actively refused it. (os error 10061)"); they get the macOS
/// and Linux wording, so the core reports a refused or unreachable peer the same way everywhere.
fn os_error_text(e: &io::Error) -> String {
    #[cfg(windows)]
    if let Some(code) = e.raw_os_error() {
        let text = match e.kind() {
            io::ErrorKind::ConnectionRefused => Some("Connection refused"),
            io::ErrorKind::HostUnreachable => Some("No route to host"),
            io::ErrorKind::NetworkUnreachable => Some("Network is unreachable"),
            _ => None,
        };
        if let Some(text) = text {
            return format!("{text} (os error {code})");
        }
    }
    e.to_string()
}

/// Writes length-prefixed frames.
///
/// `send` is **not** cancellation-safe: if its future is dropped half-way, the stream may hold a
/// partial frame and must be closed.
pub struct FrameWriter<W> {
    io: W,
    max_frame: usize,
    write_timeout: Option<Duration>,
}

impl<W: AsyncWrite + Unpin + Send + 'static> FrameWriter<W> {
    /// Wraps a byte stream. The limit defaults to [`MAX_WIRE_FRAME_BYTES`].
    pub fn new(io: W) -> Self {
        Self {
            io,
            max_frame: MAX_WIRE_FRAME_BYTES,
            write_timeout: None,
        }
    }

    /// Sets the largest frame this writer will send.
    pub fn with_max_frame(mut self, max: usize) -> Self {
        self.max_frame = max.min(u32::MAX as usize);
        self
    }

    /// If set, a `send` that makes no complete progress within this time fails with `Timeout`
    /// (a stalled peer cannot block the sender forever).
    pub fn set_write_timeout(&mut self, t: Option<Duration>) {
        self.write_timeout = t;
    }

    /// Sends one frame.
    pub async fn send_frame(&mut self, frame: &[u8]) -> Result<()> {
        if frame.len() > self.max_frame {
            return Err(CoreError::Invalid(format!(
                "frame of {} bytes exceeds the {} byte limit",
                frame.len(),
                self.max_frame
            )));
        }
        match self.write_timeout {
            Some(t) => tokio::time::timeout(t, self.write_raw(frame))
                .await
                .map_err(|_| CoreError::Timeout)?,
            None => self.write_raw(frame).await,
        }
    }

    async fn write_raw(&mut self, frame: &[u8]) -> Result<()> {
        let header = (frame.len() as u32).to_be_bytes();
        if frame.len() <= COALESCE_LIMIT {
            let mut buf = Vec::with_capacity(4 + frame.len());
            buf.extend_from_slice(&header);
            buf.extend_from_slice(frame);
            self.io.write_all(&buf).await.map_err(map_io)?;
        } else {
            self.io.write_all(&header).await.map_err(map_io)?;
            self.io.write_all(frame).await.map_err(map_io)?;
        }
        self.io.flush().await.map_err(map_io)
    }

    /// Closes the sending direction (TCP FIN). The peer's receiver then returns `Ok(None)`.
    pub async fn close(&mut self) -> Result<()> {
        self.io.shutdown().await.map_err(map_io)
    }

    /// The wrapped stream.
    pub fn get_ref(&self) -> &W {
        &self.io
    }
}

impl<W: AsyncWrite + Unpin + Send + 'static> FrameSender for FrameWriter<W> {
    async fn send(&mut self, frame: Vec<u8>) -> Result<()> {
        self.send_frame(&frame).await
    }
}

/// Reads length-prefixed frames.
///
/// `recv` is cancellation-safe: partial progress is kept in the reader, so it can be used in
/// `tokio::select!` without losing bytes.
pub struct FrameReader<R> {
    io: R,
    max_frame: usize,
    idle_timeout: Option<Duration>,
    header: [u8; 4],
    header_filled: usize,
    /// Expected body length once the header is complete.
    body_len: Option<usize>,
    body: Vec<u8>,
    body_filled: usize,
    state: ReaderState,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReaderState {
    Open,
    /// The peer closed cleanly; further calls return `Ok(None)`.
    Eof,
    /// A protocol violation or I/O error happened; further calls fail with `Closed`.
    Failed,
}

impl<R: AsyncRead + Unpin + Send + 'static> FrameReader<R> {
    /// Wraps a byte stream. The limit defaults to [`MAX_WIRE_FRAME_BYTES`].
    pub fn new(io: R) -> Self {
        Self {
            io,
            max_frame: MAX_WIRE_FRAME_BYTES,
            idle_timeout: None,
            header: [0; 4],
            header_filled: 0,
            body_len: None,
            body: Vec::new(),
            body_filled: 0,
            state: ReaderState::Open,
        }
    }

    /// Sets the largest frame this reader accepts. Larger announced lengths fail with `Protocol`.
    pub fn with_max_frame(mut self, max: usize) -> Self {
        self.max_frame = max;
        self
    }

    /// If set, `recv` fails with `Timeout` when no byte arrives for this long. The reader keeps
    /// its state, so the caller may send a ping and call `recv` again.
    pub fn set_idle_timeout(&mut self, t: Option<Duration>) {
        self.idle_timeout = t;
    }

    /// Current idle timeout.
    pub fn idle_timeout(&self) -> Option<Duration> {
        self.idle_timeout
    }

    async fn read_some(&mut self, into_body: bool) -> Result<usize> {
        let buf: &mut [u8] = if into_body {
            &mut self.body[self.body_filled..]
        } else {
            &mut self.header[self.header_filled..]
        };
        let fut = self.io.read(buf);
        let r = match self.idle_timeout {
            Some(t) => tokio::time::timeout(t, fut)
                .await
                .map_err(|_| CoreError::Timeout)?,
            None => fut.await,
        };
        r.map_err(|e| {
            self.state = ReaderState::Failed;
            map_io(e)
        })
    }

    /// Receives one frame. `Ok(None)` means the peer closed the connection at a frame boundary.
    pub async fn recv_frame(&mut self) -> Result<Option<Vec<u8>>> {
        match self.state {
            ReaderState::Eof => return Ok(None),
            ReaderState::Failed => return Err(CoreError::Closed),
            ReaderState::Open => {}
        }
        // A cancelled read may have left the buffer longer than the bytes actually received.
        self.body.truncate(self.body_filled);
        loop {
            let Some(len) = self.body_len else {
                if self.header_filled == 4 {
                    let len = u32::from_be_bytes(self.header) as usize;
                    if len > self.max_frame {
                        self.state = ReaderState::Failed;
                        return Err(CoreError::Protocol(format!(
                            "peer announced a {len} byte frame; limit is {}",
                            self.max_frame
                        )));
                    }
                    self.body_len = Some(len);
                    self.body = Vec::with_capacity(len.min(READ_CHUNK));
                    self.body_filled = 0;
                    continue;
                }
                let n = self.read_some(false).await?;
                if n == 0 {
                    if self.header_filled == 0 {
                        self.state = ReaderState::Eof;
                        return Ok(None);
                    }
                    self.state = ReaderState::Failed;
                    return Err(CoreError::Closed);
                }
                self.header_filled += n;
                continue;
            };
            if self.body_filled == len {
                let frame = std::mem::take(&mut self.body);
                self.body_len = None;
                self.body_filled = 0;
                self.header_filled = 0;
                return Ok(Some(frame));
            }
            let want = (len - self.body_filled).min(READ_CHUNK);
            self.body.resize(self.body_filled + want, 0);
            let n = self.read_some(true).await?;
            if n == 0 {
                self.state = ReaderState::Failed;
                return Err(CoreError::Closed);
            }
            self.body_filled += n;
            self.body.truncate(self.body_filled);
        }
    }

    /// The wrapped stream.
    pub fn get_ref(&self) -> &R {
        &self.io
    }
}

impl<R: AsyncRead + Unpin + Send + 'static> FrameReceiver for FrameReader<R> {
    async fn recv(&mut self) -> Result<Option<Vec<u8>>> {
        self.recv_frame().await
    }
}

/// Builds the TCP halves from an owned split.
pub(crate) fn tcp_halves(
    read: OwnedReadHalf,
    write: OwnedWriteHalf,
) -> (TcpFrameSender, TcpFrameReceiver) {
    (
        FrameWriter::new(write),
        FrameReader::new(BufReader::with_capacity(READ_BUF_CAPACITY, read)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // Case: send frames of 0, 1 and 50,000 bytes over a 1 KiB duplex, then close the writer.
    // Expected: each frame is received byte for byte in order, then recv returns None twice (EOF sticks).
    #[tokio::test]
    async fn duplex_round_trip_and_eof() {
        let (a, b) = tokio::io::duplex(1024);
        let mut w = FrameWriter::new(a);
        let mut r = FrameReader::new(b);
        let sent: Vec<Vec<u8>> = vec![vec![], vec![7], (0..50_000u32).map(|i| i as u8).collect()];
        let to_send = sent.clone();
        let t = tokio::spawn(async move {
            for f in to_send {
                w.send(f).await.unwrap();
            }
            w.close().await.unwrap();
        });
        for f in &sent {
            assert_eq!(r.recv().await.unwrap().as_deref(), Some(f.as_slice()));
        }
        assert_eq!(r.recv().await.unwrap(), None);
        assert_eq!(r.recv().await.unwrap(), None, "EOF is sticky");
        t.await.unwrap();
    }

    // Case: header announces 10 bytes, only 3 arrive before the writer drops.
    // Expected: recv returns Err(CoreError::Closed), and again Closed on the next call.
    #[tokio::test]
    async fn truncated_frame_is_an_error() {
        let (mut a, b) = tokio::io::duplex(64);
        let mut r = FrameReader::new(b);
        a.write_all(&10u32.to_be_bytes()).await.unwrap();
        a.write_all(b"abc").await.unwrap();
        drop(a);
        assert_eq!(r.recv().await, Err(CoreError::Closed));
        assert_eq!(r.recv().await, Err(CoreError::Closed));
    }

    // Case: reader with max frame 100 receives a header announcing 101 bytes.
    // Expected: Err(CoreError::Protocol(_)), then Err(CoreError::Closed) on the next recv.
    #[tokio::test]
    async fn oversize_announced_length_is_rejected() {
        let (mut a, b) = tokio::io::duplex(64);
        let mut r = FrameReader::new(b).with_max_frame(100);
        a.write_all(&101u32.to_be_bytes()).await.unwrap();
        assert!(matches!(r.recv().await, Err(CoreError::Protocol(_))));
        assert_eq!(r.recv().await, Err(CoreError::Closed));
    }

    // Case: writer with max frame 10 sends 11 bytes, then a 3-byte frame [1, 2, 3], then closes;
    // the peer reads every raw byte until end of stream.
    // Expected: the 11-byte send is Err(Invalid("frame of 11 bytes exceeds the 10 byte limit")),
    // the 3-byte send is Ok, and the peer receives exactly [0, 0, 0, 3, 1, 2, 3] (no byte of the
    // refused frame was written).
    #[tokio::test]
    async fn oversize_send_is_rejected_without_writing() {
        use tokio::io::AsyncReadExt;
        let (a, mut b) = tokio::io::duplex(64);
        let mut w = FrameWriter::new(a).with_max_frame(10);
        assert_eq!(
            w.send(vec![0; 11]).await,
            Err(CoreError::Invalid(
                "frame of 11 bytes exceeds the 10 byte limit".into()
            ))
        );
        w.send(vec![1, 2, 3]).await.unwrap();
        w.close().await.unwrap();
        let mut got = Vec::new();
        tokio::time::timeout(Duration::from_secs(2), b.read_to_end(&mut got))
            .await
            .expect("peer read did not finish")
            .unwrap();
        assert_eq!(got, vec![0, 0, 0, 3, 1, 2, 3]);
    }

    // Case: a 10,000-byte frame delivered in 777-byte pieces, with recv cancelled by a 5 ms timeout
    // between pieces.
    // Expected: the frame is finally received intact (no bytes lost to cancelled reads).
    #[tokio::test]
    async fn recv_is_cancellation_safe() {
        let (mut a, b) = tokio::io::duplex(1 << 20);
        let mut r = FrameReader::new(b);
        let frame: Vec<u8> = (0..10_000u32).map(|i| (i % 251) as u8).collect();
        let mut wire = (frame.len() as u32).to_be_bytes().to_vec();
        wire.extend_from_slice(&frame);
        // Deliver the frame in small pieces, cancelling recv between pieces.
        for piece in wire.chunks(777) {
            a.write_all(piece).await.unwrap();
            let res = tokio::time::timeout(Duration::from_millis(5), r.recv()).await;
            if let Ok(got) = res {
                assert_eq!(got.unwrap().unwrap(), frame);
                return;
            }
        }
        assert_eq!(r.recv().await.unwrap().unwrap(), frame);
    }

    // Case: 5 s idle timeout with nothing sent; then a 2-byte frame [9, 9] arrives.
    // Expected: first recv is Err(CoreError::Timeout); the next returns Some([9, 9]).
    #[tokio::test(start_paused = true)]
    async fn idle_timeout_fires_and_reader_survives() {
        let (mut a, b) = tokio::io::duplex(64);
        let mut r = FrameReader::new(b);
        r.set_idle_timeout(Some(Duration::from_secs(5)));
        assert_eq!(r.recv().await, Err(CoreError::Timeout));
        a.write_all(&[0, 0, 0, 2, 9, 9]).await.unwrap();
        assert_eq!(r.recv().await.unwrap(), Some(vec![9, 9]));
    }
}

#[cfg(test)]
mod map_io_tests {
    use super::*;

    #[test]
    fn os_connection_errors_read_the_same_on_every_platform() {
        // Case: the OS errors for a refused connection, an unreachable host and an unreachable
        // network (Windows 10061 / 10065 / 10051, macOS 61 / 65 / 51, Linux 111 / 113 / 101).
        // Expected: Io("Connection refused (os error N)"), Io("No route to host (os error N)")
        // and Io("Network is unreachable (os error N)") with the platform's code N.
        let codes: [(i32, i32, i32); 1] = if cfg!(windows) {
            [(10061, 10065, 10051)]
        } else if cfg!(target_os = "linux") || cfg!(target_os = "android") {
            [(111, 113, 101)]
        } else {
            [(61, 65, 51)]
        };
        let (refused, host, net) = codes[0];
        for (code, text) in [
            (refused, "Connection refused"),
            (host, "No route to host"),
            (net, "Network is unreachable"),
        ] {
            assert_eq!(
                map_io(io::Error::from_raw_os_error(code)),
                CoreError::Io(format!("{text} (os error {code})"))
            );
        }
    }

    #[test]
    fn io_error_kinds_map_to_core_errors() {
        // Case: every I/O error kind the transport distinguishes, plus a few others.
        // Expected: BrokenPipe / ConnectionReset / ConnectionAborted / UnexpectedEof /
        // NotConnected -> Closed; TimedOut -> Timeout; anything else -> Io with the message.
        use io::ErrorKind::*;
        for kind in [
            BrokenPipe,
            ConnectionReset,
            ConnectionAborted,
            UnexpectedEof,
            NotConnected,
        ] {
            assert_eq!(map_io(kind.into()), CoreError::Closed, "{kind:?}");
        }
        assert_eq!(map_io(TimedOut.into()), CoreError::Timeout);
        for kind in [
            ConnectionRefused,
            AddrInUse,
            AddrNotAvailable,
            PermissionDenied,
            InvalidData,
            WouldBlock,
            Interrupted,
            Other,
        ] {
            let e = io::Error::new(kind, "detail text");
            assert_eq!(map_io(e), CoreError::Io("detail text".into()), "{kind:?}");
        }
    }

    #[test]
    fn default_limits_of_reader_and_writer() {
        // Case: a new reader and writer; a writer limit above u32::MAX.
        // Expected: both default to MAX_WIRE_FRAME_BYTES; the writer limit is clamped to
        // u32::MAX (the header cannot announce more); the reader starts open with no timeout.
        let (a, b) = tokio::io::duplex(8);
        let w = FrameWriter::new(a);
        let r = FrameReader::new(b);
        assert_eq!(w.max_frame, MAX_WIRE_FRAME_BYTES);
        assert_eq!(w.write_timeout, None);
        assert_eq!(r.max_frame, MAX_WIRE_FRAME_BYTES);
        assert_eq!(r.idle_timeout, None);
        assert!(r.state == ReaderState::Open);
        assert_eq!(w.with_max_frame(usize::MAX).max_frame, u32::MAX as usize);
        assert_eq!(r.with_max_frame(usize::MAX).max_frame, usize::MAX);
    }

    #[tokio::test]
    async fn tcp_halves_use_the_default_limits_and_no_timeouts() {
        // Case: the TCP halves built from a split loopback stream.
        // Expected: wire limit on both halves, no timeouts until the connection sets them.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (client, _server) =
            tokio::join!(tokio::net::TcpStream::connect(addr), listener.accept());
        let (r, w) = client.unwrap().into_split();
        let (tx, rx) = tcp_halves(r, w);
        assert_eq!(tx.max_frame, MAX_WIRE_FRAME_BYTES);
        assert_eq!(tx.write_timeout, None);
        assert_eq!(rx.max_frame, MAX_WIRE_FRAME_BYTES);
        assert_eq!(rx.idle_timeout(), None);
    }
}
