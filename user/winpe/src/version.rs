//! What a file says of its version (VS_VERSIONINFO): blocks in blocks, each
//! with its length, its value's length, whether that is text, and its name.

/// Where a value is in the record, and its length: in letters if it is text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Value {
    pub at: usize,
    pub length: usize,
    pub text: bool,
}
struct Block {
    end: usize,
    value: Value,
    inside: usize,
}
fn half(from: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(from.get(at..at.checked_add(2)?)?.try_into().ok()?).into())
}
fn block(from: &[u8], at: usize, end: usize) -> Option<(Block, usize)> {
    let long = half(from, at)?;
    let stop = at.checked_add(long).filter(|&e| long >= 6 && e <= end)?;
    let (length, text) = (half(from, at + 2)?, half(from, at + 4)? == 1);
    let mut name = at + 6;
    while name < stop && half(from, name)? != 0 {
        name += 2;
    }
    let value = (name + 2).next_multiple_of(4);
    let bytes = if text { 2 * length } else { length };
    // Some files say the length of texts in bytes.
    let bytes = bytes.min(stop.saturating_sub(value));
    let inside = (value + bytes).next_multiple_of(4);
    Some((Block { end: stop, value: Value { at: value.min(stop), length: if text { bytes / 2 } else { bytes }, text }, inside }, name))
}
/// `\` is what is fixed; `\StringFileInfo\041f04b0\ProductName` is a text.
pub fn find(from: &[u8], path: &str) -> Option<Value> {
    let (mut now, _) = block(from, 0, from.len())?;
    for part in path.split(['\\', '/']).filter(|p| !p.is_empty()) {
        let mut at = now.inside;
        now = loop {
            let (next, name_end) = block(from, at, now.end)?;
            let name = from.get(at + 6..name_end)?.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]]));
            if char::decode_utf16(name).map(|c| c.unwrap_or('\u{fffd}').to_ascii_lowercase()).eq(part.chars().map(|c| c.to_ascii_lowercase())) {
                break next;
            }
            at = next.end.next_multiple_of(4);
        };
    }
    Some(now.value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    fn made(name: &str, value: &[u8], text: bool, inside: &[Vec<u8>]) -> Vec<u8> {
        let mut all = Vec::from([0, 0]);
        all.extend((if text { value.len() / 2 } else { value.len() } as u16).to_le_bytes());
        all.extend(u16::from(text).to_le_bytes());
        all.extend(name.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
        let pad = |all: &mut Vec<u8>| all.resize(all.len().next_multiple_of(4), 0);
        pad(&mut all);
        all.extend(value);
        for one in inside {
            pad(&mut all);
            all.extend(one);
        }
        let length = all.len() as u16;
        all[..2].copy_from_slice(&length.to_le_bytes());
        all
    }
    fn letters(text: &str) -> Vec<u8> {
        text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn values_are_found_by_their_path() {
        let strings = made("041f04b0", &[], true, &[made("Company", &letters("Kurt"), true, &[]), made("ProductName", &letters("Örnek"), true, &[])]);
        let all = made("VS_VERSION_INFO", &[7; 52], false, &[
            made("StringFileInfo", &[], true, &[strings]),
            made("VarFileInfo", &[], true, &[made("Translation", &[0x1f, 4, 0xb0, 4], false, &[])]),
        ]);
        let fixed = find(&all, "\\").unwrap();
        assert_eq!((fixed.length, &all[fixed.at..fixed.at + 52]), (52, &[7; 52][..]));
        let name = find(&all, "\\StringFileInfo\\041F04B0\\productname").unwrap();
        assert_eq!((name.length, name.text), (6, true));
        assert_eq!(all[name.at..name.at + 12], letters("Örnek"));
        let languages = find(&all, "\\VarFileInfo\\Translation").unwrap();
        assert_eq!(all[languages.at..languages.at + languages.length], [0x1f, 4, 0xb0, 4]);
        assert_eq!(find(&all, "\\StringFileInfo\\041f04b0\\Comments"), None);
        // Nothing that is cut off or senseless is followed.
        for cut in 0..all.len() {
            assert!(find(&all[..cut], "\\StringFileInfo\\041f04b0\\ProductName").is_none());
        }
        for n in 0..all.len() {
            let mut bad = all.clone();
            bad[n] ^= 0xff;
            if let Some(v) = find(&bad, "\\StringFileInfo\\041f04b0\\ProductName") {
                assert!(v.at + if v.text { 2 * v.length } else { v.length } <= bad.len());
            }
        }
    }
}
