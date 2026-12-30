//! Addresses that hold what they are the address of: `data:image/png;base64,…`.
use alloc::string::String;
use alloc::vec::Vec;

/// Its kind and its bytes.
pub fn read(address: &str) -> Option<(String, Vec<u8>)> {
    let start = address.get(..5).filter(|start| start.eq_ignore_ascii_case("data:"))?;
    let (head, body) = address[start.len()..].split_once(',')?;
    let body = percent(body);
    let (kind, base64) = match head.len().checked_sub(7).and_then(|at| head.split_at_checked(at)) {
        Some((kind, end)) if end.eq_ignore_ascii_case(";base64") => (kind, true),
        _ => (head, false),
    };
    let bytes = if base64 { sixty_four(&body)? } else { body };
    Some((if kind.is_empty() { "text/plain".into() } else { kind.to_ascii_lowercase() }, bytes))
}

/// The bytes that `%41` and the like stand for.
pub fn percent(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let digit = |at: usize| bytes.get(at).and_then(|b| char::from(*b).to_digit(16)).map(|digit| digit as u8);
    let (mut out, mut at) = (Vec::with_capacity(bytes.len()), 0);
    while let Some(&b) = bytes.get(at) {
        match (b, digit(at + 1), digit(at + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push(high << 4 | low);
                at += 3;
            }
            _ => {
                out.push(b);
                at += 1;
            }
        }
    }
    out
}

pub(crate) fn sixty_four(text: &[u8]) -> Option<Vec<u8>> {
    let (mut out, mut held, mut bits) = (Vec::with_capacity(text.len() * 3 / 4), 0u32, 0);
    let mut over = false;
    for &b in text.iter().filter(|b| !b.is_ascii_whitespace()) {
        let value = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => {
                over = true;
                continue;
            }
            _ => return None,
        };
        if over {
            return None;
        }
        held = held << 6 | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((held >> bits) as u8);
            held &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_in_an_address_is_read() {
        assert_eq!(read("data:image/PNG;base64,AAEC/w=="), Some(("image/png".into(), [0, 1, 2, 255].into())));
        assert_eq!(read("DATA:,a%20b%zz%"), Some(("text/plain".into(), b"a b%zz%".to_vec())));
        assert_eq!(read("data:text/html;charset=utf-8,<b>"), Some(("text/html;charset=utf-8".into(), b"<b>".to_vec())));
        for wrong in ["", "data:", "http:,a", "data:;base64,A*", "data:;base64,AA=A", "çata:,"] {
            assert_eq!(read(wrong), None, "{wrong}");
        }
    }
}
