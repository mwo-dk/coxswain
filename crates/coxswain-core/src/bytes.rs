//! Numbers read out of a file's bytes, little-endian, as archive and document headers store
//! them. Every read goes through `part`, so a short or crafted file never reads past its end:
//! what is not there is `None`.

/// `n` bytes of `b` from `at`, if it has them.
pub(crate) fn part(b: &[u8], at: usize, n: usize) -> Option<&[u8]> {
    b.get(at..at.checked_add(n)?)
}

pub(crate) fn le16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(part(b, at, 2)?.try_into().ok()?))
}

pub(crate) fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(part(b, at, 4)?.try_into().ok()?))
}

pub(crate) fn le64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(part(b, at, 8)?.try_into().ok()?))
}
