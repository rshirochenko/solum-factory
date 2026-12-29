//! Fit inline Anthropic screenshots to request limits (upstream `anthropic_images.go`).
//!
//! Anthropic rejects requests whose longest image side exceeds 8000px (3000px
//! when more than 20 images are present) and caps encoded image payloads.
//! Only `anthropic` and `anthropic_gateway` providers are rewritten.

use std::collections::HashMap;
use std::io::Cursor;

use base64::Engine;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::imageops::{self, FilterType};
use image::{DynamicImage, ExtendedColorType, ImageEncoder, ImageFormat, ImageReader, RgbaImage};

use crate::anthropic::AnthropicMessagesRequest;
use crate::json_span::{top_level_field, JsonSpan};

/// Upstream `requestcontext.MaxRequestBodyBytes`.
pub const MAX_REQUEST_BODY_BYTES: usize = 32 * 1024 * 1024;

const MAX_IMAGES: usize = 600;
const MAX_PIXELS: u64 = 40_000_000;
const REMAINING_PIXELS: i64 = 180_000_000;
const MAX_ENCODED_BYTES: i64 = 10_000_000;
const SOURCE_OVERHEAD: i64 =
    br#"{"type":"base64","media_type":"image/jpeg","data":""}"#.len() as i64;

/// Build an Anthropic image content block from a URL or data URL.
pub fn build_anthropic_image_block(url: &str) -> String {
    if let Some((mime, data)) = parse_data_url(url) {
        format!(
            r#"{{"type":"image","source":{{"type":"base64","media_type":"{mime}","data":"{data}"}}}}"#
        )
    } else {
        format!(r#"{{"type":"image","source":{{"type":"url","url":"{url}"}}}}"#)
    }
}

/// Resize / re-encode inline Anthropic images so the body meets request limits.
pub fn fit_anthropic_images(body: &[u8]) -> Vec<u8> {
    if body.len() > MAX_REQUEST_BODY_BYTES || !contains_bytes(body, br#""image""#) {
        return body.to_vec();
    }
    let mut sources = Vec::new();
    for_each_anthropic_image(body, |block| {
        if sources.len() <= MAX_IMAGES {
            if let Some(source) = block.first_object_field("source") {
                sources.push(OwnedSource::from_span(source));
            }
        }
    });
    if sources.len() > MAX_IMAGES {
        return body.to_vec();
    }
    let limit = if sources.len() > 20 { 3000 } else { 8000 };

    let mut groups: HashMap<String, AnthropicImageGroup> = HashMap::new();
    let mut ordered: Vec<String> = Vec::new();
    for source in &sources {
        if source.ty.as_deref() != Some("base64") {
            continue;
        }
        let data = source.data.clone().unwrap_or_default();
        groups.entry(data.clone()).or_insert_with(|| {
            ordered.push(data.clone());
            AnthropicImageGroup {
                count: 0,
                original_bytes: 0,
                replacement: None,
                preferred: None,
            }
        });
        if let Some(group) = groups.get_mut(&data) {
            group.count += 1;
            group.original_bytes += source.raw_len;
        }
    }

    let size = plan_anthropic_images(&mut groups, &ordered, limit, body.len());
    let mut out: Option<Vec<u8>> = None;
    let mut offset = 0usize;
    for source in &sources {
        if source.ty.as_deref() != Some("base64") {
            continue;
        }
        let data = source.data.clone().unwrap_or_default();
        let Some(replacement) = groups.get(&data).and_then(|g| g.replacement.as_ref()) else {
            continue;
        };
        if source.index < offset || source.index + source.raw_len > body.len() {
            return body.to_vec();
        }
        let buf = out.get_or_insert_with(|| Vec::with_capacity(size));
        buf.extend_from_slice(&body[offset..source.index]);
        buf.extend_from_slice(replacement);
        offset = source.index + source.raw_len;
    }
    match out {
        Some(mut buf) if offset > 0 => {
            buf.extend_from_slice(&body[offset..]);
            buf
        }
        _ => body.to_vec(),
    }
}

/// Fit images only when `provider` is Anthropic or the Anthropic gateway.
pub fn fit_anthropic_images_for_provider(body: &[u8], provider: &str) -> Vec<u8> {
    if is_anthropic_image_provider(provider) {
        fit_anthropic_images(body)
    } else {
        body.to_vec()
    }
}

/// Serialize `req`, fit images for `provider`, then deserialize back.
pub fn fit_anthropic_request_images(req: &mut AnthropicMessagesRequest, provider: &str) {
    if !is_anthropic_image_provider(provider) {
        return;
    }
    let Ok(bytes) = serde_json::to_vec(req) else {
        return;
    };
    let fitted = fit_anthropic_images(&bytes);
    if fitted == bytes {
        return;
    }
    if let Ok(next) = serde_json::from_slice::<AnthropicMessagesRequest>(&fitted) {
        *req = next;
    }
}

fn is_anthropic_image_provider(provider: &str) -> bool {
    provider == "anthropic" || provider == "anthropic_gateway"
}

#[derive(Clone)]
struct OwnedSource {
    index: usize,
    raw_len: usize,
    ty: Option<String>,
    data: Option<String>,
}

impl OwnedSource {
    fn from_span(source: JsonSpan<'_>) -> Self {
        Self {
            index: source.index,
            raw_len: source.raw.len(),
            ty: source
                .first_object_field("type")
                .and_then(JsonSpan::string_value),
            data: source
                .first_object_field("data")
                .and_then(JsonSpan::string_value),
        }
    }
}

struct AnthropicImageGroup {
    count: usize,
    original_bytes: usize,
    replacement: Option<Vec<u8>>,
    preferred: Option<Vec<u8>>,
}

fn plan_anthropic_images(
    groups: &mut HashMap<String, AnthropicImageGroup>,
    ordered: &[String],
    limit: u32,
    mut body_bytes: usize,
) -> usize {
    let mut remaining_pixels = REMAINING_PIXELS;
    let mut preferred_bytes = MAX_REQUEST_BODY_BYTES as i64;
    for key in ordered {
        let Some((dst, format)) = resize_anthropic_image(key, limit, &mut remaining_pixels) else {
            continue;
        };
        let Some(group) = groups.get_mut(key) else {
            continue;
        };
        let budget = ((MAX_REQUEST_BODY_BYTES as i64) - (body_bytes as i64)
            + (group.original_bytes as i64))
            / (group.count as i64).max(1);
        group.encode(&dst, &format, budget, preferred_bytes);
        if let Some(preferred) = group.preferred.as_ref() {
            preferred_bytes -= preferred.len() as i64;
        }
        if let Some(replacement) = group.replacement.as_ref() {
            body_bytes = body_bytes
                .saturating_add(replacement.len().saturating_mul(group.count))
                .saturating_sub(group.original_bytes);
        }
    }
    for key in ordered {
        let Some(group) = groups.get_mut(key) else {
            continue;
        };
        let Some(preferred_len) = group.preferred.as_ref().map(Vec::len) else {
            continue;
        };
        let current = group
            .replacement
            .as_ref()
            .map(|r| r.len() * group.count)
            .unwrap_or(group.original_bytes);
        let next = body_bytes as i64 - current as i64 + (preferred_len * group.count) as i64;
        if next <= MAX_REQUEST_BODY_BYTES as i64 && next >= 0 {
            group.replacement = group.preferred.take();
            body_bytes = next as usize;
        }
    }
    body_bytes
}

impl AnthropicImageGroup {
    fn encode(&mut self, dst: &RgbaImage, format: &str, budget: i64, preferred_bytes: i64) {
        if format != "jpeg" {
            if let Some(png) = encode_png(dst) {
                if (encoded_base64_len(png.len()) as i64) <= MAX_ENCODED_BYTES {
                    self.preferred = Some(anthropic_base64_source(&png, "image/png"));
                }
            }
        }
        if self.preferred.is_none() {
            self.preferred = fit_anthropic_jpeg(dst, MAX_ENCODED_BYTES);
        }
        if let Some(preferred) = self.preferred.as_ref() {
            if (preferred.len() as i64) <= budget {
                self.replacement = self.preferred.take();
                return;
            }
            if (preferred.len() * self.count) as i64 > preferred_bytes {
                self.preferred = None;
            }
        }
        self.replacement = fit_anthropic_jpeg(dst, budget - SOURCE_OVERHEAD);
    }
}

fn anthropic_base64_source(resized: &[u8], media_type: &str) -> Vec<u8> {
    let mut out = format!(r#"{{"type":"base64","media_type":"{media_type}","data":""#).into_bytes();
    out.extend_from_slice(
        base64::engine::general_purpose::STANDARD
            .encode(resized)
            .as_bytes(),
    );
    out.extend_from_slice(br#""}"#);
    out
}

struct DecodedFrame {
    pixels: RgbaImage,
    origin_x: u32,
    origin_y: u32,
}

fn resize_anthropic_image(
    data: &str,
    limit: u32,
    remaining_pixels: &mut i64,
) -> Option<(RgbaImage, String)> {
    let bytes = decode_base64(data)?;
    let (cfg_w, cfg_h, format) = decode_config(&bytes)?;
    let longest = cfg_w.max(cfg_h);
    if longest <= limit || cfg_h == 0 || cfg_w == 0 {
        return None;
    }
    let pixel_cap = MAX_PIXELS.min((*remaining_pixels).max(0) as u64);
    if u64::from(cfg_w) > pixel_cap / u64::from(cfg_h) {
        return None;
    }
    *remaining_pixels -= i64::from(cfg_w) * i64::from(cfg_h);
    let frame = decode_frame(&bytes, format)?;
    let scale = |side: u32| -> u32 { 1.max((side * limit + longest / 2) / longest) };
    let mut dst = RgbaImage::from_pixel(scale(cfg_w), scale(cfg_h), image::Rgba([0, 0, 0, 0]));
    let frame_w = frame.pixels.width();
    let frame_h = frame.pixels.height();
    // Upstream: origin = frame.Min * limit / longest (integer division).
    let origin_x = frame.origin_x * limit / longest;
    let origin_y = frame.origin_y * limit / longest;
    let resized = imageops::resize(
        &frame.pixels,
        scale(frame_w),
        scale(frame_h),
        FilterType::Triangle,
    );
    imageops::replace(&mut dst, &resized, i64::from(origin_x), i64::from(origin_y));
    Some((dst, format_name(format).to_string()))
}

fn fit_anthropic_jpeg(dst: &RgbaImage, max_encoded_bytes: i64) -> Option<Vec<u8>> {
    let mut current = dst.clone();
    for quality in [90u8, 75, 55] {
        if let Some(jpeg) = encode_jpeg(&current, quality) {
            if (encoded_base64_len(jpeg.len()) as i64) <= max_encoded_bytes {
                return Some(anthropic_base64_source(&jpeg, "image/jpeg"));
            }
        }
    }
    while current.width() > 1 || current.height() > 1 {
        let next_w = 1.max(current.width() / 2);
        let next_h = 1.max(current.height() / 2);
        current = imageops::resize(&current, next_w, next_h, FilterType::Triangle);
        if let Some(jpeg) = encode_jpeg(&current, 75) {
            if (encoded_base64_len(jpeg.len()) as i64) <= max_encoded_bytes {
                return Some(anthropic_base64_source(&jpeg, "image/jpeg"));
            }
        }
    }
    None
}

fn decode_config(bytes: &[u8]) -> Option<(u32, u32, ImageFormat)> {
    // GIF DecodeConfig only needs the logical-screen header. Truncated frames
    // still charge the pixel budget (upstream TestAnthropicImageDecodeBudget).
    if bytes.len() >= 10 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        let w = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]));
        let h = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]));
        return Some((w, h, ImageFormat::Gif));
    }
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let format = reader.format()?;
    let (w, h) = reader.into_dimensions().ok()?;
    Some((w, h, format))
}

fn decode_frame(bytes: &[u8], format: ImageFormat) -> Option<DecodedFrame> {
    let img = image::load_from_memory_with_format(bytes, format).ok()?;
    let pixels = img.to_rgba8();
    if format == ImageFormat::Gif {
        if let Some(extracted) = extract_gif_frame_from_canvas(&pixels) {
            return Some(extracted);
        }
    }
    Some(DecodedFrame {
        pixels,
        origin_x: 0,
        origin_y: 0,
    })
}

/// Recover GIF frame placement from a composited canvas.
///
/// Go's `gif.Decode` returns the first frame with `Bounds().Min` at the frame
/// offset. The `image` crate composites onto the logical screen, so we crop
/// the opaque region and treat its origin as the frame offset.
fn extract_gif_frame_from_canvas(canvas: &RgbaImage) -> Option<DecodedFrame> {
    let (w, h) = canvas.dimensions();
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut any = false;
    for y in 0..h {
        for x in 0..w {
            if canvas.get_pixel(x, y).0[3] != 0 {
                any = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    if !any {
        return None;
    }
    let fw = max_x - min_x + 1;
    let fh = max_y - min_y + 1;
    if min_x == 0 && min_y == 0 && fw == w && fh == h {
        return Some(DecodedFrame {
            pixels: canvas.clone(),
            origin_x: 0,
            origin_y: 0,
        });
    }
    Some(DecodedFrame {
        pixels: imageops::crop_imm(canvas, min_x, min_y, fw, fh).to_image(),
        origin_x: min_x,
        origin_y: min_y,
    })
}

fn encode_png(img: &RgbaImage) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    PngEncoder::new(&mut buf)
        .write_image(
            img.as_raw(),
            img.width(),
            img.height(),
            ExtendedColorType::Rgba8,
        )
        .ok()?;
    Some(buf)
}

fn encode_jpeg(img: &RgbaImage, quality: u8) -> Option<Vec<u8>> {
    let rgb = DynamicImage::ImageRgba8(img.clone()).to_rgb8();
    let mut buf = Vec::new();
    JpegEncoder::new_with_quality(&mut buf, quality)
        .encode(
            rgb.as_raw(),
            rgb.width(),
            rgb.height(),
            ExtendedColorType::Rgb8,
        )
        .ok()?;
    Some(buf)
}

fn encoded_base64_len(n: usize) -> usize {
    n.div_ceil(3) * 4
}

fn decode_base64(data: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::STANDARD.decode(data).ok()
}

fn format_name(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Jpeg => "jpeg",
        ImageFormat::Png => "png",
        ImageFormat::Gif => "gif",
        ImageFormat::WebP => "webp",
        _ => "unknown",
    }
}

fn parse_data_url(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("data:")?;
    let (mime, data) = rest.split_once(";base64,")?;
    if data.is_empty() {
        return None;
    }
    Some((mime, data))
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn may_contain_json_string(raw: &[u8], quoted: &[u8]) -> bool {
    if contains_bytes(raw, quoted) {
        return true;
    }
    let mut rest = raw;
    loop {
        let Some(pos) = rest.windows(4).position(|w| w == br"\u00") else {
            return false;
        };
        rest = &rest[pos + 4..];
        if rest.first().is_some_and(|b| (b'5'..=b'7').contains(b)) {
            return true;
        }
    }
}

fn for_each_anthropic_image(body: &[u8], mut visit: impl FnMut(JsonSpan<'_>)) {
    let Some(messages) = top_level_field(body, "messages") else {
        return;
    };
    if !messages.is_array() {
        return;
    }
    messages.each_array_elem(|msg| {
        if !may_contain_json_string(msg.raw, br#""image""#) {
            return true;
        }
        let Some(content) = msg.first_object_field("content") else {
            return true;
        };
        if !content.is_array() {
            return true;
        }
        content.each_array_elem(|block| {
            match block
                .first_object_field("type")
                .and_then(JsonSpan::string_value)
                .as_deref()
            {
                Some("image") => visit(block),
                Some("tool_result") => {
                    if let Some(inner) = block.first_object_field("content") {
                        if inner.is_array() {
                            inner.each_array_elem(|part| {
                                if part
                                    .first_object_field("type")
                                    .and_then(JsonSpan::string_value)
                                    .as_deref()
                                    == Some("image")
                                {
                                    visit(part);
                                }
                                true
                            });
                        }
                    }
                }
                _ => {}
            }
            true
        });
        true
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GrayImage, Luma, Rgba};

    fn screenshot_png(width: u32, height: u32) -> String {
        let img = GrayImage::from_pixel(width, height, Luma([0u8]));
        let mut buf = Vec::new();
        DynamicImage::ImageLuma8(img)
            .write_to(&mut Cursor::new(&mut buf), ImageFormat::Png)
            .expect("png");
        base64::engine::general_purpose::STANDARD.encode(buf)
    }

    fn anthropic_body(data: &str, media: &str) -> Vec<u8> {
        format!(
            r#"{{"model":"claude-opus-5-5","max_tokens":1024,"messages":[{{"role":"user","content":[{{"type":"image","source":{{"type":"base64","media_type":"{media}","data":"{data}"}}}}]}}]}}"#
        )
        .into_bytes()
    }

    fn source_data_at(body: &[u8]) -> String {
        let v: serde_json::Value = serde_json::from_slice(body).expect("json");
        v["messages"][0]["content"][0]["source"]["data"]
            .as_str()
            .unwrap_or("")
            .to_string()
    }

    #[test]
    fn anthropic_gif_frame_placement() {
        let gif = offset_white_gif();
        let data = base64::engine::general_purpose::STANDARD.encode(&gif);
        let body = anthropic_body(&data, "image/gif");
        let fitted = fit_anthropic_images_for_provider(&body, "anthropic");
        let resized_b64 = source_data_at(&fitted);
        let bytes = decode_base64(&resized_b64).expect("b64");
        let img = image::load_from_memory(&bytes).expect("png").to_rgba8();
        assert_eq!(img.dimensions(), (8000, 240));
        assert_eq!(*img.get_pixel(3240, 120), Rgba([255, 255, 255, 255]));
        assert_eq!(*img.get_pixel(100, 120), Rgba([0, 0, 0, 0]));
    }

    #[test]
    fn anthropic_image_decode_budget() {
        let header = b"GIF89a\x00\x0f\x70\x08\x00\x00\x00";
        let original = screenshot_png(3840, 2160);
        let cases = [
            ("twenty-one 4K images", 20usize, 1usize, false),
            ("duplicates charged once", 20, 2, false),
            ("distinct failures exhaust budget", 21, 1, true),
        ];
        for (name, distinct, copies, want_original) in cases {
            let mut blocks = String::new();
            for i in 0..distinct {
                let mut raw = header.to_vec();
                raw.push(i as u8);
                let data = base64::engine::general_purpose::STANDARD.encode(&raw);
                let block = format!(
                    r#"{{"type":"image","source":{{"type":"base64","media_type":"image/gif","data":"{data}"}}}},"#
                );
                blocks.push_str(&block.repeat(copies));
            }
            let body = format!(
                r#"{{"model":"claude-opus-5-5","max_tokens":1024,"messages":[{{"role":"user","content":[{blocks}{{"type":"image","source":{{"type":"base64","media_type":"image/png","data":"{original}"}}}}]}}]}}"#
            );
            let fitted = fit_anthropic_images(body.as_bytes());
            assert_eq!(
                contains_bytes(&fitted, original.as_bytes()),
                want_original,
                "{name}"
            );
        }
    }

    #[test]
    fn anthropic_image_count_budget() {
        let original = screenshot_png(3001, 1);
        let inline = format!(
            r#"{{"type":"image","source":{{"type":"base64","media_type":"image/png","data":"{original}"}}}}"#
        );
        let remote =
            r#"{"type":"image","source":{"type":"url","url":"https://example.org/shot.png"}},"#;
        let body = format!(
            r#"{{"model":"claude-opus-5-5","max_tokens":1024,"messages":[{{"role":"user","content":[{}{inline}]}}]}}"#,
            remote.repeat(600)
        );
        let fitted = fit_anthropic_images(body.as_bytes());
        assert!(contains_bytes(&fitted, original.as_bytes()));
    }

    #[test]
    fn anthropic_screenshot_history_limits() {
        let wide = screenshot_png(3600, 1200);
        let small = screenshot_png(24, 24);
        for count in [20usize, 21] {
            let mut user_parts = String::new();
            for _ in 0..count - 1 {
                user_parts.push_str(&format!(
                    r#"{{"type":"image","source":{{"type":"base64","media_type":"image/png","data":"{small}"}}}},"#
                ));
            }
            user_parts.push_str(r#"{"type":"text","text":"Compare"}"#);
            let body = format!(
                r#"{{"model":"claude-opus-5-5","max_tokens":1024,"messages":[{{"role":"user","content":[{{"type":"text","text":"Check the layout"}}]}},{{"role":"assistant","content":[{{"type":"tool_use","id":"call_1","name":"view_image","input":{{}}}}]}},{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"call_1","content":[{{"type":"image","source":{{"type":"base64","media_type":"image/png","data":"{wide}"}}}}]}}]}},{{"role":"user","content":[{user_parts}]}}]}}"#
            );
            let fitted = fit_anthropic_images(body.as_bytes());
            let image_count = fitted
                .windows(br#""type":"image""#.len())
                .filter(|w| *w == br#""type":"image""#)
                .count();
            assert_eq!(image_count, count, "count={count}");
            let small_count = fitted
                .windows(small.len())
                .filter(|w| *w == small.as_bytes())
                .count();
            assert_eq!(small_count, count - 1, "count={count}");
            if count == 20 {
                assert!(contains_bytes(&fitted, wide.as_bytes()));
                continue;
            }
            let v: serde_json::Value = serde_json::from_slice(&fitted).unwrap();
            let mut found = false;
            for msg in v["messages"].as_array().unwrap() {
                let Some(content) = msg["content"].as_array() else {
                    continue;
                };
                for part in content {
                    let data = part["source"]["data"].as_str().unwrap_or("");
                    let nested = part["content"][0]["source"]["data"].as_str().unwrap_or("");
                    for candidate in [data, nested] {
                        if !candidate.is_empty() && candidate != small {
                            let bytes = decode_base64(candidate).unwrap();
                            let img = image::load_from_memory(&bytes).unwrap();
                            assert_eq!(img.width(), 3000);
                            assert_eq!(img.height(), 1000);
                            found = true;
                        }
                    }
                }
            }
            assert!(found, "missing tool screenshot");
        }
    }

    #[test]
    fn anthropic_image_limits() {
        const REMOTE: &str =
            r#"{"type":"image","source":{"type":"url","url":"https://example.org/shot.png"}}"#;
        let cases = [
            ("normal boundary", 8000u32, 0usize, 8000u32),
            ("normal oversized", 8001, 0, 8000),
            ("many boundary", 3000, 19, 3000),
            ("many oversized", 3001, 19, 3000),
        ];
        for (name, height, remote_count, want_height) in cases {
            let original = screenshot_png(1, height);
            let block = format!(
                r#"{{"type":"image","source":{{"type":"base64","media_type":"image/png","data":"{original}"}}}}"#
            );
            let remotes = format!("{REMOTE},").repeat(remote_count);
            let body = format!(
                r#"{{"model":"claude-opus-5-5","max_tokens":1024,"messages":[{{"role":"user","content":"Check the page"}},{{"role":"assistant","content":[{{"type":"tool_use","name":"browser","id":"toolu_1","input":{{}}}}]}},{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"toolu_1","content":[{block}]}},{remotes}{block}]}}]}}"#
            );
            let fitted = fit_anthropic_images_for_provider(body.as_bytes(), "anthropic");
            let v: serde_json::Value = serde_json::from_slice(&fitted).expect(name);
            let content = v["messages"][2]["content"].as_array().expect(name);
            assert_eq!(content.len(), remote_count + 2, "{name}");
            for item in &content[1..content.len() - 1] {
                assert_eq!(
                    item["source"]["url"], "https://example.org/shot.png",
                    "{name}"
                );
            }
            let data = content[0]["content"][0]["source"]["data"]
                .as_str()
                .expect(name);
            let last = content[content.len() - 1]["source"]["data"]
                .as_str()
                .expect(name);
            assert_eq!(data, last, "{name}");
            if height == want_height {
                assert_eq!(data, original, "{name}");
            } else {
                let bytes = decode_base64(data).unwrap();
                let img = image::load_from_memory(&bytes).unwrap();
                assert_eq!(img.height(), want_height, "{name}");
                assert_eq!(img.width(), 1, "{name}");
                let other = fit_anthropic_images_for_provider(body.as_bytes(), "wafer_anthropic");
                let orig_count = other
                    .windows(original.len())
                    .filter(|w| *w == original.as_bytes())
                    .count();
                assert_eq!(orig_count, 2, "{name}");
            }
        }
    }

    #[test]
    fn fit_skips_non_anthropic_providers() {
        let original = screenshot_png(1, 8001);
        let body = anthropic_body(&original, "image/png");
        let fitted = fit_anthropic_images_for_provider(&body, "openai");
        assert_eq!(fitted, body);
        let gateway = fit_anthropic_images_for_provider(&body, "anthropic_gateway");
        assert_ne!(gateway, body);
    }

    fn noisy_image_block() -> String {
        let mut img = RgbaImage::new(8001, 100);
        let mut state = 1u32;
        for pixel in img.pixels_mut() {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            let v = if state & 1 == 0 { 0 } else { 255 };
            *pixel = Rgba([v, v, v, 255]);
        }
        let mut buf = Vec::new();
        DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut buf), ImageFormat::Png)
            .unwrap();
        build_anthropic_image_block(&format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(buf)
        ))
    }

    #[test]
    fn fit_anthropic_images_uses_later_savings() {
        let first = noisy_image_block();
        let gray = screenshot_png(8001, 1);
        let mut second = build_anthropic_image_block(&format!("data:image/png;base64,{gray}"));
        second.truncate(second.len() - 2);
        second.push_str(&" ".repeat(4_000_000));
        second.push_str("}}");
        let mut body =
            format!(r#"{{"messages":[{{"role":"user","content":[{first},{second}]}}]}}"#)
                .into_bytes();
        body.resize(MAX_REQUEST_BODY_BYTES, b' ');
        let fitted = fit_anthropic_images(&body);
        assert!(fitted.len() < body.len());
        let v: serde_json::Value = serde_json::from_slice(&fitted).unwrap();
        assert_eq!(
            v["messages"][0]["content"][0]["source"]["media_type"],
            "image/png"
        );
        let source_raw = serde_json::to_vec(&v["messages"][0]["content"][0]["source"]).unwrap();
        assert!(source_raw.len() > first.len());
    }

    #[test]
    fn fit_anthropic_images_shares_remaining_bytes_across_copies() {
        let block = noisy_image_block();
        let mut body = format!(r#"{{"messages":[{{"role":"user","content":[{block},{block}]}}]}}"#)
            .into_bytes();
        let pad = MAX_REQUEST_BODY_BYTES - body.len() - 100_000;
        body.resize(body.len() + pad, b' ');
        let fitted = fit_anthropic_images(&body);
        assert!(fitted.len() <= MAX_REQUEST_BODY_BYTES);
        let v: serde_json::Value = serde_json::from_slice(&fitted).unwrap();
        let content = v["messages"][0]["content"].as_array().unwrap();
        assert_eq!(content.len(), 2);
        assert_eq!(content[0]["source"]["media_type"], "image/jpeg");
        assert_eq!(content[0], content[1]);
    }

    /// GIF89a, logical screen 10000x300, 100x100 white frame at (4000, 100).
    fn offset_white_gif() -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder =
                gif::Encoder::new(&mut out, 10000, 300, &[255, 255, 255, 0, 0, 0]).expect("gif");
            let mut frame = gif::Frame::from_indexed_pixels(100, 100, vec![0; 100 * 100], None);
            frame.left = 4000;
            frame.top = 100;
            encoder.write_frame(&frame).expect("frame");
        }
        out
    }
}
