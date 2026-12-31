//! ClientHello fragmentation: the first TLS write is split into tiny TCP segments
//! with short pauses so deep packet inspection cannot see the SNI in one segment.
//! Every later write passes through untouched.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// Size range of the tiny ClientHello segments.
pub const MIN_CHUNK: usize = 1;
pub const MAX_CHUNK: usize = 4;
/// Pause range between tiny segments.
pub const MIN_GAP: Duration = Duration::from_millis(1);
pub const MAX_GAP: Duration = Duration::from_millis(3);
/// Number of leading ClientHello bytes that are fragmented; the rest follows whole.
/// The SNI sits within the first ~200 bytes, so fragmenting only the prefix keeps
/// the handshake fast (~30 ms) while still breaking the SNI across TCP segments.
pub const FRAGMENT_PREFIX: usize = 128;
/// Default tiny segment size for the fragmented prefix.
pub const DEFAULT_CHUNK: usize = 4;
/// Default pause between tiny segments.
pub const DEFAULT_GAP: Duration = Duration::from_millis(1);

/// Wrapper that fragments only the first write of the inner stream.
pub struct FragmentStream<S> {
    inner: S,
    first_write: bool,
    pending: Vec<u8>,
    offset: usize,
    chunk: usize,
    gap: Duration,
    prefix: usize,
    delay: Option<tokio::task::JoinHandle<()>>,
}

impl<S> FragmentStream<S> {
    pub fn new(inner: S) -> Self {
        Self {
            inner,
            first_write: true,
            pending: Vec::new(),
            offset: 0,
            chunk: DEFAULT_CHUNK,
            gap: DEFAULT_GAP,
            prefix: FRAGMENT_PREFIX,
            delay: None,
        }
    }

    /// Use fixed chunk size and pause (tests and tuning).
    pub fn with_timing(inner: S, chunk: usize, gap: Duration) -> Self {
        let mut stream = Self::new(inner);
        stream.chunk = chunk.clamp(MIN_CHUNK, MAX_CHUNK);
        stream.gap = gap.clamp(MIN_GAP, MAX_GAP);
        stream.prefix = usize::MAX;
        stream
    }

    pub fn into_inner(self) -> S {
        self.inner
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for FragmentStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for FragmentStream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        if !self.first_write {
            return Pin::new(&mut self.inner).poll_write(cx, buf);
        }
        if self.pending.is_empty() {
            self.pending = buf.to_vec();
            self.offset = 0;
        }
        if let Some(delay) = self.delay.as_mut() {
            if Pin::new(delay).poll(cx).is_pending() {
                return Poll::Pending;
            }
            self.delay = None;
        }
        if self.offset >= self.pending.len() {
            self.first_write = false;
            self.pending.clear();
            return Poll::Ready(Ok(buf.len()));
        }
        let end = if self.offset >= self.prefix {
            self.pending.len()
        } else {
            (self.offset + self.chunk).min(self.pending.len())
        };
        let slice = self.pending[self.offset..end].to_vec();
        match Pin::new(&mut self.inner).poll_write(cx, &slice) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Err(err)) => Poll::Ready(Err(err)),
            Poll::Ready(Ok(written)) => {
                self.offset += written;
                if self.offset >= self.pending.len() {
                    self.first_write = false;
                    self.pending.clear();
                    Poll::Ready(Ok(buf.len()))
                } else {
                    // The timer of the runtime is 15 ms coarse on Windows, which made
                    // every connection wait half a second; a sleeping thread is exact.
                    let gap = self.gap;
                    let mut delay = tokio::task::spawn_blocking(move || std::thread::sleep(gap));
                    // Poll once now so the wait registers its waker.
                    if Pin::new(&mut delay).poll(cx).is_ready() {
                        cx.waker().wake_by_ref();
                    } else {
                        self.delay = Some(delay);
                    }
                    Poll::Pending
                }
            }
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        if self.first_write && !self.pending.is_empty() {
            // A flush while the first write is still being fragmented keeps
            // draining the remaining chunks (poll_write ignores the empty buffer
            // while pending is non-empty); it never sleeps without progress.
            match self.as_mut().poll_write(cx, &[]) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Err(err)) => return Poll::Ready(Err(err)),
                Poll::Ready(Ok(_)) => {}
            }
        }
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    #[derive(Clone, Default)]
    struct Recorder {
        chunks: Arc<Mutex<Vec<Vec<u8>>>>,
    }

    struct RecordingSink {
        recorder: Recorder,
        max_per_call: usize,
    }

    impl AsyncRead for RecordingSink {
        fn poll_read(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _buf: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            Poll::Pending
        }
    }

    impl AsyncWrite for RecordingSink {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            let this = self.get_mut();
            let take = buf.len().min(this.max_per_call);
            this.recorder
                .chunks
                .lock()
                .unwrap()
                .push(buf[..take].to_vec());
            Poll::Ready(Ok(take))
        }
        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn first_write_is_split_into_small_chunks_with_pauses() {
        use tokio::io::AsyncWriteExt;
        let recorder = Recorder::default();
        let sink = RecordingSink {
            recorder: recorder.clone(),
            max_per_call: usize::MAX,
        };
        let mut stream = FragmentStream::with_timing(sink, 2, Duration::from_millis(1));
        let payload: Vec<u8> = (0..24u8).collect();
        let started = Instant::now();
        stream.write_all(&payload).await.unwrap();
        stream.flush().await.unwrap();
        let elapsed = started.elapsed();
        let chunks = recorder.chunks.lock().unwrap().clone();
        assert!(
            chunks.len() >= 12,
            "expected many small chunks, got {}",
            chunks.len()
        );
        for chunk in &chunks {
            assert!(chunk.len() <= MAX_CHUNK, "chunk too large: {}", chunk.len());
            assert!(!chunk.is_empty());
        }
        let rejoined: Vec<u8> = chunks.iter().flatten().copied().collect();
        assert_eq!(rejoined, payload);
        assert!(
            elapsed >= Duration::from_millis(10),
            "expected pauses, elapsed {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn later_writes_pass_through_unchanged() {
        use tokio::io::AsyncWriteExt;
        let recorder = Recorder::default();
        let sink = RecordingSink {
            recorder: recorder.clone(),
            max_per_call: usize::MAX,
        };
        let mut stream = FragmentStream::with_timing(sink, 2, Duration::from_millis(1));
        stream.write_all(b"hello").await.unwrap();
        stream.flush().await.unwrap();
        let before = recorder.chunks.lock().unwrap().len();
        let big = vec![7u8; 100];
        stream.write_all(&big).await.unwrap();
        stream.flush().await.unwrap();
        let chunks = recorder.chunks.lock().unwrap().clone();
        assert_eq!(chunks.len(), before + 1);
        assert_eq!(chunks.last().unwrap(), &big);
    }

    #[tokio::test]
    async fn default_mode_fragments_only_the_prefix_then_sends_the_rest_whole() {
        use tokio::io::AsyncWriteExt;
        let recorder = Recorder::default();
        let sink = RecordingSink {
            recorder: recorder.clone(),
            max_per_call: usize::MAX,
        };
        let mut stream = FragmentStream::new(sink);
        let payload: Vec<u8> = (0..=255u8).collect();
        let started = Instant::now();
        stream.write_all(&payload).await.unwrap();
        stream.flush().await.unwrap();
        let elapsed = started.elapsed();
        let chunks = recorder.chunks.lock().unwrap().clone();
        let prefix_chunks = chunks.iter().filter(|c| c.len() <= MAX_CHUNK).count();
        assert!(prefix_chunks >= FRAGMENT_PREFIX / MAX_CHUNK);
        assert!(chunks.len() < 40, "too many chunks: {}", chunks.len());
        let rejoined: Vec<u8> = chunks.iter().flatten().copied().collect();
        assert_eq!(rejoined, payload);
        assert!(
            elapsed < Duration::from_millis(250),
            "too slow: {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn handles_partial_inner_writes() {
        use tokio::io::AsyncWriteExt;
        let recorder = Recorder::default();
        let sink = RecordingSink {
            recorder: recorder.clone(),
            max_per_call: 1,
        };
        let mut stream = FragmentStream::with_timing(sink, 4, Duration::from_millis(1));
        stream.write_all(b"abcdef").await.unwrap();
        stream.flush().await.unwrap();
        let chunks = recorder.chunks.lock().unwrap().clone();
        let rejoined: Vec<u8> = chunks.iter().flatten().copied().collect();
        assert_eq!(rejoined, b"abcdef");
        assert!(chunks.iter().all(|c| c.len() == 1));
    }
}
