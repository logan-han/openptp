//! Data phases whose length the camera decides: partial reads, thumbnails and object
//! listings, received through `mtp-rs`'s streaming receive and collected.
//!
//! Device note (any USB camera, from `mtp-rs` 0.37): the buffered `execute_with_receive`,
//! behind `get_partial_object`, `get_partial_object_64`, `get_thumb` and
//! `get_object_handles`, reads the bulk pipe 64 KiB at a time and fails with "Empty response"
//! on any empty read. When a data phase is an exact multiple of 64 KiB (the 12-byte header
//! included, or the payload alone on a camera that sends the header in a transfer of its
//! own), the camera ends it with a zero-length packet that arrives as a read of its own, so
//! that transaction fails every time: the last window of a file whose size is 65,524 bytes
//! past a multiple of 64 KiB, the head of a file of exactly 65,524 bytes, a listing of
//! exactly 16,380 handles. The streaming receive expects that packet after any container
//! (`ReceiveStream`'s `expect_zero_length_packet`), so the same operations go through it.

use std::sync::Arc;

use mtp_rs::ptp::{OperationCode, PtpError, PtpSession};

/// Run `operation` and collect its whole data phase. The camera's response must be OK.
pub(crate) async fn receive(
    session: &Arc<PtpSession>,
    operation: OperationCode,
    params: &[u32],
) -> Result<Vec<u8>, PtpError> {
    let mut stream = session
        .execute_with_receive_stream(operation, params)
        .await?;
    let mut data = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        data.extend_from_slice(&chunk?);
    }
    Ok(data)
}

/// A PTP array of u32 (a count, then the values), such as GetObjectHandles' dataset.
pub(crate) fn u32_array(data: &[u8]) -> Result<Vec<u32>, PtpError> {
    let word = |at: usize| -> Option<u32> {
        let bytes = data.get(at..at.checked_add(4)?)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    };
    let count = word(0).ok_or_else(|| {
        PtpError::invalid_data(format!("a {}-byte array has no element count", data.len()))
    })?;
    let count = usize::try_from(count).unwrap_or(usize::MAX);
    if data.len().saturating_sub(4) / 4 < count {
        return Err(PtpError::invalid_data(format!(
            "an array of {count} elements in {} bytes",
            data.len()
        )));
    }
    Ok((0..count).filter_map(|i| word(4 + i * 4)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn u32_arrays() {
        let mut data = 3u32.to_le_bytes().to_vec();
        for value in [7u32, 0x0200_0001, u32::MAX] {
            data.extend(value.to_le_bytes());
        }
        assert_eq!(u32_array(&data).unwrap(), vec![7, 0x0200_0001, u32::MAX]);
        assert_eq!(u32_array(&0u32.to_le_bytes()).unwrap(), Vec::<u32>::new());
        // Trailing bytes after the elements are ignored.
        data.push(0);
        assert_eq!(u32_array(&data).unwrap().len(), 3);
        assert!(u32_array(&data[..10]).is_err());
        assert!(u32_array(&[1, 0]).is_err());
        assert!(u32_array(&u32::MAX.to_le_bytes()).is_err());
    }
}
