//! Length-prefixed framing over in-memory streams: wire format, length boundaries, partial
//! reads and writes, truncated / oversized / garbage input, clean and abrupt close, timeouts.

use lp_model::{CoreError, FrameReceiver, FrameSender, MAX_FRAME_BYTES};
use lp_net::{FrameReader, FrameWriter, FRAME_OVERHEAD_BYTES, MAX_WIRE_FRAME_BYTES};
use std::collections::VecDeque;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};

// ------------------------------------------------------------------ scripted streams

/// What the next `read` on a [`Script`] returns.
enum Step {
    /// These bytes (split over several reads if the caller's buffer is smaller).
    Data(Vec<u8>),
    /// An I/O error of this kind.
    Error(io::ErrorKind),
    /// End of stream.
    Eof,
    /// Nothing, forever (a stalled peer).
    Hang,
}

/// A byte stream that plays back a fixed list of read results.
struct Script(VecDeque<Step>);

impl Script {
    fn new(steps: Vec<Step>) -> Self {
        Script(steps.into())
    }
    /// One read per byte.
    fn byte_by_byte(bytes: &[u8]) -> Self {
        Script(bytes.iter().map(|b| Step::Data(vec![*b])).collect())
    }
}

impl AsyncRead for Script {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.0.pop_front() {
            None | Some(Step::Eof) => Poll::Ready(Ok(())),
            Some(Step::Data(mut d)) => {
                let n = d.len().min(buf.remaining());
                buf.put_slice(&d[..n]);
                if n < d.len() {
                    self.0.push_front(Step::Data(d.split_off(n)));
                }
                Poll::Ready(Ok(()))
            }
            Some(Step::Error(kind)) => Poll::Ready(Err(kind.into())),
            Some(Step::Hang) => {
                self.0.push_front(Step::Hang);
                Poll::Pending
            }
        }
    }
}

/// A sink that takes at most `max_per_write` bytes per call and records what it got; it can be
/// told to fail every write with an error kind.
#[derive(Clone)]
struct Sink {
    written: Arc<Mutex<Vec<u8>>>,
    writes: Arc<Mutex<usize>>,
    max_per_write: usize,
    fail: Option<io::ErrorKind>,
}

impl Sink {
    fn new(max_per_write: usize) -> Self {
        Sink {
            written: Arc::default(),
            writes: Arc::default(),
            max_per_write,
            fail: None,
        }
    }
    fn failing(kind: io::ErrorKind) -> Self {
        Sink {
            fail: Some(kind),
            ..Sink::new(usize::MAX)
        }
    }
    fn bytes(&self) -> Vec<u8> {
        self.written.lock().unwrap().clone()
    }
}

impl AsyncWrite for Sink {
    fn poll_write(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if let Some(kind) = self.fail {
            return Poll::Ready(Err(kind.into()));
        }
        let n = buf.len().min(self.max_per_write);
        self.written.lock().unwrap().extend_from_slice(&buf[..n]);
        *self.writes.lock().unwrap() += 1;
        Poll::Ready(Ok(n))
    }
    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// The wire form of one frame.
fn wire(body: &[u8]) -> Vec<u8> {
    let mut v = (body.len() as u32).to_be_bytes().to_vec();
    v.extend_from_slice(body);
    v
}

fn pattern(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i % 251) as u8).collect()
}

// ------------------------------------------------------------------ constants

#[test]
fn wire_limit_is_the_frame_limit_plus_64_kib_of_overhead() {
    // Case: the public framing constants.
    // Expected: overhead 65 536; wire limit 2 MiB + 64 KiB = 2 162 688.
    assert_eq!(FRAME_OVERHEAD_BYTES, 65_536);
    assert_eq!(MAX_WIRE_FRAME_BYTES, 2_162_688);
    assert_eq!(MAX_WIRE_FRAME_BYTES, MAX_FRAME_BYTES + FRAME_OVERHEAD_BYTES);
}

// ------------------------------------------------------------------ writer: wire format

#[tokio::test]
async fn writer_emits_a_big_endian_length_then_the_body() {
    // Case: send [1, 2, 3], then an empty frame, then 300 bytes.
    // Expected: 00 00 00 03 01 02 03 | 00 00 00 00 | 00 00 01 2c + 300 bytes.
    let sink = Sink::new(usize::MAX);
    let mut w = FrameWriter::new(sink.clone());
    w.send_frame(&[1, 2, 3]).await.unwrap();
    w.send_frame(&[]).await.unwrap();
    w.send_frame(&pattern(300)).await.unwrap();
    let mut want = vec![0, 0, 0, 3, 1, 2, 3, 0, 0, 0, 0, 0, 0, 0x01, 0x2c];
    want.extend_from_slice(&pattern(300));
    assert_eq!(sink.bytes(), want);
}

#[tokio::test]
async fn small_frames_are_written_with_a_single_write() {
    // Case: frames of 0, 1 and 16 384 bytes (the coalescing limit) into a sink that counts writes.
    // Expected: exactly one write per frame (header and body together, so a small message is
    // one TCP segment).
    for n in [0usize, 1, 16 * 1024] {
        let sink = Sink::new(usize::MAX);
        let mut w = FrameWriter::new(sink.clone());
        w.send_frame(&pattern(n)).await.unwrap();
        assert_eq!(*sink.writes.lock().unwrap(), 1, "{n} bytes");
        assert_eq!(sink.bytes(), wire(&pattern(n)), "{n} bytes");
    }
}

#[tokio::test]
async fn large_frames_are_written_as_header_then_body() {
    // Case: a frame of 16 385 bytes (one more than the coalescing limit).
    // Expected: two writes (4-byte header, then the body) and the same wire bytes.
    let sink = Sink::new(usize::MAX);
    let mut w = FrameWriter::new(sink.clone());
    w.send_frame(&pattern(16 * 1024 + 1)).await.unwrap();
    assert_eq!(*sink.writes.lock().unwrap(), 2);
    assert_eq!(sink.bytes(), wire(&pattern(16 * 1024 + 1)));
}

#[tokio::test]
async fn writer_completes_frames_over_a_stream_that_takes_one_byte_per_write() {
    // Case: a small frame and a 20 000-byte frame into a sink accepting 1 byte per write.
    // Expected: the full wire bytes arrive, nothing lost or duplicated.
    let sink = Sink::new(1);
    let mut w = FrameWriter::new(sink.clone());
    w.send_frame(b"hello").await.unwrap();
    w.send_frame(&pattern(20_000)).await.unwrap();
    let mut want = wire(b"hello");
    want.extend_from_slice(&wire(&pattern(20_000)));
    assert_eq!(sink.bytes(), want);
}

#[tokio::test]
async fn writer_through_the_frame_sender_trait() {
    // Case: send via `FrameSender::send` (the interface lp-sync uses).
    // Expected: same wire bytes as send_frame.
    let sink = Sink::new(usize::MAX);
    let mut w = FrameWriter::new(sink.clone());
    FrameSender::send(&mut w, vec![9, 8]).await.unwrap();
    assert_eq!(sink.bytes(), vec![0, 0, 0, 2, 9, 8]);
}

#[tokio::test]
async fn get_ref_exposes_the_wrapped_stream() {
    // Case: a writer around a sink and a reader around a script.
    // Expected: get_ref returns the wrapped objects (same shared buffer / same remaining steps).
    let sink = Sink::new(7);
    let w = FrameWriter::new(sink.clone());
    assert_eq!(w.get_ref().max_per_write, 7);
    assert!(Arc::ptr_eq(&w.get_ref().written, &sink.written));
    let r = FrameReader::new(Script::new(vec![Step::Eof, Step::Eof]));
    assert_eq!(r.get_ref().0.len(), 2);
}

// ------------------------------------------------------------------ writer: length boundaries

#[tokio::test]
async fn writer_length_boundaries() {
    // Case: a writer limited to 8 bytes; frames of 0, 1, 8 and 9 bytes.
    // Expected: 0, 1 and 8 are sent; 9 fails with
    // Invalid("frame of 9 bytes exceeds the 8 byte limit") and writes nothing.
    let sink = Sink::new(usize::MAX);
    let mut w = FrameWriter::new(sink.clone()).with_max_frame(8);
    for n in [0usize, 1, 8] {
        assert_eq!(w.send_frame(&pattern(n)).await, Ok(()), "{n} bytes");
    }
    let before = sink.bytes();
    assert_eq!(
        w.send_frame(&pattern(9)).await,
        Err(CoreError::Invalid(
            "frame of 9 bytes exceeds the 8 byte limit".into()
        ))
    );
    assert_eq!(sink.bytes(), before, "nothing written for the refused frame");
    // The writer is still usable after refusing a frame.
    assert_eq!(w.send_frame(&[5]).await, Ok(()));
    let mut want = before;
    want.extend_from_slice(&wire(&[5]));
    assert_eq!(sink.bytes(), want);
}

#[tokio::test]
async fn writer_with_a_zero_limit_sends_only_empty_frames() {
    // Case: with_max_frame(0); an empty frame and a 1-byte frame.
    // Expected: empty frame ok (00 00 00 00); 1 byte refused with the limit in the message.
    let sink = Sink::new(usize::MAX);
    let mut w = FrameWriter::new(sink.clone()).with_max_frame(0);
    assert_eq!(w.send_frame(&[]).await, Ok(()));
    assert_eq!(
        w.send_frame(&[1]).await,
        Err(CoreError::Invalid(
            "frame of 1 bytes exceeds the 0 byte limit".into()
        ))
    );
    assert_eq!(sink.bytes(), vec![0, 0, 0, 0]);
}

#[tokio::test]
async fn default_writer_limit_is_the_wire_limit() {
    // Case: a default writer; frames of exactly MAX_WIRE_FRAME_BYTES and one byte more.
    // Expected: the first is written in full; the second fails with
    // Invalid("frame of 2162689 bytes exceeds the 2162688 byte limit").
    let sink = Sink::new(usize::MAX);
    let mut w = FrameWriter::new(sink.clone());
    assert_eq!(w.send_frame(&vec![7u8; MAX_WIRE_FRAME_BYTES]).await, Ok(()));
    assert_eq!(sink.bytes().len(), 4 + MAX_WIRE_FRAME_BYTES);
    assert_eq!(&sink.bytes()[..4], &[0x00, 0x21, 0x00, 0x00]);
    assert_eq!(
        w.send_frame(&vec![7u8; MAX_WIRE_FRAME_BYTES + 1]).await,
        Err(CoreError::Invalid(
            "frame of 2162689 bytes exceeds the 2162688 byte limit".into()
        ))
    );
    assert_eq!(sink.bytes().len(), 4 + MAX_WIRE_FRAME_BYTES);
}

// ------------------------------------------------------------------ writer: failures

#[tokio::test]
async fn writer_maps_stream_errors() {
    // Case: the stream fails every write with a given error kind.
    // Expected: connection-level kinds become Closed, TimedOut becomes Timeout, anything else Io.
    use io::ErrorKind::*;
    let rows = [
        (BrokenPipe, CoreError::Closed),
        (ConnectionReset, CoreError::Closed),
        (ConnectionAborted, CoreError::Closed),
        (NotConnected, CoreError::Closed),
        (UnexpectedEof, CoreError::Closed),
        (TimedOut, CoreError::Timeout),
    ];
    for (kind, want) in rows {
        let mut w = FrameWriter::new(Sink::failing(kind));
        assert_eq!(w.send_frame(b"x").await, Err(want), "{kind:?}");
    }
    let mut w = FrameWriter::new(Sink::failing(PermissionDenied));
    assert!(matches!(
        w.send_frame(b"x").await,
        Err(CoreError::Io(_))
    ));
}

#[tokio::test]
async fn send_after_the_peer_is_gone_fails_with_closed() {
    // Case: the reading end of an in-memory pipe is dropped, then a frame is sent.
    // Expected: CoreError::Closed.
    let (a, b) = tokio::io::duplex(64);
    drop(b);
    let mut w = FrameWriter::new(a);
    assert_eq!(w.send_frame(b"late").await, Err(CoreError::Closed));
}

#[tokio::test]
async fn send_after_close_fails_with_closed() {
    // Case: close() the writer, then send.
    // Expected: the peer sees a clean end after the frames sent before; the late send fails
    // with Closed.
    let (a, b) = tokio::io::duplex(64);
    let mut w = FrameWriter::new(a);
    let mut r = FrameReader::new(b);
    w.send_frame(b"one").await.unwrap();
    w.close().await.unwrap();
    assert_eq!(w.send_frame(b"two").await, Err(CoreError::Closed));
    assert_eq!(r.recv_frame().await, Ok(Some(b"one".to_vec())));
    assert_eq!(r.recv_frame().await, Ok(None));
}

#[tokio::test(start_paused = true)]
async fn write_timeout_fires_when_the_peer_stops_reading() {
    // Case: a 1 000-byte frame into a 16-byte pipe nobody reads, write timeout 5 s.
    // Expected: CoreError::Timeout after 5 s (not earlier, not a hang).
    let (a, _b) = tokio::io::duplex(16);
    let mut w = FrameWriter::new(a);
    w.set_write_timeout(Some(Duration::from_secs(5)));
    let start = tokio::time::Instant::now();
    assert_eq!(w.send_frame(&pattern(1000)).await, Err(CoreError::Timeout));
    let waited = start.elapsed();
    assert!(
        waited >= Duration::from_secs(5) && waited < Duration::from_millis(5_100),
        "{waited:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn write_timeout_does_not_fire_when_the_write_completes() {
    // Case: write timeout 5 s, a frame that fits the pipe.
    // Expected: Ok, and the frame is readable on the other side.
    let (a, b) = tokio::io::duplex(1024);
    let mut w = FrameWriter::new(a);
    w.set_write_timeout(Some(Duration::from_secs(5)));
    assert_eq!(w.send_frame(b"fits").await, Ok(()));
    let mut r = FrameReader::new(b);
    assert_eq!(r.recv_frame().await, Ok(Some(b"fits".to_vec())));
}

#[tokio::test(start_paused = true)]
async fn without_a_write_timeout_a_slow_reader_only_delays_the_send() {
    // Case: no write timeout; the reader starts 60 s after the sender.
    // Expected: the send completes once the reader drains the pipe; the frame is intact.
    let (a, b) = tokio::io::duplex(16);
    let mut w = FrameWriter::new(a);
    let frame = pattern(1000);
    let expected = frame.clone();
    let reader = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
        let mut r = FrameReader::new(b);
        r.recv_frame().await
    });
    assert_eq!(w.send_frame(&frame).await, Ok(()));
    assert_eq!(reader.await.unwrap(), Ok(Some(expected)));
}

// ------------------------------------------------------------------ reader: length boundaries

#[tokio::test]
async fn reader_length_boundaries() {
    // Case: a reader limited to 8 bytes receives frames announced as 0, 1, 8 and 9 bytes.
    // Expected: 0, 1 and 8 are delivered; 9 fails with
    // Protocol("peer announced a 9 byte frame; limit is 8"), then the reader stays Closed.
    let mut stream = Vec::new();
    for n in [0usize, 1, 8] {
        stream.extend_from_slice(&wire(&pattern(n)));
    }
    stream.extend_from_slice(&wire(&pattern(9)));
    let mut r = FrameReader::new(Script::new(vec![Step::Data(stream)])).with_max_frame(8);
    for n in [0usize, 1, 8] {
        assert_eq!(r.recv_frame().await, Ok(Some(pattern(n))), "{n} bytes");
    }
    assert_eq!(
        r.recv_frame().await,
        Err(CoreError::Protocol(
            "peer announced a 9 byte frame; limit is 8".into()
        ))
    );
    assert_eq!(r.recv_frame().await, Err(CoreError::Closed));
    assert_eq!(r.recv_frame().await, Err(CoreError::Closed));
}

#[tokio::test]
async fn reader_with_a_zero_limit_accepts_only_empty_frames() {
    // Case: with_max_frame(0); two empty frames then a 1-byte frame.
    // Expected: two empty frames, then Protocol("peer announced a 1 byte frame; limit is 0").
    let mut stream = wire(&[]);
    stream.extend_from_slice(&wire(&[]));
    stream.extend_from_slice(&wire(&[1]));
    let mut r = FrameReader::new(Script::new(vec![Step::Data(stream)])).with_max_frame(0);
    assert_eq!(r.recv_frame().await, Ok(Some(vec![])));
    assert_eq!(r.recv_frame().await, Ok(Some(vec![])));
    assert_eq!(
        r.recv_frame().await,
        Err(CoreError::Protocol(
            "peer announced a 1 byte frame; limit is 0".into()
        ))
    );
}

#[tokio::test]
async fn default_reader_limit_is_the_wire_limit() {
    // Case: a default reader; headers announcing MAX_WIRE_FRAME_BYTES + 1 and u32::MAX bytes.
    // Expected: Protocol error naming the announced size and the limit 2162688, before any
    // body byte is read.
    for (announced, msg) in [
        (
            (MAX_WIRE_FRAME_BYTES + 1) as u32,
            "peer announced a 2162689 byte frame; limit is 2162688",
        ),
        (
            u32::MAX,
            "peer announced a 4294967295 byte frame; limit is 2162688",
        ),
    ] {
        let mut r = FrameReader::new(Script::new(vec![
            Step::Data(announced.to_be_bytes().to_vec()),
            Step::Hang,
        ]));
        assert_eq!(r.recv_frame().await, Err(CoreError::Protocol(msg.into())));
        assert_eq!(r.recv_frame().await, Err(CoreError::Closed));
    }
}

#[tokio::test]
async fn default_reader_accepts_a_frame_of_exactly_the_wire_limit() {
    // Case: a frame of MAX_WIRE_FRAME_BYTES through an in-memory pipe.
    // Expected: delivered complete and unchanged.
    let (a, b) = tokio::io::duplex(256 * 1024);
    let mut w = FrameWriter::new(a);
    let mut r = FrameReader::new(b);
    let frame = pattern(MAX_WIRE_FRAME_BYTES);
    let expected = frame.clone();
    let sender = tokio::spawn(async move { w.send_frame(&frame).await });
    let got = r.recv_frame().await.unwrap().unwrap();
    assert_eq!(got.len(), MAX_WIRE_FRAME_BYTES);
    assert!(got == expected, "frame content differs");
    assert_eq!(sender.await.unwrap(), Ok(()));
}

#[tokio::test]
async fn garbage_instead_of_a_header_is_rejected_as_an_oversized_frame() {
    // Case: the peer speaks another protocol: "GET / HTTP/1.1\r\n".
    // Expected: the first 4 bytes "GET " read as length 0x47455420 = 1195725856, which is over
    // the limit: Protocol error; afterwards Closed.
    let mut r = FrameReader::new(Script::new(vec![Step::Data(
        b"GET / HTTP/1.1\r\n".to_vec(),
    )]));
    assert_eq!(
        r.recv_frame().await,
        Err(CoreError::Protocol(
            "peer announced a 1195725856 byte frame; limit is 2162688".into()
        ))
    );
    assert_eq!(r.recv_frame().await, Err(CoreError::Closed));
}

// ------------------------------------------------------------------ reader: partial reads

#[tokio::test]
async fn reader_reassembles_frames_delivered_one_byte_at_a_time() {
    // Case: three frames (5 bytes, empty, 300 bytes) arriving one byte per read.
    // Expected: the same three frames, then a clean end.
    let mut stream = wire(b"hello");
    stream.extend_from_slice(&wire(&[]));
    stream.extend_from_slice(&wire(&pattern(300)));
    let mut r = FrameReader::new(Script::byte_by_byte(&stream));
    assert_eq!(r.recv_frame().await, Ok(Some(b"hello".to_vec())));
    assert_eq!(r.recv_frame().await, Ok(Some(vec![])));
    assert_eq!(r.recv_frame().await, Ok(Some(pattern(300))));
    assert_eq!(r.recv_frame().await, Ok(None));
}

#[tokio::test]
async fn reader_splits_several_frames_that_arrive_in_one_read() {
    // Case: four frames delivered by a single read.
    // Expected: four separate frames in order, then a clean end.
    let frames: [&[u8]; 4] = [b"a", b"", b"ccc", b"dddd"];
    let stream: Vec<u8> = frames.iter().flat_map(|f| wire(f)).collect();
    let mut r = FrameReader::new(Script::new(vec![Step::Data(stream)]));
    for f in frames {
        assert_eq!(r.recv_frame().await, Ok(Some(f.to_vec())));
    }
    assert_eq!(r.recv_frame().await, Ok(None));
}

#[tokio::test]
async fn reader_handles_every_split_point_of_header_and_body() {
    // Case: one 6-byte frame (10 wire bytes) split into two reads at every position 1..9.
    // Expected: the frame is delivered intact for every split.
    let stream = wire(b"abcdef");
    for cut in 1..stream.len() {
        let mut r = FrameReader::new(Script::new(vec![
            Step::Data(stream[..cut].to_vec()),
            Step::Data(stream[cut..].to_vec()),
        ]));
        assert_eq!(
            r.recv_frame().await,
            Ok(Some(b"abcdef".to_vec())),
            "split at {cut}"
        );
        assert_eq!(r.recv_frame().await, Ok(None), "split at {cut}");
    }
}

#[tokio::test]
async fn reader_delivers_a_frame_larger_than_its_read_chunk() {
    // Case: a 200 000-byte frame (the reader grows its buffer 64 KiB at a time) in reads of
    // 70 000 bytes.
    // Expected: the frame is delivered intact.
    let stream = wire(&pattern(200_000));
    let steps = stream.chunks(70_000).map(|c| Step::Data(c.to_vec())).collect();
    let mut r = FrameReader::new(Script::new(steps));
    let got = r.recv_frame().await.unwrap().unwrap();
    assert!(got == pattern(200_000), "frame content differs");
    assert_eq!(r.recv_frame().await, Ok(None));
}

#[tokio::test]
async fn reader_through_the_frame_receiver_trait() {
    // Case: receive via `FrameReceiver::recv`.
    // Expected: same result as recv_frame.
    let mut r = FrameReader::new(Script::new(vec![Step::Data(wire(b"x"))]));
    assert_eq!(FrameReceiver::recv(&mut r).await, Ok(Some(b"x".to_vec())));
    assert_eq!(FrameReceiver::recv(&mut r).await, Ok(None));
}

// ------------------------------------------------------------------ reader: end of stream

#[tokio::test]
async fn end_of_stream_before_any_byte_is_a_clean_close() {
    // Case: the stream ends immediately.
    // Expected: Ok(None), and it stays Ok(None).
    let mut r = FrameReader::new(Script::new(vec![Step::Eof]));
    assert_eq!(r.recv_frame().await, Ok(None));
    assert_eq!(r.recv_frame().await, Ok(None));
}

#[tokio::test]
async fn end_of_stream_inside_the_header_is_an_abrupt_close() {
    // Case: the stream ends after 1, 2 or 3 header bytes.
    // Expected: CoreError::Closed (not a clean None), and it stays Closed.
    for n in 1..=3usize {
        let mut r = FrameReader::new(Script::new(vec![
            Step::Data(vec![0u8; n]),
            Step::Eof,
        ]));
        assert_eq!(r.recv_frame().await, Err(CoreError::Closed), "{n} header bytes");
        assert_eq!(r.recv_frame().await, Err(CoreError::Closed), "{n} header bytes");
    }
}

#[tokio::test]
async fn end_of_stream_inside_the_body_is_an_abrupt_close() {
    // Case: a 10-byte frame is announced; the stream ends after 0, 1 or 9 body bytes.
    // Expected: CoreError::Closed each time; no partial frame is ever delivered.
    for have in [0usize, 1, 9] {
        let mut bytes = 10u32.to_be_bytes().to_vec();
        bytes.extend_from_slice(&pattern(have));
        let mut r = FrameReader::new(Script::new(vec![Step::Data(bytes), Step::Eof]));
        assert_eq!(r.recv_frame().await, Err(CoreError::Closed), "{have} body bytes");
        assert_eq!(r.recv_frame().await, Err(CoreError::Closed), "{have} body bytes");
    }
}

#[tokio::test]
async fn complete_frames_before_a_truncated_one_are_still_delivered() {
    // Case: one complete frame followed by half a frame and the end of the stream.
    // Expected: the complete frame, then Closed.
    let mut stream = wire(b"whole");
    stream.extend_from_slice(&8u32.to_be_bytes());
    stream.extend_from_slice(b"half");
    let mut r = FrameReader::new(Script::new(vec![Step::Data(stream), Step::Eof]));
    assert_eq!(r.recv_frame().await, Ok(Some(b"whole".to_vec())));
    assert_eq!(r.recv_frame().await, Err(CoreError::Closed));
}

// ------------------------------------------------------------------ reader: I/O errors

#[tokio::test]
async fn reader_maps_stream_errors_and_stays_failed() {
    // Case: the stream fails with a given error kind (before any byte, and inside a body).
    // Expected: connection-level kinds → Closed, TimedOut → Timeout, others → Io; every later
    // call returns Closed.
    use io::ErrorKind::*;
    let rows = [
        (ConnectionReset, Some(CoreError::Closed)),
        (ConnectionAborted, Some(CoreError::Closed)),
        (BrokenPipe, Some(CoreError::Closed)),
        (NotConnected, Some(CoreError::Closed)),
        (UnexpectedEof, Some(CoreError::Closed)),
        (TimedOut, Some(CoreError::Timeout)),
        (PermissionDenied, None),
    ];
    for (kind, want) in rows {
        for prefix in [Vec::new(), {
            let mut p = 10u32.to_be_bytes().to_vec();
            p.extend_from_slice(b"abc");
            p
        }] {
            let label = format!("{kind:?} after {} bytes", prefix.len());
            let mut steps = Vec::new();
            if !prefix.is_empty() {
                steps.push(Step::Data(prefix));
            }
            steps.push(Step::Error(kind));
            steps.push(Step::Data(wire(b"never")));
            let mut r = FrameReader::new(Script::new(steps));
            let got = r.recv_frame().await;
            match &want {
                Some(w) => assert_eq!(got, Err(w.clone()), "{label}"),
                None => assert!(matches!(got, Err(CoreError::Io(_))), "{label}: {got:?}"),
            }
            assert_eq!(r.recv_frame().await, Err(CoreError::Closed), "{label}");
        }
    }
}

// ------------------------------------------------------------------ reader: idle timeout

#[tokio::test]
async fn idle_timeout_accessors() {
    // Case: a new reader; set 3 s; clear.
    // Expected: None, Some(3 s), None.
    let mut r = FrameReader::new(Script::new(vec![]));
    assert_eq!(r.idle_timeout(), None);
    r.set_idle_timeout(Some(Duration::from_secs(3)));
    assert_eq!(r.idle_timeout(), Some(Duration::from_secs(3)));
    r.set_idle_timeout(None);
    assert_eq!(r.idle_timeout(), None);
}

#[tokio::test(start_paused = true)]
async fn idle_timeout_inside_a_frame_keeps_the_bytes_already_received() {
    // Case: idle timeout 5 s; the header and 3 of 6 body bytes arrive, then silence, then the
    // remaining 3 bytes.
    // Expected: Timeout while stalled (twice in a row); after the rest arrives the complete
    // frame is delivered — no bytes lost or duplicated.
    let (mut a, b) = tokio::io::duplex(64);
    let mut r = FrameReader::new(b);
    r.set_idle_timeout(Some(Duration::from_secs(5)));
    a.write_all(&[0, 0, 0, 6, b'a', b'b', b'c']).await.unwrap();
    assert_eq!(r.recv_frame().await, Err(CoreError::Timeout));
    assert_eq!(r.recv_frame().await, Err(CoreError::Timeout));
    a.write_all(b"def").await.unwrap();
    assert_eq!(r.recv_frame().await, Ok(Some(b"abcdef".to_vec())));
}

#[tokio::test(start_paused = true)]
async fn idle_timeout_inside_the_header_keeps_the_bytes_already_received() {
    // Case: idle timeout 5 s; 2 header bytes arrive, silence, then the rest of the frame.
    // Expected: Timeout, then the complete frame.
    let (mut a, b) = tokio::io::duplex(64);
    let mut r = FrameReader::new(b);
    r.set_idle_timeout(Some(Duration::from_secs(5)));
    a.write_all(&[0, 0]).await.unwrap();
    assert_eq!(r.recv_frame().await, Err(CoreError::Timeout));
    a.write_all(&[0, 2, 7, 8]).await.unwrap();
    assert_eq!(r.recv_frame().await, Ok(Some(vec![7, 8])));
}

#[tokio::test(start_paused = true)]
async fn idle_timeout_counts_silence_not_total_time() {
    // Case: idle timeout 5 s; a 12-byte wire frame trickles in at one byte every 3 s (36 s in
    // total, never more than 3 s of silence).
    // Expected: the frame is delivered after 36 s; no Timeout.
    let (mut a, b) = tokio::io::duplex(64);
    let mut r = FrameReader::new(b);
    r.set_idle_timeout(Some(Duration::from_secs(5)));
    let writer = tokio::spawn(async move {
        for byte in wire(b"trickle!") {
            tokio::time::sleep(Duration::from_secs(3)).await;
            a.write_all(&[byte]).await.unwrap();
        }
        a
    });
    let start = tokio::time::Instant::now();
    assert_eq!(r.recv_frame().await, Ok(Some(b"trickle!".to_vec())));
    let waited = start.elapsed();
    assert!(
        waited >= Duration::from_secs(36) && waited < Duration::from_secs(37),
        "{waited:?}"
    );
    writer.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn clean_close_wins_over_the_idle_timeout() {
    // Case: idle timeout 5 s; the peer closes after 1 s without sending anything.
    // Expected: Ok(None) after 1 s.
    let (a, b) = tokio::io::duplex(64);
    let mut r = FrameReader::new(b);
    r.set_idle_timeout(Some(Duration::from_secs(5)));
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(1)).await;
        drop(a);
    });
    assert_eq!(r.recv_frame().await, Ok(None));
}

#[tokio::test(start_paused = true)]
async fn without_an_idle_timeout_the_reader_waits() {
    // Case: no idle timeout; the frame arrives after one hour.
    // Expected: the frame is delivered (no Timeout).
    let (mut a, b) = tokio::io::duplex(64);
    let mut r = FrameReader::new(b);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(3600)).await;
        a.write_all(&wire(b"late")).await.unwrap();
        a
    });
    assert_eq!(r.recv_frame().await, Ok(Some(b"late".to_vec())));
}

// ------------------------------------------------------------------ reader: cancellation

#[tokio::test(start_paused = true)]
async fn dropping_a_pending_recv_loses_no_bytes_at_any_split_point() {
    // Case: a frame is delivered in two parts; the first recv is cancelled (dropped by a
    // 1 s timeout) between the parts — for every split position of the 12 wire bytes.
    // Expected: the next recv returns the complete frame, and the following frame is intact too.
    let first = wire(b"12345678");
    let second = wire(b"next");
    for cut in 1..first.len() {
        let (mut a, b) = tokio::io::duplex(1024);
        let mut r = FrameReader::new(b);
        a.write_all(&first[..cut]).await.unwrap();
        let cancelled = tokio::time::timeout(Duration::from_secs(1), r.recv_frame()).await;
        assert!(cancelled.is_err(), "split at {cut}: recv must still be pending");
        a.write_all(&first[cut..]).await.unwrap();
        a.write_all(&second).await.unwrap();
        assert_eq!(
            r.recv_frame().await,
            Ok(Some(b"12345678".to_vec())),
            "split at {cut}"
        );
        assert_eq!(r.recv_frame().await, Ok(Some(b"next".to_vec())), "split at {cut}");
    }
}

// ------------------------------------------------------------------ end to end over a pipe

#[tokio::test]
async fn interleaved_sizes_round_trip_through_a_small_pipe() {
    // Case: 200 frames of sizes 0..=40 000 (varying) through a 4 KiB pipe, writer and reader
    // in separate tasks.
    // Expected: every frame arrives intact and in order, then a clean end.
    let (a, b) = tokio::io::duplex(4096);
    let mut w = FrameWriter::new(a);
    let mut r = FrameReader::new(b);
    let sizes: Vec<usize> = (0..200).map(|i| (i * 7919) % 40_001).collect();
    let to_send = sizes.clone();
    let sender = tokio::spawn(async move {
        for (i, n) in to_send.into_iter().enumerate() {
            w.send_frame(&vec![i as u8; n]).await.unwrap();
        }
        w.close().await.unwrap();
    });
    for (i, n) in sizes.into_iter().enumerate() {
        let got = r.recv_frame().await.unwrap().unwrap();
        assert_eq!(got.len(), n, "frame {i}");
        assert!(got.iter().all(|b| *b == i as u8), "frame {i}");
    }
    assert_eq!(r.recv_frame().await, Ok(None));
    sender.await.unwrap();
}

#[tokio::test]
async fn raw_bytes_written_by_the_writer_match_what_a_plain_reader_sees() {
    // Case: the writer sends two frames through a pipe read with plain `read_to_end`.
    // Expected: length-prefixed bytes exactly as specified (interoperability with any peer).
    let (a, mut b) = tokio::io::duplex(1024);
    let mut w = FrameWriter::new(a);
    w.send_frame(&[0xaa, 0xbb]).await.unwrap();
    w.send_frame(&[]).await.unwrap();
    w.close().await.unwrap();
    drop(w);
    let mut raw = Vec::new();
    b.read_to_end(&mut raw).await.unwrap();
    assert_eq!(raw, vec![0, 0, 0, 2, 0xaa, 0xbb, 0, 0, 0, 0]);
}
