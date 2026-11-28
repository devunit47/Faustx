/// Returns the metadata and image bytes of each entry in the embedded icon.
pub fn images(ico: &[u8]) -> impl Iterator<Item = (&[u8; 12], &[u8])> {
    let count = ico
        .get(4..6)
        .and_then(|bytes| bytes.try_into().ok())
        .map_or(0, u16::from_le_bytes);
    ico.get(6..)
        .unwrap_or_default()
        .as_chunks::<16>()
        .0
        .iter()
        .take(usize::from(count))
        .filter_map(|entry| {
            let bytes = u32::from_le_bytes(entry[8..12].try_into().ok()?);
            let offset = u32::from_le_bytes(entry[12..16].try_into().ok()?);
            let end = offset.checked_add(bytes)?;
            Some((
                entry[..12].try_into().ok()?,
                ico.get(usize::try_from(offset).ok()?..usize::try_from(end).ok()?)?,
            ))
        })
}
