use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine;
use percent_encoding::percent_decode_str;
use runline_domain::entities::{DecodedClip, DecodedKind};
use runline_domain::ports::ClipboardDecoderPort;
use serde_json::Value;
use time::format_description::well_known::Rfc3339;
use time::{OffsetDateTime, UtcOffset};

/// Pure clipboard text decoder supporting JWT, Unix Timestamp, Minified JSON, URL-Encoded, and Base64.
#[derive(Debug, Default, Clone, Copy)]
pub struct PureClipboardDecoder;

impl ClipboardDecoderPort for PureClipboardDecoder {
    fn decode_text(&self, input: &str) -> Option<DecodedClip> {
        let trimmed = input.trim();
        if trimmed.is_empty() || trimmed.len() > 32_768 {
            return None;
        }

        decode_jwt(trimmed)
            .or_else(|| decode_unix_timestamp(trimmed))
            .or_else(|| decode_minified_json(trimmed))
            .or_else(|| decode_url_encoded(trimmed))
            .or_else(|| decode_base64(trimmed))
    }
}

fn decode_jwt(input: &str) -> Option<DecodedClip> {
    let parts: Vec<&str> = input.split('.').collect();
    if parts.len() != 3 || parts.iter().any(|p| p.is_empty()) {
        return None;
    }

    let header_bytes = decode_base64url_bytes(parts[0])?;
    let payload_bytes = decode_base64url_bytes(parts[1])?;

    let header: Value = serde_json::from_slice(&header_bytes).ok()?;
    let payload: Value = serde_json::from_slice(&payload_bytes).ok()?;

    let header_obj = header.as_object()?;
    if !header_obj.contains_key("alg") && !header_obj.contains_key("typ") {
        return None;
    }

    let expires_at = payload.get("exp").and_then(Value::as_i64);
    let now_secs = OffsetDateTime::now_utc().unix_timestamp();

    let exp_summary = match expires_at {
        Some(exp) if exp <= now_secs => format!("JWT (expired {}s ago)", now_secs - exp),
        Some(exp) => format!("JWT (expires in {}s)", exp - now_secs),
        None => "JWT (no exp claim)".to_string(),
    };

    let combined = serde_json::json!({
        "header": header,
        "payload": payload,
    });
    let formatted = serde_json::to_string_pretty(&combined).ok()?;

    Some(DecodedClip {
        kind: DecodedKind::Jwt,
        summary: exp_summary,
        formatted_output: formatted,
        expires_at_epoch_secs: expires_at,
    })
}

fn decode_base64url_bytes(segment: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD
        .decode(segment)
        .or_else(|_| URL_SAFE.decode(segment))
        .ok()
}

fn decode_unix_timestamp(input: &str) -> Option<DecodedClip> {
    if !input.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let len = input.len();
    if len != 10 && len != 13 {
        return None;
    }

    let raw_val = input.parse::<i128>().ok()?;
    let (secs, ms_part) = if len == 10 {
        (raw_val as i64, 0_i64)
    } else {
        ((raw_val / 1000) as i64, (raw_val % 1000) as i64)
    };

    let utc = OffsetDateTime::from_unix_timestamp(secs).ok()?;
    let utc_str = utc.format(&Rfc3339).ok()?;
    let local_offset = current_local_offset();
    let local = utc.to_offset(local_offset);
    let local_str = local.format(&Rfc3339).ok()?;

    let unit = if len == 10 { "s" } else { "ms" };
    let formatted = if ms_part == 0 {
        format!("UTC:   {utc_str}\nLocal: {local_str}")
    } else {
        format!("UTC:   {utc_str} (+{ms_part:03}ms)\nLocal: {local_str}")
    };

    Some(DecodedClip {
        kind: DecodedKind::UnixTimestamp,
        summary: format!("Timestamp ({unit}) → {local_str}"),
        formatted_output: formatted,
        expires_at_epoch_secs: None,
    })
}

#[allow(unsafe_code)]
fn current_local_offset() -> UtcOffset {
    // SAFETY: `localtime_r` writes into stack-allocated `tm` using `time_t` value.
    unsafe {
        let now: libc::time_t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut tm).is_null() {
            return UtcOffset::UTC;
        }
        let secs = i32::try_from(tm.tm_gmtoff).unwrap_or(0);
        UtcOffset::from_whole_seconds(secs).unwrap_or(UtcOffset::UTC)
    }
}

fn decode_minified_json(input: &str) -> Option<DecodedClip> {
    if !(input.starts_with('{') || input.starts_with('[')) {
        return None;
    }
    let val: Value = serde_json::from_str(input).ok()?;
    let pretty = serde_json::to_string_pretty(&val).ok()?;
    if pretty == input {
        return None;
    }
    let kind_label = if val.is_array() {
        "JSON array"
    } else {
        "JSON object"
    };
    Some(DecodedClip {
        kind: DecodedKind::Json,
        summary: format!("Pretty-print {kind_label} ({} chars)", pretty.len()),
        formatted_output: pretty,
        expires_at_epoch_secs: None,
    })
}

fn decode_url_encoded(input: &str) -> Option<DecodedClip> {
    if !has_percent_hex(input) {
        return None;
    }
    let decoded = percent_decode_str(input).decode_utf8().ok()?.into_owned();
    if decoded == input || !is_mostly_printable(&decoded) {
        return None;
    }
    let preview: String = decoded.chars().take(48).collect();
    Some(DecodedClip {
        kind: DecodedKind::UrlEncoded,
        summary: format!("URL decoded: {preview}"),
        formatted_output: decoded,
        expires_at_epoch_secs: None,
    })
}

fn has_percent_hex(input: &str) -> bool {
    let bytes = input.as_bytes();
    bytes
        .windows(3)
        .any(|w| w[0] == b'%' && w[1].is_ascii_hexdigit() && w[2].is_ascii_hexdigit())
}

fn decode_base64(input: &str) -> Option<DecodedClip> {
    if input.len() < 8
        || input.contains(char::is_whitespace)
        || !input
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'-' | b'_'))
    {
        return None;
    }

    let bytes = STANDARD
        .decode(input)
        .or_else(|_| STANDARD_NO_PAD.decode(input))
        .or_else(|_| URL_SAFE.decode(input))
        .or_else(|_| URL_SAFE_NO_PAD.decode(input))
        .ok()?;

    let decoded = String::from_utf8(bytes).ok()?;
    if decoded == input || decoded.trim().is_empty() || !is_mostly_printable(&decoded) {
        return None;
    }

    let preview: String = decoded.chars().take(48).collect();
    Some(DecodedClip {
        kind: DecodedKind::Base64,
        summary: format!("Base64 decoded: {preview}"),
        formatted_output: decoded,
        expires_at_epoch_secs: None,
    })
}

fn is_mostly_printable(text: &str) -> bool {
    let total = text.chars().count();
    if total == 0 {
        return false;
    }
    let printable = text
        .chars()
        .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\r' | '\t'))
        .count();
    printable * 10 >= total * 9
}

pub type NoopClipboardDecoderAdapter = PureClipboardDecoder;
