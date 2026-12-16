use super::*;

/// Bound: three concrete SSE field shapes (no / one / two leading spaces).
/// Symbolic choice among them — proves only one U+0020 is stripped
/// (`trim_start` would collapse two spaces). Unwind 8 for `strip_prefix`.
#[kani::proof]
#[kani::unwind(8)]
fn sse_field_value_strips_at_most_one_space() {
    let kind: u8 = kani::any();
    kani::assume(kind < 3);
    let (value, expected) = match kind {
        0 => ("hello", "hello"),
        1 => (" hello", "hello"),
        _ => ("  hello", " hello"),
    };
    assert_eq!(sse_field_value(value), expected);
}
