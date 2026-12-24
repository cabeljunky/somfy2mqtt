//! Small helpers that reproduce Python semantics the original code relied on.

use std::net::{IpAddr, UdpSocket};

/// Python 3 `round()`: round half to even.
pub fn py_round(x: f64) -> i64 {
    let r = x.round();
    if (x - x.trunc()).abs() == 0.5 {
        // Exactly halfway: pick the even neighbour.
        let down = x.floor();
        let up = x.ceil();
        if (down as i64) % 2 == 0 {
            down as i64
        } else {
            up as i64
        }
    } else {
        r as i64
    }
}

/// Python `int(text, 0)` with the `int(text)` fallback used by the original
/// `ReadValue`: accepts `0x`/`0o`/`0b` prefixes, signs, underscores and
/// leading zeros.
pub fn parse_py_int(text: &str) -> Option<i64> {
    let s = text.trim().replace('_', "");
    let (negative, digits) = match s.strip_prefix('-') {
        Some(rest) => (true, rest.to_string()),
        None => (false, s.strip_prefix('+').unwrap_or(&s).to_string()),
    };
    let lower = digits.to_ascii_lowercase();
    let value = if let Some(hex) = lower.strip_prefix("0x") {
        i64::from_str_radix(hex, 16).ok()?
    } else if let Some(oct) = lower.strip_prefix("0o") {
        i64::from_str_radix(oct, 8).ok()?
    } else if let Some(bin) = lower.strip_prefix("0b") {
        i64::from_str_radix(bin, 2).ok()?
    } else {
        if lower.is_empty() || !lower.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        lower.parse::<i64>().ok()?
    };
    Some(if negative { -value } else { value })
}

/// Python `float(text)`.
pub fn parse_py_float(text: &str) -> Option<f64> {
    text.trim().replace('_', "").parse::<f64>().ok()
}

/// Python `int(float(text))`: truncates toward zero.
pub fn int_of_float(text: &str) -> Option<i64> {
    let f = parse_py_float(text)?;
    if f.is_finite() {
        Some(f.trunc() as i64)
    } else {
        None
    }
}

/// Python `int(shutterId, 16)` (accepts an optional `0x` prefix).
pub fn parse_hex_id(id: &str) -> Option<u32> {
    let s = id.trim();
    let s = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s);
    u32::from_str_radix(s, 16).ok()
}

/// `re.sub(r'[^a-z0-9]+', '_', text.lower()).strip('_')`
pub fn slugify(text: &str) -> String {
    let mut out = String::new();
    let mut in_gap = false;
    for c in text.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
            in_gap = false;
        } else if !in_gap {
            out.push('_');
            in_gap = true;
        }
    }
    out.trim_matches('_').to_string()
}

/// Python `str.title()`.
pub fn title_case(text: &str) -> String {
    let mut out = String::new();
    let mut prev_cased = false;
    for c in text.chars() {
        if c.is_alphabetic() {
            if prev_cased {
                out.extend(c.to_lowercase());
            } else {
                out.extend(c.to_uppercase());
            }
            prev_cased = true;
        } else {
            out.push(c);
            prev_cased = false;
        }
    }
    out
}

/// The local IP address used to reach the network (no packet is sent: a UDP
/// `connect` only selects the route).
pub fn local_ip() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect(("8.8.8.8", 53)).ok()?;
    socket.local_addr().ok().map(|a| a.ip())
}

/// RFC 1123 date as produced by Python's `email.utils.formatdate(usegmt=True)`.
pub fn http_date() -> String {
    chrono::Utc::now().format("%a, %d %b %Y %H:%M:%S GMT").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_half_even_like_python() {
        assert_eq!(py_round(2.5), 2);
        assert_eq!(py_round(3.5), 4);
        assert_eq!(py_round(-2.5), -2);
        assert_eq!(py_round(2.4999), 2);
        assert_eq!(py_round(29.6), 30);
    }

    #[test]
    fn python_int_parsing() {
        assert_eq!(parse_py_int("0x279620"), Some(0x279620));
        assert_eq!(parse_py_int(" 42 "), Some(42));
        assert_eq!(parse_py_int("010"), Some(10));
        assert_eq!(parse_py_int("-7"), Some(-7));
        assert_eq!(parse_py_int("0b101"), Some(5));
        assert_eq!(parse_py_int("None"), None);
        assert_eq!(parse_py_int("1.5"), None);
    }

    #[test]
    fn int_of_float_truncates() {
        assert_eq!(int_of_float("12.9"), Some(12));
        assert_eq!(int_of_float(" 20"), Some(20));
        assert_eq!(int_of_float("abc"), None);
    }

    #[test]
    fn slug_and_title() {
        assert_eq!(slugify("somfy-mqtt-bridge"), "somfy_mqtt_bridge");
        assert_eq!(slugify("  Living Room #2 "), "living_room_2");
        assert_eq!(title_case("living room"), "Living Room");
        assert_eq!(title_case("KITCHEN west"), "Kitchen West");
    }
}
