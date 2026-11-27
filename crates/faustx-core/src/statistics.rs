pub(crate) fn median(sorted: &[f64]) -> Option<f64> {
    let middle = sorted.len() / 2;
    let upper = *sorted.get(middle)?;
    if sorted.len().is_multiple_of(2) {
        Some(upper.midpoint(sorted[middle - 1]))
    } else {
        Some(upper)
    }
}
