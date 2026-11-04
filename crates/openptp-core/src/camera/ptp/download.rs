//! Moving one object's bytes to a sink: bounded GetPartialObject windows when the camera
//! supports them, otherwise one streamed GetObject. Both are written against small traits so
//! the loop logic (windows, short reads, cancellation, size checks) is tested without USB.

use async_trait::async_trait;
use tracing::{debug, warn};

use crate::camera::ChunkSink;
use crate::cancel::CancelToken;
use crate::error::{CoreError, CoreResult, ErrorKind};

/// Bytes per GetPartialObject window. Each window is one PTP transaction: cancellation is
/// checked between windows (never inside a data phase) and other requests such as thumbnails
/// get the session between them.
pub(crate) const WINDOW: u32 = 8 * 1024 * 1024;

const SATURATED_SIZE: u64 = u32::MAX as u64;

/// The first offset GetPartialObject's 32-bit parameter can't name. No window crosses it, so
/// a 32-bit read never runs past 4 GiB and the window after it starts where
/// GetPartialObject64 takes over.
const OFFSET32_END: u64 = 1 << 32;

/// How to read a whole object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Plan {
    /// GetPartialObject(64) windows.
    Windows,
    /// One GetObject data phase.
    Stream,
}

/// Which partial read operation serves a range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PartialOp {
    /// GetPartialObject (0x101B): 32-bit offset.
    Read32,
    /// GetPartialObject64 (0x95C1): 64-bit offset.
    Read64,
}

/// The catalogue size as a known length. 0 means unknown, and 0xFFFFFFFF is what a 32-bit
/// ObjectInfo says for anything 4 GiB or larger.
pub(crate) fn known_size(size_hint: u64) -> Option<u64> {
    (size_hint != 0 && size_hint != SATURATED_SIZE).then_some(size_hint)
}

/// Windows whenever the camera can address every window, so cancelling is always clean.
pub(crate) fn plan(size_hint: u64, has_partial32: bool, has_partial64: bool) -> Plan {
    if has_partial64 || (has_partial32 && size_hint < SATURATED_SIZE) {
        Plan::Windows
    } else {
        Plan::Stream
    }
}

/// GetPartialObject when the offset fits its 32-bit parameter, else GetPartialObject64.
pub(crate) fn partial_op(
    offset: u64,
    has_partial32: bool,
    has_partial64: bool,
) -> Option<PartialOp> {
    if has_partial32 && offset <= SATURATED_SIZE {
        Some(PartialOp::Read32)
    } else if has_partial64 {
        Some(PartialOp::Read64)
    } else {
        None
    }
}

/// Random access to one object.
#[async_trait]
pub(crate) trait RangeSource: Send + Sync {
    /// Up to `len` bytes at `offset`; fewer at the end of the object.
    async fn read_at(&self, offset: u64, len: u32) -> CoreResult<Vec<u8>>;
}

/// One object's data phase, chunk by chunk.
#[async_trait]
pub(crate) trait ObjectStream: Send {
    /// The next chunk, or `None` once the object is complete.
    async fn next_chunk(&mut self) -> Option<CoreResult<Vec<u8>>>;
    /// Abort the transfer so the camera isn't left mid data phase.
    async fn cancel(&mut self) -> CoreResult<()>;
}

/// Read the object in `window`-sized ranges, the one before the 4 GiB mark ending there
/// ([`OFFSET32_END`]). With a known size, stop when it is reached (a short window mid-file is
/// legal and reading carries on); with an unknown size, the first short window is the end.
/// The total is checked against a known size.
pub(crate) async fn windowed(
    source: &dyn RangeSource,
    size: Option<u64>,
    window: u32,
    sink: ChunkSink<'_>,
    cancel: &CancelToken,
) -> CoreResult<u64> {
    let window = window.max(1);
    let mut offset = 0u64;
    let mut short_windows = 0u32;
    loop {
        cancel.check()?;
        let Some(want) = window_len(offset, size, window) else {
            break;
        };
        let mut data = source.read_at(offset, want).await?;
        if data.len() > want as usize {
            warn!(
                asked = want,
                got = data.len(),
                "the camera sent more than the window asked for; keeping the window"
            );
            data.truncate(want as usize);
        }
        let got = data.len() as u64;
        if got > 0 {
            sink(&data)?;
            offset += got;
        }
        if got < u64::from(want) {
            match size {
                Some(_) if got > 0 => short_windows += 1,
                _ => break,
            }
        }
    }
    if short_windows > 0 {
        debug!(
            short_windows,
            "the camera answered some windows short of what was asked"
        );
    }
    check_total(offset, size)?;
    Ok(offset)
}

/// How much the window at `offset` asks for: `window` bytes, fewer at a known end, and never
/// past [`OFFSET32_END`]. `None` once a known size is reached.
fn window_len(offset: u64, size: Option<u64>, window: u32) -> Option<u32> {
    let want = match size {
        Some(total) if offset >= total => return None,
        Some(total) => u32::try_from(total - offset).map_or(window, |left| left.min(window)),
        None => window,
    };
    Some(match OFFSET32_END.checked_sub(offset) {
        Some(left) if left > 0 => u32::try_from(left).map_or(want, |left| left.min(want)),
        _ => want,
    })
}

/// Feed a GetObject stream to `sink`, checking `cancel` between chunks. Cancelling, or a sink
/// failure, cancels the transfer on the camera before returning.
pub(crate) async fn pump(
    stream: &mut dyn ObjectStream,
    size: Option<u64>,
    sink: ChunkSink<'_>,
    cancel: &CancelToken,
) -> CoreResult<u64> {
    let mut total = 0u64;
    loop {
        if cancel.is_cancelled() {
            abort(stream).await;
            return Err(CoreError::cancelled());
        }
        let chunk = match stream.next_chunk().await {
            None => break,
            Some(Ok(chunk)) => chunk,
            Some(Err(err)) => return Err(err),
        };
        if let Err(err) = sink(&chunk) {
            abort(stream).await;
            return Err(err);
        }
        total += chunk.len() as u64;
    }
    check_total(total, size)?;
    Ok(total)
}

async fn abort(stream: &mut dyn ObjectStream) {
    if let Err(err) = stream.cancel().await {
        warn!(error = %err, detail = ?err.detail, "cancelling the transfer on the camera failed");
    }
}

/// The byte count must match a known size exactly.
fn check_total(total: u64, size: Option<u64>) -> CoreResult<()> {
    match size {
        Some(expected) if total < expected => Err(CoreError::new(
            ErrorKind::Protocol,
            "The camera stopped sending the file before the end.",
        )
        .with_detail(format!("received {total} of {expected} bytes"))),
        Some(expected) if total > expected => Err(CoreError::new(
            ErrorKind::Protocol,
            "The camera sent more data than the file's size.",
        )
        .with_detail(format!("received {total} bytes, expected {expected}"))),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use super::*;

    fn bytes(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8).collect()
    }

    /// An object in memory. `answer` can shorten or replace replies per call.
    struct FakeObject {
        data: Vec<u8>,
        calls: Mutex<Vec<(u64, u32)>>,
        cap: Option<usize>,
        extra: usize,
    }

    impl FakeObject {
        fn new(len: usize) -> Self {
            Self {
                data: bytes(len),
                calls: Mutex::new(Vec::new()),
                cap: None,
                extra: 0,
            }
        }

        fn calls(&self) -> Vec<(u64, u32)> {
            self.calls.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl RangeSource for FakeObject {
        async fn read_at(&self, offset: u64, len: u32) -> CoreResult<Vec<u8>> {
            self.calls.lock().unwrap().push((offset, len));
            let start = (offset as usize).min(self.data.len());
            let mut end = (start + len as usize + self.extra).min(self.data.len());
            if let Some(cap) = self.cap {
                end = end.min(start + cap);
            }
            Ok(self.data[start..end].to_vec())
        }
    }

    async fn run_windowed(
        source: &FakeObject,
        size: Option<u64>,
        window: u32,
        cancel: &CancelToken,
    ) -> (CoreResult<u64>, Vec<u8>) {
        let mut received = Vec::new();
        let mut sink = |chunk: &[u8]| -> CoreResult<()> {
            received.extend_from_slice(chunk);
            Ok(())
        };
        let result = windowed(source, size, window, &mut sink, cancel).await;
        (result, received)
    }

    #[tokio::test]
    async fn known_size_reads_exact_windows() {
        let source = FakeObject::new(35);
        let (result, received) = run_windowed(&source, Some(35), 10, &CancelToken::new()).await;
        assert_eq!(result.unwrap(), 35);
        assert_eq!(received, source.data);
        assert_eq!(source.calls(), vec![(0, 10), (10, 10), (20, 10), (30, 5)]);
    }

    #[tokio::test]
    async fn unknown_size_stops_at_first_short_window() {
        let source = FakeObject::new(25);
        let (result, received) = run_windowed(&source, None, 10, &CancelToken::new()).await;
        assert_eq!(result.unwrap(), 25);
        assert_eq!(received, source.data);
        assert_eq!(source.calls().len(), 3);

        // An exact multiple needs one more (empty) window to find the end.
        let source = FakeObject::new(20);
        let (result, _) = run_windowed(&source, None, 10, &CancelToken::new()).await;
        assert_eq!(result.unwrap(), 20);
        assert_eq!(source.calls(), vec![(0, 10), (10, 10), (20, 10)]);

        let empty = FakeObject::new(0);
        let (result, received) = run_windowed(&empty, None, 10, &CancelToken::new()).await;
        assert_eq!(result.unwrap(), 0);
        assert!(received.is_empty());
    }

    #[tokio::test]
    async fn short_windows_mid_file_keep_reading_to_the_known_size() {
        let mut source = FakeObject::new(30);
        source.cap = Some(7);
        let (result, received) = run_windowed(&source, Some(30), 10, &CancelToken::new()).await;
        assert_eq!(result.unwrap(), 30);
        assert_eq!(received, source.data);
        assert_eq!(source.calls()[1], (7, 10));
    }

    #[tokio::test]
    async fn camera_stopping_early_fails_the_size_check() {
        let source = FakeObject::new(25);
        let (result, received) = run_windowed(&source, Some(40), 10, &CancelToken::new()).await;
        let err = result.unwrap_err();
        assert_eq!(err.kind, ErrorKind::Protocol);
        assert_eq!(err.detail.as_deref(), Some("received 25 of 40 bytes"));
        assert_eq!(received.len(), 25);
    }

    #[tokio::test]
    async fn oversized_replies_are_trimmed_to_the_window() {
        let mut source = FakeObject::new(30);
        source.extra = 3;
        let (result, received) = run_windowed(&source, Some(30), 10, &CancelToken::new()).await;
        assert_eq!(result.unwrap(), 30);
        assert_eq!(received, source.data);
    }

    #[tokio::test]
    async fn cancel_is_checked_between_windows() {
        let source = FakeObject::new(100);
        let cancel = CancelToken::new();
        let mut windows = 0;
        let mut sink = |_: &[u8]| -> CoreResult<()> {
            windows += 1;
            if windows == 2 {
                cancel.cancel();
            }
            Ok(())
        };
        let err = windowed(&source, Some(100), 10, &mut sink, &cancel)
            .await
            .unwrap_err();
        assert!(err.is_cancelled());
        // The window in flight finished; no new one started.
        assert_eq!(source.calls().len(), 2);

        let already = CancelToken::new();
        already.cancel();
        let (result, _) = run_windowed(&source, Some(100), 10, &already).await;
        assert!(result.unwrap_err().is_cancelled());
    }

    #[tokio::test]
    async fn sink_failures_stop_reading() {
        let source = FakeObject::new(100);
        let mut sink = |_: &[u8]| -> CoreResult<()> {
            Err(CoreError::io(
                "Couldn't write IMG_1234.JPG",
                std::io::Error::other("disk full"),
            ))
        };
        let err = windowed(&source, Some(100), 10, &mut sink, &CancelToken::new())
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Io);
        assert_eq!(source.calls().len(), 1);
    }

    #[test]
    fn windows_never_cross_the_4_gib_mark() {
        let mark = OFFSET32_END;
        // The window that would cross it stops there, and the next starts there with the
        // 64-bit read, whether or not the size is known.
        for size in [None, Some(mark + 5_000)] {
            assert_eq!(window_len(mark - 100, size, WINDOW), Some(100), "{size:?}");
            assert_eq!(partial_op(mark - 100, true, true), Some(PartialOp::Read32));
            assert_eq!(partial_op(mark, true, true), Some(PartialOp::Read64));
        }
        assert_eq!(window_len(mark, None, WINDOW), Some(WINDOW));
        assert_eq!(window_len(mark, Some(mark + 5_000), WINDOW), Some(5_000));
        // Windows that end at the mark or lie beyond it are whole.
        assert_eq!(
            window_len(mark - u64::from(WINDOW), None, WINDOW),
            Some(WINDOW)
        );
        assert_eq!(window_len(0, None, WINDOW), Some(WINDOW));
        assert_eq!(window_len(3 * mark, None, WINDOW), Some(WINDOW));
        assert_eq!(window_len(10, Some(10), WINDOW), None);
        assert_eq!(window_len(0, Some(35), 10), Some(10));
        assert_eq!(window_len(30, Some(35), 10), Some(5));
    }

    #[tokio::test]
    async fn default_window_is_eight_mebibytes() {
        let source = FakeObject::new(WINDOW as usize + 1);
        let (result, _) = run_windowed(
            &source,
            Some(u64::from(WINDOW) + 1),
            WINDOW,
            &CancelToken::new(),
        )
        .await;
        assert_eq!(result.unwrap(), u64::from(WINDOW) + 1);
        assert_eq!(source.calls(), vec![(0, WINDOW), (u64::from(WINDOW), 1)]);
    }

    struct FakeStream {
        chunks: VecDeque<CoreResult<Vec<u8>>>,
        cancelled: bool,
    }

    impl FakeStream {
        fn of(chunks: Vec<CoreResult<Vec<u8>>>) -> Self {
            Self {
                chunks: chunks.into(),
                cancelled: false,
            }
        }
    }

    #[async_trait]
    impl ObjectStream for FakeStream {
        async fn next_chunk(&mut self) -> Option<CoreResult<Vec<u8>>> {
            self.chunks.pop_front()
        }

        async fn cancel(&mut self) -> CoreResult<()> {
            self.cancelled = true;
            self.chunks.clear();
            Ok(())
        }
    }

    #[tokio::test]
    async fn stream_delivers_every_chunk() {
        let mut stream = FakeStream::of(vec![Ok(bytes(4)), Ok(bytes(3))]);
        let mut received = Vec::new();
        let mut sink = |chunk: &[u8]| -> CoreResult<()> {
            received.extend_from_slice(chunk);
            Ok(())
        };
        let total = pump(&mut stream, Some(7), &mut sink, &CancelToken::new())
            .await
            .unwrap();
        assert_eq!(total, 7);
        assert_eq!(received.len(), 7);
        assert!(!stream.cancelled);
    }

    #[tokio::test]
    async fn stream_cancel_cancels_on_the_camera() {
        let cancel = CancelToken::new();
        let mut stream = FakeStream::of(vec![Ok(bytes(4)), Ok(bytes(4)), Ok(bytes(4))]);
        let mut seen = 0;
        let mut sink = |_: &[u8]| -> CoreResult<()> {
            seen += 1;
            cancel.cancel();
            Ok(())
        };
        let err = pump(&mut stream, Some(12), &mut sink, &cancel)
            .await
            .unwrap_err();
        assert!(err.is_cancelled());
        assert!(stream.cancelled);
        assert_eq!(seen, 1);
    }

    #[tokio::test]
    async fn stream_sink_failure_cancels_on_the_camera() {
        let mut stream = FakeStream::of(vec![Ok(bytes(4)), Ok(bytes(4))]);
        let mut sink = |_: &[u8]| -> CoreResult<()> {
            Err(CoreError::io(
                "Couldn't write the file",
                std::io::Error::other("disk full"),
            ))
        };
        let err = pump(&mut stream, None, &mut sink, &CancelToken::new())
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Io);
        assert!(stream.cancelled);
    }

    #[tokio::test]
    async fn stream_errors_and_size_checks() {
        let mut failing = FakeStream::of(vec![
            Ok(bytes(4)),
            Err(CoreError::new(
                ErrorKind::Disconnected,
                "The camera was disconnected.",
            )),
        ]);
        let mut sink = |_: &[u8]| -> CoreResult<()> { Ok(()) };
        let err = pump(&mut failing, Some(8), &mut sink, &CancelToken::new())
            .await
            .unwrap_err();
        assert!(err.is_disconnect());
        // The device already ended the transfer; there is nothing to cancel.
        assert!(!failing.cancelled);

        let mut short = FakeStream::of(vec![Ok(bytes(4))]);
        let err = pump(&mut short, Some(8), &mut sink, &CancelToken::new())
            .await
            .unwrap_err();
        assert_eq!(err.detail.as_deref(), Some("received 4 of 8 bytes"));

        let mut long = FakeStream::of(vec![Ok(bytes(9))]);
        let err = pump(&mut long, Some(8), &mut sink, &CancelToken::new())
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Protocol);

        let mut unknown = FakeStream::of(vec![Ok(bytes(9))]);
        assert_eq!(
            pump(&mut unknown, None, &mut sink, &CancelToken::new())
                .await
                .unwrap(),
            9
        );
    }

    #[test]
    fn size_hints() {
        assert_eq!(known_size(0), None);
        assert_eq!(known_size(u64::from(u32::MAX)), None);
        assert_eq!(known_size(12), Some(12));
        assert_eq!(known_size(5 << 30), Some(5 << 30));
    }

    #[test]
    fn plans() {
        assert_eq!(plan(12_000_000, true, false), Plan::Windows);
        assert_eq!(plan(0, true, false), Plan::Windows);
        // A saturated or 64-bit size can't be walked with 32-bit offsets.
        assert_eq!(plan(u64::from(u32::MAX), true, false), Plan::Stream);
        assert_eq!(plan(5 << 30, true, false), Plan::Stream);
        assert_eq!(plan(5 << 30, true, true), Plan::Windows);
        assert_eq!(plan(5 << 30, false, true), Plan::Windows);
        assert_eq!(plan(12, false, false), Plan::Stream);
    }

    #[test]
    fn partial_operations() {
        assert_eq!(partial_op(0, true, false), Some(PartialOp::Read32));
        assert_eq!(
            partial_op(u64::from(u32::MAX), true, true),
            Some(PartialOp::Read32)
        );
        assert_eq!(partial_op(1 << 32, true, true), Some(PartialOp::Read64));
        assert_eq!(partial_op(1 << 32, true, false), None);
        assert_eq!(partial_op(0, false, true), Some(PartialOp::Read64));
        assert_eq!(partial_op(0, false, false), None);
    }
}
