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
        _ => CoreError::Io(e.to_string()),
    }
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

    #[tokio::test]
    async fn oversize_announced_length_is_rejected() {
        let (mut a, b) = tokio::io::duplex(64);
        let mut r = FrameReader::new(b).with_max_frame(100);
        a.write_all(&101u32.to_be_bytes()).await.unwrap();
        assert!(matches!(r.recv().await, Err(CoreError::Protocol(_))));
        assert_eq!(r.recv().await, Err(CoreError::Closed));
    }

    #[tokio::test]
    async fn oversize_send_is_rejected_without_writing() {
        let (a, _b) = tokio::io::duplex(64);
        let mut w = FrameWriter::new(a).with_max_frame(10);
        assert!(matches!(
            w.send(vec![0; 11]).await,
            Err(CoreError::Invalid(_))
        ));
    }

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
