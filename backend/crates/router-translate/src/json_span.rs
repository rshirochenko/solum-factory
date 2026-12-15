//! Minimal JSON span helpers for single-pass request-body splicing.
//!
//! Locates values by byte offset in the original document so surrounding
//! bytes can be preserved (mirrors tidwall/gjson Index + Raw usage).

/// A JSON value borrowed from the source document.
#[derive(Clone, Copy, Debug)]
pub(crate) struct JsonSpan<'a> {
    /// Full source document.
    pub body: &'a [u8],
    /// Byte offset of this value's raw JSON in `body`.
    pub index: usize,
    /// Raw JSON bytes for this value (including quotes for strings).
    pub raw: &'a [u8],
}

impl<'a> JsonSpan<'a> {
    pub(crate) fn kind(self) -> SpanKind {
        match self.raw.first().copied() {
            Some(b'"') => SpanKind::String,
            Some(b'{') => SpanKind::Object,
            Some(b'[') => SpanKind::Array,
            Some(b't') | Some(b'f') => SpanKind::Bool,
            Some(b'n') => SpanKind::Null,
            Some(b'-') | Some(b'0'..=b'9') => SpanKind::Number,
            _ => SpanKind::Unknown,
        }
    }

    /// Decoded JSON string contents (only valid when `kind() == String`).
    pub(crate) fn string_value(self) -> Option<String> {
        if self.kind() != SpanKind::String {
            return None;
        }
        decode_json_string(self.raw)
    }

    pub(crate) fn is_array(self) -> bool {
        self.kind() == SpanKind::Array
    }

    /// First object field with the given name (duplicate keys: first wins).
    pub(crate) fn first_object_field(self, name: &str) -> Option<JsonSpan<'a>> {
        if self.kind() != SpanKind::Object {
            return None;
        }
        let mut found = None;
        let _ = each_object_field(self, |key, value| {
            if key == name {
                found = Some(value);
                false
            } else {
                true
            }
        });
        found
    }

    /// Iterate array elements; callback returns whether to continue.
    pub(crate) fn each_array_elem(self, mut f: impl FnMut(JsonSpan<'a>) -> bool) {
        if !self.is_array() {
            return;
        }
        let inner = &self.raw[1..self.raw.len().saturating_sub(1)];
        let base = self.index + 1;
        let mut i = 0;
        while i < inner.len() {
            i = skip_ws(inner, i);
            if i >= inner.len() || inner[i] == b']' {
                break;
            }
            let (val, next) = match read_value(inner, i) {
                Some(v) => v,
                None => break,
            };
            let span = JsonSpan {
                body: self.body,
                index: base + i,
                raw: val,
            };
            if !f(span) {
                break;
            }
            i = skip_ws(inner, next);
            if i < inner.len() && inner[i] == b',' {
                i += 1;
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpanKind {
    String,
    Object,
    Array,
    Number,
    Bool,
    Null,
    Unknown,
}

/// Locate a top-level object field value by name.
pub(crate) fn top_level_field<'a>(body: &'a [u8], name: &str) -> Option<JsonSpan<'a>> {
    let root = read_root(body)?;
    root.first_object_field(name)
}

fn read_root(body: &[u8]) -> Option<JsonSpan<'_>> {
    let i = skip_ws(body, 0);
    let (raw, _) = read_value(body, i)?;
    Some(JsonSpan {
        body,
        index: i,
        raw,
    })
}

fn each_object_field<'a>(
    obj: JsonSpan<'a>,
    mut f: impl FnMut(String, JsonSpan<'a>) -> bool,
) -> bool {
    if obj.kind() != SpanKind::Object || obj.raw.len() < 2 {
        return true;
    }
    let inner = &obj.raw[1..obj.raw.len() - 1];
    let base = obj.index + 1;
    let mut i = 0;
    while i < inner.len() {
        i = skip_ws(inner, i);
        if i >= inner.len() || inner[i] == b'}' {
            break;
        }
        if inner[i] != b'"' {
            return false;
        }
        let (key_raw, after_key) = match read_string(inner, i) {
            Some(v) => v,
            None => return false,
        };
        let key = match decode_json_string(key_raw) {
            Some(k) => k,
            None => return false,
        };
        i = skip_ws(inner, after_key);
        if i >= inner.len() || inner[i] != b':' {
            return false;
        }
        i = skip_ws(inner, i + 1);
        let (val_raw, after_val) = match read_value(inner, i) {
            Some(v) => v,
            None => return false,
        };
        let value = JsonSpan {
            body: obj.body,
            index: base + i,
            raw: val_raw,
        };
        if !f(key, value) {
            return true;
        }
        i = skip_ws(inner, after_val);
        if i < inner.len() && inner[i] == b',' {
            i += 1;
        }
    }
    true
}

fn skip_ws(buf: &[u8], mut i: usize) -> usize {
    while i < buf.len() && buf[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn read_value(buf: &[u8], i: usize) -> Option<(&[u8], usize)> {
    if i >= buf.len() {
        return None;
    }
    match buf[i] {
        b'"' => read_string(buf, i),
        b'{' => read_bracketed(buf, i, b'{', b'}'),
        b'[' => read_bracketed(buf, i, b'[', b']'),
        b't' => read_literal(buf, i, b"true"),
        b'f' => read_literal(buf, i, b"false"),
        b'n' => read_literal(buf, i, b"null"),
        b'-' | b'0'..=b'9' => read_number(buf, i),
        _ => None,
    }
}

fn read_literal<'a>(buf: &'a [u8], i: usize, lit: &[u8]) -> Option<(&'a [u8], usize)> {
    if buf[i..].starts_with(lit) {
        Some((&buf[i..i + lit.len()], i + lit.len()))
    } else {
        None
    }
}

fn read_number(buf: &[u8], i: usize) -> Option<(&[u8], usize)> {
    let mut j = i;
    if j < buf.len() && buf[j] == b'-' {
        j += 1;
    }
    while j < buf.len()
        && (buf[j].is_ascii_digit() || matches!(buf[j], b'+' | b'-' | b'.' | b'e' | b'E'))
    {
        j += 1;
    }
    if j == i {
        return None;
    }
    Some((&buf[i..j], j))
}

fn read_string(buf: &[u8], i: usize) -> Option<(&[u8], usize)> {
    if i >= buf.len() || buf[i] != b'"' {
        return None;
    }
    let mut j = i + 1;
    while j < buf.len() {
        match buf[j] {
            b'\\' => {
                j += 2;
                if j > buf.len() {
                    return None;
                }
            }
            b'"' => return Some((&buf[i..j + 1], j + 1)),
            _ => j += 1,
        }
    }
    None
}

fn read_bracketed(buf: &[u8], i: usize, open: u8, close: u8) -> Option<(&[u8], usize)> {
    if i >= buf.len() || buf[i] != open {
        return None;
    }
    let mut depth = 0usize;
    let mut j = i;
    let mut in_string = false;
    let mut escape = false;
    while j < buf.len() {
        let b = buf[j];
        if in_string {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_string = false;
            }
            j += 1;
            continue;
        }
        match b {
            b'"' => in_string = true,
            b if b == open => depth += 1,
            b if b == close => {
                depth -= 1;
                if depth == 0 {
                    return Some((&buf[i..j + 1], j + 1));
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

fn decode_utf8_char(bytes: &[u8]) -> (char, usize) {
    if bytes.is_empty() {
        return ('\u{FFFD}', 0);
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => {
            let mut chars = s.chars();
            match chars.next() {
                Some(ch) => (ch, ch.len_utf8()),
                None => ('\u{FFFD}', 1),
            }
        }
        Err(e) => {
            let valid = e.valid_up_to();
            if valid > 0 {
                match std::str::from_utf8(&bytes[..valid]) {
                    Ok(s) => match s.chars().next() {
                        Some(ch) => (ch, ch.len_utf8()),
                        None => ('\u{FFFD}', 1),
                    },
                    Err(_) => ('\u{FFFD}', 1),
                }
            } else {
                ('\u{FFFD}', e.error_len().unwrap_or(1).max(1))
            }
        }
    }
}

fn decode_json_string(raw: &[u8]) -> Option<String> {
    if raw.len() < 2 || raw[0] != b'"' || raw[raw.len() - 1] != b'"' {
        return None;
    }
    let mut out = String::with_capacity(raw.len() - 2);
    let mut i = 1;
    let end = raw.len() - 1;
    while i < end {
        let b = raw[i];
        if b != b'\\' {
            // Copy the next UTF-8 scalar (or replacement) before any escape.
            let rest = &raw[i..end];
            let (ch, len) = decode_utf8_char(rest);
            out.push(ch);
            i += len;
            continue;
        }
        i += 1;
        if i >= end {
            return None;
        }
        match raw[i] {
            b'"' | b'\\' | b'/' => {
                out.push(raw[i] as char);
                i += 1;
            }
            b'b' => {
                out.push('\u{0008}');
                i += 1;
            }
            b'f' => {
                out.push('\u{000C}');
                i += 1;
            }
            b'n' => {
                out.push('\n');
                i += 1;
            }
            b'r' => {
                out.push('\r');
                i += 1;
            }
            b't' => {
                out.push('\t');
                i += 1;
            }
            b'u' => {
                if i + 4 >= end {
                    return None;
                }
                let hex = std::str::from_utf8(&raw[i + 1..i + 5]).ok()?;
                let code = u16::from_str_radix(hex, 16).ok()?;
                i += 5;
                // Handle surrogate pairs.
                if (0xD800..=0xDBFF).contains(&code) {
                    if i + 5 < end && raw[i] == b'\\' && raw[i + 1] == b'u' {
                        let hex2 = std::str::from_utf8(&raw[i + 2..i + 6]).ok()?;
                        let low = u16::from_str_radix(hex2, 16).ok()?;
                        if (0xDC00..=0xDFFF).contains(&low) {
                            let cp = 0x10000
                                + (((code as u32) - 0xD800) << 10)
                                + ((low as u32) - 0xDC00);
                            if let Some(ch) = char::from_u32(cp) {
                                out.push(ch);
                            } else {
                                out.push('\u{FFFD}');
                            }
                            i += 6;
                            continue;
                        }
                    }
                    out.push('\u{FFFD}');
                } else if let Some(ch) = char::from_u32(u32::from(code)) {
                    out.push(ch);
                } else {
                    out.push('\u{FFFD}');
                }
            }
            _ => return None,
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn top_level_messages_array_offsets() {
        let body = br#"{"model":"m","messages":[{"role":"user","content":"hi"}]}"#;
        let messages = top_level_field(body, "messages").expect("messages");
        assert!(messages.is_array());
        let mut n = 0;
        messages.each_array_elem(|elem| {
            n += 1;
            let content = elem.first_object_field("content").expect("content");
            assert_eq!(content.kind(), SpanKind::String);
            assert_eq!(content.string_value().as_deref(), Some("hi"));
            assert_eq!(
                &body[content.index..content.index + content.raw.len()],
                br#""hi""#
            );
            true
        });
        assert_eq!(n, 1);
    }

    #[test]
    fn decodes_unicode_escapes() {
        let raw = br#""\u005fWeave""#;
        assert_eq!(decode_json_string(raw).as_deref(), Some("_Weave"));
    }
}
