//! Jupyter legacy WebSocket binary frame encoding and decoding.

use std::ops::Range;

/// Decode a Jupyter v1 binary WebSocket frame into byte ranges for the JSON message body and any trailing binary buffers.
pub fn decode_ws_frame(frame: &[u8]) -> Result<(Range<usize>, Vec<Range<usize>>), &'static str> {
    let n = u32::from_be_bytes(*frame.first_chunk().ok_or("binary frame too short")?) as usize;
    let hdr_len = (n > 0).then(|| n.checked_add(1)?.checked_mul(4)).flatten().ok_or("invalid binary frame header")?;
    let hdr = frame.get(4..hdr_len).ok_or("binary frame truncated")?;
    let offs: Vec<usize> = hdr.as_chunks().0.iter().map(|&c| u32::from_be_bytes(c) as usize).chain([frame.len()]).collect();
    if offs[0] < hdr_len || offs.windows(2).any(|w| w[0] > w[1]) { return Err("invalid binary frame offsets"); }
    Ok((offs[0]..offs[1], offs[1..].windows(2).map(|w| w[0]..w[1]).collect()))
}

/// Encode a JSON message body and trailing binary buffers into a Jupyter v1 binary WebSocket frame.
pub fn encode_ws_frame(body: &[u8], buffers: &[&[u8]]) -> Vec<u8> {
    let parts = || std::iter::once(body).chain(buffers.iter().copied());
    let n = u32::try_from(buffers.len()).ok().and_then(|k| k.checked_add(1)).expect("binary frame exceeds 4 GiB");
    let mut off = n.checked_add(1).and_then(|c| c.checked_mul(4)).expect("binary frame exceeds 4 GiB");
    let total = parts().try_fold(off, |acc, p| u32::try_from(p.len()).ok()?.checked_add(acc)).expect("binary frame exceeds 4 GiB");
    let mut out = Vec::with_capacity(usize::try_from(total).expect("binary frame exceeds addressable memory"));
    out.extend(n.to_be_bytes());
    for p in parts() {
        out.extend(off.to_be_bytes());
        off += p.len() as u32;
    }
    for p in parts() { out.extend_from_slice(p); }
    out
}
