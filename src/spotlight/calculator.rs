//! Raycast-grade Calculator, Unit/Date/Timezone/Color Converters, Base Conversions,
//! and Instant Utilities for Spotlight.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::System::SystemInformation::GetLocalTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CalcKind {
    Math,
    Percentage,
    BaseConversion,
    UnitConversion,
    DateTime,
    Timezone,
    Timestamp,
    Color,
    Utility,
}

impl CalcKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Math => "Calculator",
            Self::Percentage => "Percentage",
            Self::BaseConversion => "Base Converter",
            Self::UnitConversion => "Unit Converter",
            Self::DateTime => "Date & Time",
            Self::Timezone => "World Clock",
            Self::Timestamp => "Unix Timestamp",
            Self::Color => "Color Converter",
            Self::Utility => "Quick Utility",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorPreview {
    pub rgb: [u8; 3],
    pub hex: String,
    pub rgb_str: String,
    pub hsl_str: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalcResult {
    pub input_label: String,
    pub primary_value: String,
    pub secondary_label: String,
    pub kind: CalcKind,
    pub color_rgb: Option<[u8; 3]>,
    pub copy_variants: Vec<(&'static str, String)>,
}

/// Evaluate any Spotlight calculator, converter, date/timezone, color, or instant utility query.
///
/// `session_seed` keeps non-deterministic utilities (`uuid`, `password`) stable while typing
/// within a Spotlight session so the displayed value matches what gets copied on Enter.
pub fn evaluate(
    query: &str,
    clipboard_text: Option<&str>,
    local_ips: &[String],
    session_seed: u64,
) -> Option<CalcResult> {
    let q = query.trim();
    if q.is_empty() || q.len() > 256 {
        return None;
    }

    if let Some(res) = eval_color(q) {
        return Some(res);
    }
    if let Some(res) = eval_utility(q, clipboard_text, local_ips, session_seed) {
        return Some(res);
    }
    if let Some(res) = eval_datetime_or_tz(q) {
        return Some(res);
    }
    if let Some(res) = eval_timestamp(q) {
        return Some(res);
    }
    if let Some(res) = eval_base_conversion(q) {
        return Some(res);
    }
    if let Some(res) = eval_unit_conversion(q) {
        return Some(res);
    }
    if let Some(res) = eval_percentage(q) {
        return Some(res);
    }
    if let Some(val) = eval_math(q) {
        let expr = q.trim_end_matches('=').trim().to_string();
        return Some(CalcResult {
            input_label: expr.clone(),
            primary_value: val.clone(),
            secondary_label: "Calculator".into(),
            kind: CalcKind::Math,
            color_rgb: None,
            copy_variants: vec![
                ("Copy Result", val.clone()),
                ("Copy Expression & Result", format!("{expr} = {val}")),
            ],
        });
    }
    None
}

// ---------------------------------------------------------------------------
// Color Converter (#RGB, #RRGGBB, rgb(...), hsl(...))
// ---------------------------------------------------------------------------

pub fn format_color_preview(rgb: [u8; 3]) -> ColorPreview {
    let [r, g, b] = rgb;
    let hex = format!("#{r:02X}{g:02X}{b:02X}");
    let rgb_str = format!("rgb({r}, {g}, {b})");
    let (h, s, l) = rgb_to_hsl(r, g, b);
    let hsl_str = format!("hsl({h}, {s}%, {l}%)");
    ColorPreview {
        rgb,
        hex,
        rgb_str,
        hsl_str,
    }
}

pub fn parse_color(input: &str) -> Option<ColorPreview> {
    let s = input.trim();
    if let Some(hex) = s.strip_prefix('#') {
        if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            return Some(format_color_preview([r, g, b]));
        }
        if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            return Some(format_color_preview([r, g, b]));
        }
        return None;
    }

    let lower = s.to_ascii_lowercase();
    if let Some(inner) = lower.strip_prefix("rgb(").and_then(|v| v.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split([',', ' ']).filter(|p| !p.is_empty()).collect();
        if parts.len() == 3 {
            let r = parts[0].parse::<u8>().ok()?;
            let g = parts[1].parse::<u8>().ok()?;
            let b = parts[2].parse::<u8>().ok()?;
            return Some(format_color_preview([r, g, b]));
        }
        return None;
    }

    if let Some(inner) = lower.strip_prefix("hsl(").and_then(|v| v.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split([',', ' ']).filter(|p| !p.is_empty()).collect();
        if parts.len() == 3 {
            let h = parts[0].trim_end_matches("deg").parse::<f64>().ok()?;
            let sat = parts[1].trim_end_matches('%').parse::<f64>().ok()?;
            let lit = parts[2].trim_end_matches('%').parse::<f64>().ok()?;
            if (0.0..=360.0).contains(&h)
                && (0.0..=100.0).contains(&sat)
                && (0.0..=100.0).contains(&lit)
            {
                let rgb = hsl_to_rgb(h, sat / 100.0, lit / 100.0);
                return Some(format_color_preview(rgb));
            }
        }
    }
    None
}

fn eval_color(q: &str) -> Option<CalcResult> {
    let preview = parse_color(q)?;
    let primary = if q.starts_with('#') {
        preview.rgb_str.clone()
    } else {
        preview.hex.clone()
    };
    Some(CalcResult {
        input_label: preview.hex.clone(),
        primary_value: primary,
        secondary_label: format!("{} · {}", preview.rgb_str, preview.hsl_str),
        kind: CalcKind::Color,
        color_rgb: Some(preview.rgb),
        copy_variants: vec![
            ("Copy HEX", preview.hex),
            ("Copy RGB", preview.rgb_str),
            ("Copy HSL", preview.hsl_str),
        ],
    })
}

fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (u16, u8, u8) {
    let rf = r as f64 / 255.0;
    let gf = g as f64 / 255.0;
    let bf = b as f64 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d.abs() < 1e-9 {
        return (0, 0, (l * 100.0).round() as u8);
    }
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let mut h = if (max - rf).abs() < 1e-9 {
        (gf - bf) / d + if gf < bf { 6.0 } else { 0.0 }
    } else if (max - gf).abs() < 1e-9 {
        (bf - rf) / d + 2.0
    } else {
        (rf - gf) / d + 4.0
    };
    h *= 60.0;
    (
        (h.round() as u16) % 360,
        (s * 100.0).round() as u8,
        (l * 100.0).round() as u8,
    )
}

fn hsl_to_rgb(h: f64, s: f64, l: f64) -> [u8; 3] {
    if s.abs() < 1e-9 {
        let v = (l * 255.0).round().clamp(0.0, 255.0) as u8;
        return [v, v, v];
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let hk = (h % 360.0) / 360.0;
    let hue2rgb = |mut t: f64| -> f64 {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    [
        (hue2rgb(hk + 1.0 / 3.0) * 255.0).round().clamp(0.0, 255.0) as u8,
        (hue2rgb(hk) * 255.0).round().clamp(0.0, 255.0) as u8,
        (hue2rgb(hk - 1.0 / 3.0) * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

// ---------------------------------------------------------------------------
// Instant Utilities (uuid, password, ip, lorem, b64, urlencode, case, json)
// ---------------------------------------------------------------------------

static ENTROPY_COUNTER: AtomicU64 = AtomicU64::new(1);

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

pub fn fresh_entropy_seed() -> u64 {
    let mut h = RandomState::new().build_hasher();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    h.write_u64(nanos);
    h.write_u64(ENTROPY_COUNTER.fetch_add(1, Ordering::Relaxed));
    h.write_u32(std::process::id());
    h.finish()
}

pub fn generate_uuid_v4() -> String {
    generate_uuid_v4_from_seed(fresh_entropy_seed())
}

fn generate_uuid_v4_from_seed(mut seed: u64) -> String {
    let a = splitmix64(&mut seed);
    let b = splitmix64(&mut seed);
    let mut bytes = [0u8; 16];
    bytes[0..8].copy_from_slice(&a.to_be_bytes());
    bytes[8..16].copy_from_slice(&b.to_be_bytes());
    bytes[6] = (bytes[6] & 0x0F) | 0x40; // version 4
    bytes[8] = (bytes[8] & 0x3F) | 0x80; // RFC 4122 variant
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    )
}

fn generate_password(len: usize, mut seed: u64) -> String {
    const UPPER: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ";
    const LOWER: &[u8] = b"abcdefghijkmnopqrstuvwxyz";
    const DIGITS: &[u8] = b"23456789";
    const SYMBOLS: &[u8] = b"!@#$%^&*-_=+?";
    const ALL: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789!@#$%^&*-_=+?";

    let len = len.clamp(6, 128);
    let mut out = Vec::with_capacity(len);
    // Guarantee at least one from each character class.
    out.push(UPPER[(splitmix64(&mut seed) as usize) % UPPER.len()]);
    out.push(LOWER[(splitmix64(&mut seed) as usize) % LOWER.len()]);
    out.push(DIGITS[(splitmix64(&mut seed) as usize) % DIGITS.len()]);
    out.push(SYMBOLS[(splitmix64(&mut seed) as usize) % SYMBOLS.len()]);
    while out.len() < len {
        out.push(ALL[(splitmix64(&mut seed) as usize) % ALL.len()]);
    }
    // Fisher-Yates shuffle.
    for i in (1..out.len()).rev() {
        let j = (splitmix64(&mut seed) as usize) % (i + 1);
        out.swap(i, j);
    }
    String::from_utf8(out).unwrap_or_default()
}

fn eval_utility(
    q: &str,
    clipboard_text: Option<&str>,
    local_ips: &[String],
    session_seed: u64,
) -> Option<CalcResult> {
    let lower = q.to_ascii_lowercase();

    if lower == "uuid" {
        let uuid = generate_uuid_v4_from_seed(session_seed ^ 0x5555_1111);
        let upper = uuid.to_ascii_uppercase();
        return Some(CalcResult {
            input_label: "UUID v4".into(),
            primary_value: uuid.clone(),
            secondary_label: "Random RFC 4122 identifier".into(),
            kind: CalcKind::Utility,
            color_rgb: None,
            copy_variants: vec![("Copy UUID", uuid), ("Copy Uppercase UUID", upper)],
        });
    }

    if lower == "pass"
        || lower == "password"
        || lower.starts_with("pass ")
        || lower.starts_with("password ")
    {
        let rest = q.split_once(' ').map(|(_, r)| r.trim()).unwrap_or("");
        let len = if rest.is_empty() {
            20
        } else {
            rest.parse::<usize>().ok()?.clamp(6, 128)
        };
        let pw = generate_password(len, session_seed ^ (len as u64).wrapping_mul(0x9E37_79B9));
        return Some(CalcResult {
            input_label: format!("Password ({len} chars)"),
            primary_value: pw.clone(),
            secondary_label: "Generated secure password".into(),
            kind: CalcKind::Utility,
            color_rgb: None,
            copy_variants: vec![("Copy Password", pw)],
        });
    }

    if lower == "ip" || lower == "my ip" || lower == "local ip" {
        let primary = local_ips
            .first()
            .cloned()
            .unwrap_or_else(|| "127.0.0.1".into());
        let secondary = if local_ips.len() > 1 {
            format!("Local IPs: {}", local_ips.join(", "))
        } else {
            "Local network IPv4 address".into()
        };
        return Some(CalcResult {
            input_label: "Local IP".into(),
            primary_value: primary.clone(),
            secondary_label: secondary,
            kind: CalcKind::Utility,
            color_rgb: None,
            copy_variants: vec![("Copy IP Address", primary)],
        });
    }

    if lower == "lorem" || lower.starts_with("lorem ") {
        let rest = q.split_once(' ').map(|(_, r)| r.trim()).unwrap_or("");
        let count = if rest.is_empty() {
            16
        } else {
            rest.parse::<usize>().ok()?.clamp(1, 200)
        };
        let text = generate_lorem(count);
        return Some(CalcResult {
            input_label: format!("Lorem Ipsum ({count} words)"),
            primary_value: text.clone(),
            secondary_label: "Placeholder text".into(),
            kind: CalcKind::Utility,
            color_rgb: None,
            copy_variants: vec![("Copy Lorem Ipsum", text)],
        });
    }

    if lower == "json" {
        let clip = clipboard_text?.trim();
        if clip.is_empty() {
            return None;
        }
        let parsed: serde_json::Value = serde_json::from_str(clip).ok()?;
        let pretty = serde_json::to_string_pretty(&parsed).ok()?;
        let compact = serde_json::to_string(&parsed).ok()?;
        let line_count = pretty.lines().count();
        return Some(CalcResult {
            input_label: "Format Clipboard JSON".into(),
            primary_value: pretty.clone(),
            secondary_label: format!("Valid JSON · {line_count} lines formatted"),
            kind: CalcKind::Utility,
            color_rgb: None,
            copy_variants: vec![
                ("Copy Pretty JSON", pretty),
                ("Copy Minified JSON", compact),
            ],
        });
    }

    if let Some((cmd, arg)) = q.split_once(' ') {
        let cmd_lower = cmd.to_ascii_lowercase();
        let arg = arg.trim();
        if arg.is_empty() {
            return None;
        }
        match cmd_lower.as_str() {
            "b64" | "base64" => {
                let encoded = base64_encode(arg.as_bytes());
                return Some(CalcResult {
                    input_label: format!("Base64 Encode · {arg}"),
                    primary_value: encoded.clone(),
                    secondary_label: "Base64".into(),
                    kind: CalcKind::Utility,
                    color_rgb: None,
                    copy_variants: vec![("Copy Base64", encoded)],
                });
            }
            "b64d" | "base64d" => {
                let decoded = base64_decode(arg)?;
                let text = String::from_utf8(decoded).ok()?;
                return Some(CalcResult {
                    input_label: "Base64 Decode".into(),
                    primary_value: text.clone(),
                    secondary_label: "Decoded UTF-8 text".into(),
                    kind: CalcKind::Utility,
                    color_rgb: None,
                    copy_variants: vec![("Copy Decoded Text", text)],
                });
            }
            "urlencode" => {
                let encoded = percent_encode(arg);
                return Some(CalcResult {
                    input_label: "URL Encode".into(),
                    primary_value: encoded.clone(),
                    secondary_label: "Percent-encoded string".into(),
                    kind: CalcKind::Utility,
                    color_rgb: None,
                    copy_variants: vec![("Copy Encoded", encoded)],
                });
            }
            "urldecode" => {
                let decoded = percent_decode(arg)?;
                return Some(CalcResult {
                    input_label: "URL Decode".into(),
                    primary_value: decoded.clone(),
                    secondary_label: "Decoded URL text".into(),
                    kind: CalcKind::Utility,
                    color_rgb: None,
                    copy_variants: vec![("Copy Decoded", decoded)],
                });
            }
            "upper" => {
                let v = arg.to_uppercase();
                return Some(CalcResult {
                    input_label: "UPPERCASE".into(),
                    primary_value: v.clone(),
                    secondary_label: "Text transform".into(),
                    kind: CalcKind::Utility,
                    color_rgb: None,
                    copy_variants: vec![("Copy Uppercase", v)],
                });
            }
            "lower" => {
                let v = arg.to_lowercase();
                return Some(CalcResult {
                    input_label: "lowercase".into(),
                    primary_value: v.clone(),
                    secondary_label: "Text transform".into(),
                    kind: CalcKind::Utility,
                    color_rgb: None,
                    copy_variants: vec![("Copy Lowercase", v)],
                });
            }
            "slug" => {
                let v = slugify(arg);
                return Some(CalcResult {
                    input_label: "Slugify".into(),
                    primary_value: v.clone(),
                    secondary_label: "URL-safe slug".into(),
                    kind: CalcKind::Utility,
                    color_rgb: None,
                    copy_variants: vec![("Copy Slug", v)],
                });
            }
            _ => {}
        }
    }

    None
}

fn generate_lorem(words: usize) -> String {
    const BANK: &[&str] = &[
        "lorem",
        "ipsum",
        "dolor",
        "sit",
        "amet",
        "consectetur",
        "adipiscing",
        "elit",
        "sed",
        "do",
        "eiusmod",
        "tempor",
        "incididunt",
        "ut",
        "labore",
        "et",
        "dolore",
        "magna",
        "aliqua",
        "enim",
        "ad",
        "minim",
        "veniam",
        "quis",
        "nostrud",
        "exercitation",
        "ullamco",
        "laboris",
        "nisi",
        "aliquip",
        "ex",
        "ea",
        "commodo",
        "consequat",
        "duis",
        "aute",
        "irure",
        "in",
        "reprehenderit",
        "voluptate",
        "velit",
        "esse",
        "cillum",
        "fugiat",
        "nulla",
        "pariatur",
    ];
    let mut out = String::new();
    for i in 0..words {
        if i > 0 {
            out.push(' ');
        }
        let w = BANK[i % BANK.len()];
        if i == 0 {
            let mut chars = w.chars();
            if let Some(first) = chars.next() {
                out.push(first.to_ascii_uppercase());
                out.push_str(chars.as_str());
            }
        } else {
            out.push_str(w);
        }
    }
    out.push('.');
    out
}

pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let mut clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.is_empty() || clean.len() % 4 == 1 {
        return None;
    }
    while !clean.len().is_multiple_of(4) {
        clean.push(b'=');
    }
    let val = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' | b'-' => Some(62),
            b'/' | b'_' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for chunk in clean.chunks(4) {
        let a = val(chunk[0])? as u32;
        let b = val(chunk[1])? as u32;
        let pad2 = chunk[2] == b'=';
        let pad3 = chunk[3] == b'=';
        let c = if pad2 { 0 } else { val(chunk[2])? as u32 };
        let d = if pad3 { 0 } else { val(chunk[3])? as u32 };
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((n >> 16) & 0xFF) as u8);
        if !pad2 {
            out.push(((n >> 8) & 0xFF) as u8);
        }
        if !pad3 {
            out.push((n & 0xFF) as u8);
        }
    }
    Some(out)
}

pub fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else if b == b' ' {
            out.push_str("%20");
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            let byte = u8::from_str_radix(hex, 16).ok()?;
            out.push(byte);
            i += 3;
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

pub fn slugify(input: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = true;
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    if out.ends_with('-') {
        out.pop();
    }
    out
}

// ---------------------------------------------------------------------------
// Date, Timezone & Unix Timestamp Math (Howard Hinnant civil calendar math)
// ---------------------------------------------------------------------------

pub fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Returns local `(year, month, day, hour, minute, second)` from Win32 `GetLocalTime`.
pub fn local_datetime_parts() -> (i32, u32, u32, u32, u32, u32) {
    let t = unsafe { GetLocalTime() };
    (
        t.wYear as i32,
        t.wMonth as u32,
        t.wDay as u32,
        t.wHour as u32,
        t.wMinute as u32,
        t.wSecond as u32,
    )
}

/// Converts days since 1970-01-01 into `(year, month, day)`.
pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year as i32, m as u32, d as u32)
}

/// Converts `(year, month, day)` into days since 1970-01-01.
pub fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = y as i64 - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = m as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

fn weekday_name(days_since_epoch: i64) -> &'static str {
    // 1970-01-01 was a Thursday (index 4).
    const NAMES: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    let idx = (days_since_epoch + 4).rem_euclid(7) as usize;
    NAMES[idx]
}

fn month_name(m: u32) -> &'static str {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    MONTHS
        .get(m.saturating_sub(1) as usize)
        .copied()
        .unwrap_or("")
}

fn format_clock_12(h: u32, m: u32) -> String {
    let h12 = (h + 11) % 12 + 1;
    let suffix = if h < 12 { "AM" } else { "PM" };
    format!("{h12}:{m:02} {suffix}")
}

fn eval_datetime_or_tz(q: &str) -> Option<CalcResult> {
    let lower = q.to_ascii_lowercase();
    let now_unix = unix_now_secs();

    if lower == "now"
        || lower == "time"
        || lower == "today"
        || lower == "unix"
        || lower == "timestamp"
    {
        let (y, m, d, hh, mm, ss) = local_datetime_parts();
        let days = days_from_civil(y, m, d);
        let iso = format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02}");
        let nice = format!(
            "{}, {} {d}, {y} · {}",
            weekday_name(days),
            month_name(m),
            format_clock_12(hh, mm)
        );
        if lower == "unix" || lower == "timestamp" {
            return Some(CalcResult {
                input_label: "Unix Timestamp".into(),
                primary_value: now_unix.to_string(),
                secondary_label: format!("{nice} · ISO: {iso}"),
                kind: CalcKind::Timestamp,
                color_rgb: None,
                copy_variants: vec![
                    ("Copy Unix Timestamp", now_unix.to_string()),
                    ("Copy ISO Date", iso),
                    ("Copy Date & Time", nice),
                ],
            });
        }
        return Some(CalcResult {
            input_label: "Local Time".into(),
            primary_value: nice.clone(),
            secondary_label: format!("Unix: {now_unix} · ISO: {iso}"),
            kind: CalcKind::DateTime,
            color_rgb: None,
            copy_variants: vec![
                ("Copy Date & Time", nice),
                ("Copy ISO Date", iso),
                ("Copy Unix Timestamp", now_unix.to_string()),
            ],
        });
    }

    if lower == "utc" || lower == "gmt" {
        let days = (now_unix / 86_400) as i64;
        let rem = now_unix % 86_400;
        let hh = (rem / 3600) as u32;
        let mm = ((rem % 3600) / 60) as u32;
        let ss = (rem % 60) as u32;
        let (y, m, d) = civil_from_days(days);
        let iso = format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z");
        return Some(CalcResult {
            input_label: "UTC Time".into(),
            primary_value: format!("{hh:02}:{mm:02}:{ss:02} UTC"),
            secondary_label: format!("{}, {} {d}, {y} · {iso}", weekday_name(days), month_name(m)),
            kind: CalcKind::Timezone,
            color_rgb: None,
            copy_variants: vec![
                ("Copy ISO 8601 UTC", iso),
                ("Copy Unix Timestamp", now_unix.to_string()),
            ],
        });
    }

    if let Some(city) = lower.strip_prefix("time in ") {
        let city = city.trim();
        let (label, offset_mins) = lookup_timezone(city)?;
        let shifted = now_unix as i64 + (offset_mins as i64) * 60;
        let days = shifted.div_euclid(86_400);
        let rem = shifted.rem_euclid(86_400) as u64;
        let hh = (rem / 3600) as u32;
        let mm = ((rem % 3600) / 60) as u32;
        let (y, m, d) = civil_from_days(days);
        let sign = if offset_mins >= 0 { '+' } else { '-' };
        let abs_m = offset_mins.unsigned_abs();
        let offset_str = if abs_m % 60 == 0 {
            format!("UTC{sign}{}", abs_m / 60)
        } else {
            format!("UTC{sign}{}:{:02}", abs_m / 60, abs_m % 60)
        };
        let clock = format_clock_12(hh, mm);
        return Some(CalcResult {
            input_label: format!("Time in {label}"),
            primary_value: clock.clone(),
            secondary_label: format!(
                "{}, {} {d}, {y} ({offset_str})",
                weekday_name(days),
                month_name(m)
            ),
            kind: CalcKind::Timezone,
            color_rgb: None,
            copy_variants: vec![
                ("Copy Time", format!("{clock} ({label})")),
                ("Copy 24h Time", format!("{hh:02}:{mm:02} {offset_str}")),
            ],
        });
    }

    if let Some(rest) = lower.strip_prefix("days until ") {
        let (cy, cm, cd, ..) = local_datetime_parts();
        let today = days_from_civil(cy, cm, cd);
        let (ty, tm, td, label) = parse_target_date(rest.trim(), cy, today)?;
        let target = days_from_civil(ty, tm, td);
        let diff = target - today;
        let primary = if diff == 0 {
            "Today (0 days)".into()
        } else if diff == 1 {
            "1 day".into()
        } else if diff > 1 {
            format!("{diff} days")
        } else {
            format!("{} days ago", -diff)
        };
        let weeks = diff.abs() / 7;
        let rem_days = diff.abs() % 7;
        return Some(CalcResult {
            input_label: format!("Days until {label}"),
            primary_value: primary.clone(),
            secondary_label: format!(
                "{}, {ty:04}-{tm:02}-{td:02} ({weeks}w {rem_days}d)",
                weekday_name(target)
            ),
            kind: CalcKind::DateTime,
            color_rgb: None,
            copy_variants: vec![
                ("Copy Days", diff.to_string()),
                ("Copy Summary", format!("{primary} until {label}")),
            ],
        });
    }

    // `today + N days/weeks` or `today - N days/weeks`
    if let Some(rest) = lower.strip_prefix("today") {
        let rest = rest.trim();
        let (sign, after_op) = if let Some(r) = rest.strip_prefix('+') {
            (1i64, r.trim())
        } else {
            let r = rest.strip_prefix('-')?;
            (-1i64, r.trim())
        };
        let mut parts = after_op.split_whitespace();
        let n = parts.next()?.parse::<i64>().ok()?;
        let unit = parts.next().unwrap_or("days");
        if parts.next().is_some() {
            return None;
        }
        let mult = match unit {
            "d" | "day" | "days" => 1,
            "w" | "wk" | "wks" | "week" | "weeks" => 7,
            "mo" | "month" | "months" => 30,
            "y" | "yr" | "yrs" | "year" | "years" => 365,
            _ => return None,
        };
        let (cy, cm, cd, ..) = local_datetime_parts();
        let target = days_from_civil(cy, cm, cd) + sign * n * mult;
        let (ty, tm, td) = civil_from_days(target);
        let iso = format!("{ty:04}-{tm:02}-{td:02}");
        let nice = format!("{}, {} {td}, {ty}", weekday_name(target), month_name(tm));
        return Some(CalcResult {
            input_label: q.to_string(),
            primary_value: nice.clone(),
            secondary_label: format!("ISO: {iso}"),
            kind: CalcKind::DateTime,
            color_rgb: None,
            copy_variants: vec![("Copy Date", nice), ("Copy ISO Date", iso)],
        });
    }

    None
}

fn lookup_timezone(city: &str) -> Option<(&'static str, i32)> {
    let key = city.trim().to_ascii_lowercase();
    let entry = match key.as_str() {
        "utc" => ("UTC", 0),
        "gmt" => ("GMT", 0),
        "london" | "uk" | "bst" => ("London", 0),
        "nyc" | "new york" | "ny" | "est" | "toronto" | "miami" | "boston" => ("New York", -300),
        "edt" => ("Eastern (EDT)", -240),
        "chicago" | "cst" | "dallas" | "austin" => ("Chicago", -360),
        "denver" | "mst" => ("Denver", -420),
        "sf" | "san francisco" | "la" | "los angeles" | "seattle" | "vancouver" | "pst" => {
            ("San Francisco", -480)
        }
        "pdt" => ("Pacific (PDT)", -420),
        "paris" | "cet" => ("Paris", 60),
        "berlin" | "amsterdam" | "zurich" | "madrid" | "rome" => ("Berlin", 60),
        "cest" => ("Central Europe (CEST)", 120),
        "dubai" | "gst" => ("Dubai", 240),
        "ist" | "mumbai" | "delhi" | "bangalore" | "india" => ("India (IST)", 330),
        "singapore" | "sgt" | "hong kong" | "hkt" | "shanghai" | "beijing" => ("Singapore", 480),
        "tokyo" | "jst" | "japan" => ("Tokyo", 540),
        "seoul" | "kst" | "korea" => ("Seoul", 540),
        "sydney" | "melbourne" | "aest" => ("Sydney", 600),
        "auckland" | "nzst" => ("Auckland", 720),
        _ => return None,
    };
    Some(entry)
}

fn parse_target_date(
    input: &str,
    current_year: i32,
    today_days: i64,
) -> Option<(i32, u32, u32, String)> {
    let lower = input.to_ascii_lowercase();
    if lower == "christmas" || lower == "xmas" {
        let mut y = current_year;
        if days_from_civil(y, 12, 25) < today_days {
            y += 1;
        }
        return Some((y, 12, 25, format!("Christmas {y}")));
    }
    if lower == "new year" || lower == "new years" || lower == "new year's" {
        let y = current_year + 1;
        return Some((y, 1, 1, format!("New Year {y}")));
    }

    // YYYY-MM-DD
    if let Some((ys, rest)) = input.split_once('-')
        && let Some((ms, ds)) = rest.split_once('-')
        && let (Ok(y), Ok(m), Ok(d)) = (ys.parse::<i32>(), ms.parse::<u32>(), ds.parse::<u32>())
        && (1..=12).contains(&m)
        && (1..=31).contains(&d)
    {
        return Some((y, m, d, format!("{y:04}-{m:02}-{d:02}")));
    }

    // "<month> <day> [year]"
    let parts: Vec<&str> = lower.split_whitespace().collect();
    if parts.len() == 2 || parts.len() == 3 {
        let m = match parts[0] {
            "jan" | "january" => 1,
            "feb" | "february" => 2,
            "mar" | "march" => 3,
            "apr" | "april" => 4,
            "may" => 5,
            "jun" | "june" => 6,
            "jul" | "july" => 7,
            "aug" | "august" => 8,
            "sep" | "sept" | "september" => 9,
            "oct" | "october" => 10,
            "nov" | "november" => 11,
            "dec" | "december" => 12,
            _ => return None,
        };
        let d = parts[1]
            .trim_end_matches([',', 's', 't', 'n', 'd', 'r', 'h'])
            .parse::<u32>()
            .ok()?;
        if !(1..=31).contains(&d) {
            return None;
        }
        let y = if parts.len() == 3 {
            parts[2].parse::<i32>().ok()?
        } else {
            let candidate = days_from_civil(current_year, m, d);
            if candidate < today_days {
                current_year + 1
            } else {
                current_year
            }
        };
        return Some((y, m, d, format!("{} {d}, {y}", month_name(m))));
    }
    None
}

fn eval_timestamp(q: &str) -> Option<CalcResult> {
    if !q.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (secs, unit_label) = if q.len() == 10 {
        let s = q.parse::<u64>().ok()?;
        if !(1_000_000_000..=2_500_000_000).contains(&s) {
            return None;
        }
        (s, "Unix seconds")
    } else if q.len() == 13 {
        let ms = q.parse::<u64>().ok()?;
        let s = ms / 1000;
        if !(1_000_000_000..=2_500_000_000).contains(&s) {
            return None;
        }
        (s, "Unix milliseconds")
    } else {
        return None;
    };

    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hh = (rem / 3600) as u32;
    let mm = ((rem % 3600) / 60) as u32;
    let ss = (rem % 60) as u32;
    let (y, m, d) = civil_from_days(days);
    let iso = format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z");
    let human = format!(
        "{}, {} {d}, {y} {hh:02}:{mm:02} UTC",
        weekday_name(days),
        month_name(m)
    );
    Some(CalcResult {
        input_label: format!("{q} ({unit_label})"),
        primary_value: iso.clone(),
        secondary_label: human.clone(),
        kind: CalcKind::Timestamp,
        color_rgb: None,
        copy_variants: vec![("Copy ISO Date", iso), ("Copy Readable Date", human)],
    })
}

// ---------------------------------------------------------------------------
// Base Conversions (0xff to dec, 255 to hex, 42 to bin, 0b101010)
// ---------------------------------------------------------------------------

fn eval_base_conversion(q: &str) -> Option<CalcResult> {
    let lower = q.to_ascii_lowercase();

    // Explicit "<num> to/in <hex|dec|bin|oct>"
    if let Some((lhs, target)) = split_to_in(&lower) {
        let target_base = match target.trim() {
            "hex" | "hexadecimal" | "base16" => 16u32,
            "dec" | "decimal" | "base10" => 10u32,
            "bin" | "binary" | "base2" => 2u32,
            "oct" | "octal" | "base8" => 8u32,
            _ => return None,
        };
        let n = parse_radix_int(lhs.trim())?;
        let primary = format_base(n, target_base);
        return Some(base_calc_result(q, n, primary));
    }

    // Standalone 0x... / 0b... / 0o...
    if (lower.starts_with("0x") || lower.starts_with("0b") || lower.starts_with("0o"))
        && !lower.contains(' ')
    {
        let n = parse_radix_int(&lower)?;
        return Some(base_calc_result(q, n, n.to_string()));
    }

    None
}

fn parse_radix_int(s: &str) -> Option<u128> {
    let clean = s.replace('_', "");
    if let Some(hex) = clean.strip_prefix("0x") {
        u128::from_str_radix(hex, 16).ok()
    } else if let Some(bin) = clean.strip_prefix("0b") {
        u128::from_str_radix(bin, 2).ok()
    } else if let Some(oct) = clean.strip_prefix("0o") {
        u128::from_str_radix(oct, 8).ok()
    } else {
        clean.parse::<u128>().ok()
    }
}

fn format_base(n: u128, base: u32) -> String {
    match base {
        16 => format!("0x{n:X}"),
        2 => format!("0b{n:b}"),
        8 => format!("0o{n:o}"),
        _ => n.to_string(),
    }
}

fn base_calc_result(input: &str, n: u128, primary: String) -> CalcResult {
    let dec = n.to_string();
    let hex = format!("0x{n:X}");
    let bin = format!("0b{n:b}");
    let oct = format!("0o{n:o}");
    CalcResult {
        input_label: input.to_string(),
        primary_value: primary.clone(),
        secondary_label: format!("DEC {dec} · HEX {hex} · BIN {bin}"),
        kind: CalcKind::BaseConversion,
        color_rgb: None,
        copy_variants: vec![
            ("Copy Result", primary),
            ("Copy Decimal", dec),
            ("Copy Hex", hex),
            ("Copy Binary", bin),
            ("Copy Octal", oct),
        ],
    }
}

// ---------------------------------------------------------------------------
// Unit Conversions (<val> <from> to/in <to>)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum UnitDim {
    Length,
    Mass,
    Temp,
    Data,
    Time,
    Speed,
    Area,
    Volume,
}

#[derive(Clone, Copy)]
struct UnitSpec {
    dim: UnitDim,
    /// Factor to convert 1 unit -> canonical base unit (unused for Temp).
    to_base: f64,
    symbol: &'static str,
}

fn lookup_unit(raw: &str) -> Option<UnitSpec> {
    use UnitDim::*;
    let u = raw.trim().to_ascii_lowercase();
    let spec = match u.as_str() {
        // Length (base: meter)
        "mm" | "millimeter" | "millimeters" | "millimetre" | "millimetres" => UnitSpec {
            dim: Length,
            to_base: 0.001,
            symbol: "mm",
        },
        "cm" | "centimeter" | "centimeters" | "centimetre" | "centimetres" => UnitSpec {
            dim: Length,
            to_base: 0.01,
            symbol: "cm",
        },
        "m" | "meter" | "meters" | "metre" | "metres" => UnitSpec {
            dim: Length,
            to_base: 1.0,
            symbol: "m",
        },
        "km" | "kilometer" | "kilometers" | "kilometre" | "kilometres" => UnitSpec {
            dim: Length,
            to_base: 1000.0,
            symbol: "km",
        },
        "in" | "inch" | "inches" => UnitSpec {
            dim: Length,
            to_base: 0.0254,
            symbol: "in",
        },
        "ft" | "foot" | "feet" => UnitSpec {
            dim: Length,
            to_base: 0.3048,
            symbol: "ft",
        },
        "yd" | "yard" | "yards" => UnitSpec {
            dim: Length,
            to_base: 0.9144,
            symbol: "yd",
        },
        "mi" | "mile" | "miles" => UnitSpec {
            dim: Length,
            to_base: 1609.344,
            symbol: "mi",
        },

        // Mass (base: kilogram)
        "mg" | "milligram" | "milligrams" => UnitSpec {
            dim: Mass,
            to_base: 1e-6,
            symbol: "mg",
        },
        "g" | "gram" | "grams" => UnitSpec {
            dim: Mass,
            to_base: 1e-3,
            symbol: "g",
        },
        "kg" | "kilogram" | "kilograms" => UnitSpec {
            dim: Mass,
            to_base: 1.0,
            symbol: "kg",
        },
        "oz" | "ounce" | "ounces" => UnitSpec {
            dim: Mass,
            to_base: 0.028349523125,
            symbol: "oz",
        },
        "lb" | "lbs" | "pound" | "pounds" => UnitSpec {
            dim: Mass,
            to_base: 0.45359237,
            symbol: "lb",
        },
        "st" | "stone" | "stones" => UnitSpec {
            dim: Mass,
            to_base: 6.35029318,
            symbol: "st",
        },

        // Temperature
        "c" | "°c" | "celsius" | "degc" => UnitSpec {
            dim: Temp,
            to_base: 0.0,
            symbol: "°C",
        },
        "f" | "°f" | "fahrenheit" | "degf" => UnitSpec {
            dim: Temp,
            to_base: 1.0,
            symbol: "°F",
        },
        "k" | "kelvin" => UnitSpec {
            dim: Temp,
            to_base: 2.0,
            symbol: "K",
        },

        // Data (base: byte)
        "b" | "byte" | "bytes" => UnitSpec {
            dim: Data,
            to_base: 1.0,
            symbol: "B",
        },
        "kb" => UnitSpec {
            dim: Data,
            to_base: 1_000.0,
            symbol: "KB",
        },
        "mb" => UnitSpec {
            dim: Data,
            to_base: 1_000_000.0,
            symbol: "MB",
        },
        "gb" => UnitSpec {
            dim: Data,
            to_base: 1_000_000_000.0,
            symbol: "GB",
        },
        "tb" => UnitSpec {
            dim: Data,
            to_base: 1_000_000_000_000.0,
            symbol: "TB",
        },
        "kib" => UnitSpec {
            dim: Data,
            to_base: 1024.0,
            symbol: "KiB",
        },
        "mib" => UnitSpec {
            dim: Data,
            to_base: 1_048_576.0,
            symbol: "MiB",
        },
        "gib" => UnitSpec {
            dim: Data,
            to_base: 1_073_741_824.0,
            symbol: "GiB",
        },
        "tib" => UnitSpec {
            dim: Data,
            to_base: 1_099_511_627_776.0,
            symbol: "TiB",
        },

        // Time (base: second)
        "ms" | "millisecond" | "milliseconds" => UnitSpec {
            dim: Time,
            to_base: 0.001,
            symbol: "ms",
        },
        "s" | "sec" | "secs" | "second" | "seconds" => UnitSpec {
            dim: Time,
            to_base: 1.0,
            symbol: "s",
        },
        "min" | "mins" | "minute" | "minutes" => UnitSpec {
            dim: Time,
            to_base: 60.0,
            symbol: "min",
        },
        "h" | "hr" | "hrs" | "hour" | "hours" => UnitSpec {
            dim: Time,
            to_base: 3600.0,
            symbol: "h",
        },
        "d" | "day" | "days" => UnitSpec {
            dim: Time,
            to_base: 86_400.0,
            symbol: "d",
        },
        "wk" | "wks" | "week" | "weeks" => UnitSpec {
            dim: Time,
            to_base: 604_800.0,
            symbol: "wk",
        },
        "yr" | "yrs" | "year" | "years" => UnitSpec {
            dim: Time,
            to_base: 31_557_600.0,
            symbol: "yr",
        },

        // Speed (base: m/s)
        "m/s" | "mps" => UnitSpec {
            dim: Speed,
            to_base: 1.0,
            symbol: "m/s",
        },
        "km/h" | "kmh" | "kph" => UnitSpec {
            dim: Speed,
            to_base: 1.0 / 3.6,
            symbol: "km/h",
        },
        "mph" => UnitSpec {
            dim: Speed,
            to_base: 0.44704,
            symbol: "mph",
        },
        "kt" | "kts" | "knot" | "knots" => UnitSpec {
            dim: Speed,
            to_base: 0.5144444444444445,
            symbol: "kt",
        },

        // Area (base: m²)
        "sqm" | "m2" | "m²" => UnitSpec {
            dim: Area,
            to_base: 1.0,
            symbol: "m²",
        },
        "sqft" | "ft2" | "ft²" => UnitSpec {
            dim: Area,
            to_base: 0.09290304,
            symbol: "ft²",
        },
        "sqkm" | "km2" | "km²" => UnitSpec {
            dim: Area,
            to_base: 1_000_000.0,
            symbol: "km²",
        },
        "sqmi" | "mi2" | "mi²" => UnitSpec {
            dim: Area,
            to_base: 2_589_988.110336,
            symbol: "mi²",
        },
        "acre" | "acres" => UnitSpec {
            dim: Area,
            to_base: 4046.8564224,
            symbol: "acres",
        },
        "ha" | "hectare" | "hectares" => UnitSpec {
            dim: Area,
            to_base: 10_000.0,
            symbol: "ha",
        },

        // Volume (base: liter)
        "ml" | "milliliter" | "milliliters" => UnitSpec {
            dim: Volume,
            to_base: 0.001,
            symbol: "mL",
        },
        "l" | "liter" | "liters" | "litre" | "litres" => UnitSpec {
            dim: Volume,
            to_base: 1.0,
            symbol: "L",
        },
        "cup" | "cups" => UnitSpec {
            dim: Volume,
            to_base: 0.2365882365,
            symbol: "cup",
        },
        "pt" | "pint" | "pints" => UnitSpec {
            dim: Volume,
            to_base: 0.473176473,
            symbol: "pt",
        },
        "qt" | "quart" | "quarts" => UnitSpec {
            dim: Volume,
            to_base: 0.946352946,
            symbol: "qt",
        },
        "gal" | "gallon" | "gallons" => UnitSpec {
            dim: Volume,
            to_base: 3.785411784,
            symbol: "gal",
        },
        "floz" | "fl oz" => UnitSpec {
            dim: Volume,
            to_base: 0.0295735295625,
            symbol: "fl oz",
        },
        _ => return None,
    };
    Some(spec)
}

fn split_to_in(s: &str) -> Option<(&str, &str)> {
    for sep in [" to ", " in ", " -> ", " = "] {
        if let Some((a, b)) = s.rsplit_once(sep)
            && !a.trim().is_empty()
            && !b.trim().is_empty()
        {
            return Some((a.trim(), b.trim()));
        }
    }
    None
}

fn eval_unit_conversion(q: &str) -> Option<CalcResult> {
    let pair = split_to_in(q);
    let (val, from_unit_str) = split_leading_number(pair.map_or(q, |(lhs, _)| lhs))?;
    let from = lookup_unit(from_unit_str)?;
    let to = match pair {
        Some((_, rhs)) => lookup_unit(rhs)?,
        None if from.symbol == "°F" => lookup_unit("c")?,
        None if from.symbol == "°C" => lookup_unit("f")?,
        None => return None,
    };
    if from.dim != to.dim {
        return None;
    }

    let converted = if from.dim == UnitDim::Temp {
        let celsius = match from.to_base as u8 {
            0 => val,
            1 => (val - 32.0) * 5.0 / 9.0,
            _ => val - 273.15,
        };
        match to.to_base as u8 {
            0 => celsius,
            1 => celsius * 9.0 / 5.0 + 32.0,
            _ => celsius + 273.15,
        }
    } else {
        (val * from.to_base) / to.to_base
    };
    if !converted.is_finite() {
        return None;
    }

    // Keep an implicit temperature preview short. Explicit conversions retain full precision.
    let formatted_num = if pair.is_none() && converted.abs() < 1e15 {
        format_number((converted * 100.).round() / 100.)
    } else {
        format_number(converted)
    };
    let primary = format!("{formatted_num} {}", to.symbol);
    let input_pretty = format!("{} {}", format_number(val), from.symbol);
    Some(CalcResult {
        input_label: input_pretty.clone(),
        primary_value: primary.clone(),
        secondary_label: format!("{input_pretty} = {primary}"),
        kind: CalcKind::UnitConversion,
        color_rgb: None,
        copy_variants: vec![
            ("Copy Result", primary.clone()),
            ("Copy Number Only", formatted_num),
            (
                "Copy Full Conversion",
                format!("{input_pretty} = {primary}"),
            ),
        ],
    })
}

fn split_leading_number(s: &str) -> Option<(f64, &str)> {
    let bytes = s.as_bytes();
    let mut i = 0;
    if i < bytes.len() && (bytes[i] == b'-' || bytes[i] == b'+') {
        i += 1;
    }
    let mut has_digit = false;
    let mut seen_dot = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_digit() {
            has_digit = true;
            i += 1;
        } else if b == b'.' && !seen_dot {
            seen_dot = true;
            i += 1;
        } else if b == b',' {
            i += 1;
        } else {
            break;
        }
    }
    if !has_digit {
        return None;
    }
    let num_str = s[..i].replace(',', "");
    let val = num_str.parse::<f64>().ok()?;
    let unit = s[i..].trim();
    if unit.is_empty() {
        return None;
    }
    Some((val, unit))
}

// ---------------------------------------------------------------------------
// Percentage Math (`15% of 240`, `200 + 18%`, `50 is what % of 200`)
// ---------------------------------------------------------------------------

fn eval_percentage(q: &str) -> Option<CalcResult> {
    let lower = q.to_ascii_lowercase();

    // "<a> is what % of <b>" / "<a> is what percent of <b>"
    for pat in [" is what % of ", " is what percent of "] {
        if let Some((a_part, b_part)) = lower.split_once(pat)
            && let (Ok(a), Ok(b)) = (
                a_part.trim().parse::<f64>(),
                b_part.trim().trim_end_matches('?').trim().parse::<f64>(),
            )
        {
            if b.abs() < 1e-12 {
                return None;
            }
            let pct = (a / b) * 100.0;
            let num = format_number(pct);
            let val = format!("{num}%");
            return Some(CalcResult {
                input_label: q.to_string(),
                primary_value: val.clone(),
                secondary_label: format!("{a} / {b} = {val}"),
                kind: CalcKind::Percentage,
                color_rgb: None,
                copy_variants: vec![("Copy Result", val), ("Copy Number Only", num)],
            });
        }
    }

    // "<p>% of <n>"
    if let Some((p_part, n_part)) = lower.split_once("% of ")
        && let (Ok(p), Ok(n)) = (p_part.trim().parse::<f64>(), n_part.trim().parse::<f64>())
    {
        let res = (p / 100.0) * n;
        let val = format_number(res);
        return Some(CalcResult {
            input_label: q.to_string(),
            primary_value: val.clone(),
            secondary_label: format!("{p}% of {n} = {val}"),
            kind: CalcKind::Percentage,
            color_rgb: None,
            copy_variants: vec![
                ("Copy Result", val.clone()),
                ("Copy Expression & Result", format!("{q} = {val}")),
            ],
        });
    }

    // "<a> + <p>%" or "<a> - <p>%"
    if let Some(without_pct) = lower.strip_suffix('%') {
        let trimmed = without_pct.trim();
        for (op, sign) in [('+', 1.0f64), ('-', -1.0f64)] {
            if let Some((a_part, p_part)) = trimmed.rsplit_once(op)
                && !a_part.trim().is_empty()
                && !p_part.trim().is_empty()
                && let (Ok(a), Ok(p)) = (a_part.trim().parse::<f64>(), p_part.trim().parse::<f64>())
            {
                let delta = a * (p / 100.0);
                let res = a + sign * delta;
                let val = format_number(res);
                return Some(CalcResult {
                    input_label: q.to_string(),
                    primary_value: val.clone(),
                    secondary_label: format!(
                        "{} {op} {} ({p}%)",
                        format_number(a),
                        format_number(delta)
                    ),
                    kind: CalcKind::Percentage,
                    color_rgb: None,
                    copy_variants: vec![
                        ("Copy Result", val.clone()),
                        ("Copy Expression & Result", format!("{q} = {val}")),
                    ],
                });
            }
        }
    }

    None
}

// ---------------------------------------------------------------------------
// Recursive-Descent Math Evaluator (+ - * / % ^ (), functions, constants)
// ---------------------------------------------------------------------------

/// Pure-Rust recursive-descent arithmetic evaluator supporting `+ - * / % ^ ()`,
/// `sqrt`, `abs`, `sin`, `cos`, `tan`, `log`, `ln`, `round`, `floor`, `ceil`, `pi`, `e`.
/// Returns `None` for plain literals without any operator/paren/function/constant.
pub fn eval_math(input: &str) -> Option<String> {
    let trimmed = input.trim().trim_end_matches('=').trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let has_math_cue = trimmed
        .chars()
        .any(|c| matches!(c, '+' | '-' | '*' | '/' | '%' | '^' | '(' | ')' | '×' | '÷'))
        || lower == "pi"
        || lower.starts_with("sqrt(")
        || lower.starts_with("abs(")
        || lower.starts_with("sin(")
        || lower.starts_with("cos(")
        || lower.starts_with("tan(")
        || lower.starts_with("log(")
        || lower.starts_with("ln(")
        || lower.starts_with("round(")
        || lower.starts_with("floor(")
        || lower.starts_with("ceil(");
    if !has_math_cue {
        return None;
    }
    let normalized = trimmed.replace('×', "*").replace('÷', "/");
    let mut parser = MathParser::new(&normalized);
    let value = parser.parse_expr()?;
    parser.skip_ws();
    if !parser.is_eof() || !value.is_finite() {
        return None;
    }
    Some(format_number(value))
}

struct MathParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> MathParser<'a> {
    fn new(s: &'a str) -> Self {
        Self {
            bytes: s.as_bytes(),
            pos: 0,
        }
    }
    fn is_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }
    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }
    fn parse_expr(&mut self) -> Option<f64> {
        let mut lhs = self.parse_term()?;
        while let Some(op @ (b'+' | b'-')) = self.peek() {
            self.pos += 1;
            let rhs = self.parse_term()?;
            lhs = if op == b'+' { lhs + rhs } else { lhs - rhs };
        }
        Some(lhs)
    }
    fn parse_term(&mut self) -> Option<f64> {
        let mut lhs = self.parse_power()?;
        while let Some(op @ (b'*' | b'/' | b'%')) = self.peek() {
            self.pos += 1;
            let rhs = self.parse_power()?;
            lhs = match op {
                b'*' => lhs * rhs,
                b'/' => {
                    if rhs == 0.0 {
                        return None;
                    }
                    lhs / rhs
                }
                _ => {
                    if rhs == 0.0 {
                        return None;
                    }
                    lhs % rhs
                }
            };
        }
        Some(lhs)
    }
    fn parse_power(&mut self) -> Option<f64> {
        let base = self.parse_unary()?;
        if self.peek() == Some(b'^') {
            self.pos += 1;
            let exp = self.parse_power()?;
            return Some(base.powf(exp));
        }
        Some(base)
    }
    fn parse_unary(&mut self) -> Option<f64> {
        match self.peek()? {
            b'-' => {
                self.pos += 1;
                Some(-self.parse_unary()?)
            }
            b'+' => {
                self.pos += 1;
                self.parse_unary()
            }
            _ => self.parse_primary(),
        }
    }
    fn parse_primary(&mut self) -> Option<f64> {
        match self.peek()? {
            b'(' => {
                self.pos += 1;
                let v = self.parse_expr()?;
                if self.peek() != Some(b')') {
                    return None;
                }
                self.pos += 1;
                Some(v)
            }
            b'0'..=b'9' | b'.' => {
                let start = self.pos;
                let mut seen_dot = false;
                while self.pos < self.bytes.len() {
                    let b = self.bytes[self.pos];
                    if b.is_ascii_digit() {
                        self.pos += 1;
                    } else if b == b'.' && !seen_dot {
                        seen_dot = true;
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                let slice = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
                slice.parse::<f64>().ok()
            }
            b'a'..=b'z' | b'A'..=b'Z' => {
                let start = self.pos;
                while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_alphabetic() {
                    self.pos += 1;
                }
                let ident = std::str::from_utf8(&self.bytes[start..self.pos])
                    .ok()?
                    .to_ascii_lowercase();
                if self.peek() == Some(b'(') {
                    self.pos += 1;
                    let arg = self.parse_expr()?;
                    if self.peek() != Some(b')') {
                        return None;
                    }
                    self.pos += 1;
                    return match ident.as_str() {
                        "sqrt" => (arg >= 0.0).then(|| arg.sqrt()),
                        "abs" => Some(arg.abs()),
                        "sin" => Some(arg.sin()),
                        "cos" => Some(arg.cos()),
                        "tan" => Some(arg.tan()),
                        "log" => (arg > 0.0).then(|| arg.log10()),
                        "ln" => (arg > 0.0).then(|| arg.ln()),
                        "round" => Some(arg.round()),
                        "floor" => Some(arg.floor()),
                        "ceil" => Some(arg.ceil()),
                        _ => None,
                    };
                }
                match ident.as_str() {
                    "pi" => Some(std::f64::consts::PI),
                    "e" => Some(std::f64::consts::E),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

pub fn format_number(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 && v.abs() < 1e15 {
        format!("{}", v.round() as i64)
    } else {
        let s = format!("{v:.6}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn math_functions_and_constants_work() {
        assert_eq!(eval_math("sqrt(144)").as_deref(), Some("12"));
        assert_eq!(eval_math("abs(-42.5)").as_deref(), Some("42.5"));
        assert_eq!(eval_math("log(1000)").as_deref(), Some("3"));
        assert_eq!(eval_math("ln(e)").as_deref(), Some("1"));
        assert_eq!(
            eval_math("round(3.6) + floor(2.9) + ceil(1.1)").as_deref(),
            Some("8")
        );
        assert_eq!(eval_math("sin(0) + cos(0)").as_deref(), Some("1"));
        assert_eq!(eval_math("2026"), None);
    }

    #[test]
    fn percentage_queries_evaluate_cleanly() {
        let r1 = evaluate("15% of 240", None, &[], 1).unwrap();
        assert_eq!(r1.primary_value, "36");
        let r2 = evaluate("200 + 18%", None, &[], 1).unwrap();
        assert_eq!(r2.primary_value, "236");
        let r3 = evaluate("50 is what % of 200", None, &[], 1).unwrap();
        assert_eq!(r3.primary_value, "25%");
    }

    #[test]
    fn base_conversions_work() {
        assert_eq!(
            evaluate("0xff to dec", None, &[], 1).unwrap().primary_value,
            "255"
        );
        assert_eq!(
            evaluate("255 to hex", None, &[], 1).unwrap().primary_value,
            "0xFF"
        );
        assert_eq!(
            evaluate("42 to bin", None, &[], 1).unwrap().primary_value,
            "0b101010"
        );
        assert_eq!(
            evaluate("0b101010", None, &[], 1).unwrap().primary_value,
            "42"
        );
    }

    #[test]
    fn temperature_preview_works_without_a_destination() {
        assert_eq!(
            evaluate("10 f", None, &[], 1).unwrap().primary_value,
            "-12.22 °C"
        );
        assert_eq!(
            evaluate("0°C", None, &[], 1).unwrap().primary_value,
            "32 °F"
        );
        assert_eq!(
            evaluate("10 f to c", None, &[], 1).unwrap().primary_value,
            "-12.222222 °C"
        );
        assert!(eval_unit_conversion("10 km").is_none());
    }

    #[test]
    fn unit_conversions_cover_all_dimensions() {
        assert_eq!(
            evaluate("100 c to f", None, &[], 1).unwrap().primary_value,
            "212 °F"
        );
        assert_eq!(
            evaluate("1 km to m", None, &[], 1).unwrap().primary_value,
            "1000 m"
        );
        assert_eq!(
            evaluate("1 gib to mib", None, &[], 1)
                .unwrap()
                .primary_value,
            "1024 MiB"
        );
        assert_eq!(
            evaluate("2 h to min", None, &[], 1).unwrap().primary_value,
            "120 min"
        );
        assert_eq!(
            evaluate("1000 ml to l", None, &[], 1)
                .unwrap()
                .primary_value,
            "1 L"
        );
    }

    #[test]
    fn color_converter_parses_hex_rgb_and_hsl() {
        let r = evaluate("#ff5733", None, &[], 1).unwrap();
        assert_eq!(r.kind, CalcKind::Color);
        assert_eq!(r.color_rgb, Some([255, 87, 51]));
        assert_eq!(r.copy_variants.len(), 3);

        let r2 = evaluate("rgb(255, 87, 51)", None, &[], 1).unwrap();
        assert_eq!(r2.primary_value, "#FF5733");

        let r3 = evaluate("hsl(0, 100%, 50%)", None, &[], 1).unwrap();
        assert_eq!(r3.color_rgb, Some([255, 0, 0]));
    }

    #[test]
    fn utilities_and_dates_work() {
        let u = evaluate("uuid", None, &[], 42).unwrap();
        assert_eq!(u.primary_value.len(), 36);
        let p = evaluate("password 24", None, &[], 42).unwrap();
        assert_eq!(p.primary_value.len(), 24);
        let b64 = evaluate("b64 hello", None, &[], 1).unwrap();
        assert_eq!(b64.primary_value, "aGVsbG8=");
        let b64d = evaluate("b64d aGVsbG8=", None, &[], 1).unwrap();
        assert_eq!(b64d.primary_value, "hello");
        let slug = evaluate("slug Hello World 2026!", None, &[], 1).unwrap();
        assert_eq!(slug.primary_value, "hello-world-2026");
        let json = evaluate("json", Some(r#"{"a":1}"#), &[], 1).unwrap();
        assert!(json.primary_value.contains("\"a\": 1"));
        let ts = evaluate("1700000000", None, &[], 1).unwrap();
        assert_eq!(ts.primary_value, "2023-11-14T22:13:20Z");
        let tz = evaluate("time in tokyo", None, &[], 1).unwrap();
        assert_eq!(tz.kind, CalcKind::Timezone);
    }
}
