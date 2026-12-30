//! Canonical paths shared by WolfFS-backed VFS descriptors and desktop
//! file calls. The mount prefix is a complete component, not a substring.
//! No normalization of dot segments, empty components or characters: a
//! component is what a WolfFS name may be (`unicode_text::may_name`).

pub const WOLF_NAME_BYTES: usize = 255;
pub const WOLF_DEPTH: usize = 32;
/// The longest path: less than so many of the longest names (ADR-0564).
pub const WOLF_PATH_BYTES: usize = 1023;

pub fn wolf_relative(path: &str) -> Option<&str> {
    if path.is_empty() || path.len() > WOLF_PATH_BYTES { return None; }
    let mut depth = 0;
    for component in path.split('/') {
        depth += 1;
        if depth > WOLF_DEPTH || component.is_empty() || component.len() > WOLF_NAME_BYTES
            || component == "." || component == ".."
            || !crate::unicode_text::may_name(component)
        {
            return None;
        }
    }
    Some(path)
}

/// Desktop's existing ABI accepts either a root-relative name or one
/// leading slash. It must converge to the identical canonical backend name.
pub fn wolf_desktop_path(path: &str) -> Option<&str> {
    wolf_relative(path.strip_prefix('/').unwrap_or(path))
}

pub fn wolf_mounted_path<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    if !prefix.starts_with('/') || !prefix.ends_with('/') { return None; }
    wolf_relative(path.strip_prefix(prefix)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_and_mounted_names_resolve_identically() {
        for path in ["notes", "docs/plan.txt", "folder with space/hello", "a/b/c/d/e/f/g/h", "belgeler/ölçüm.txt", "文書/日本語"] {
            assert_eq!(wolf_relative(path), Some(path));
            assert_eq!(wolf_desktop_path(&std::format!("/{path}")), Some(path));
            assert_eq!(wolf_mounted_path(&std::format!("/data/{path}"), "/data/"), Some(path));
        }
        assert_eq!(wolf_mounted_path("/database/notes", "/data/"), None);
        assert_eq!(wolf_mounted_path("/data", "/data/"), None);
        assert_eq!(wolf_mounted_path("/data/", "/data/"), None);
    }

    #[test]
    fn ambiguous_names_and_limit_violations_are_refused_before_lookup() {
        for path in ["", ".", "..", "a/../b", "a//b", "a/", "a/b/c/d/e/f/g/h/i/a/b/c/d/e/f/g/h/i/a/b/c/d/e/f/g/h/i/a/b/c/d/e/f",
            "a\0b", "a\nb", "e\u{301}", "a/\u{202e}txt", "a/.", "/a", &"日本語".repeat(29)] {
            assert_eq!(wolf_relative(path), None, "{path:?}");
            assert_eq!(wolf_mounted_path(&std::format!("/data/{path}"), "/data/"), None);
        }
        let max = std::vec!["x".repeat(WOLF_NAME_BYTES); 4].join("/");
        assert_eq!(max.len(), WOLF_PATH_BYTES);
        assert_eq!(wolf_relative(&max), Some(max.as_str()));
        assert_eq!(wolf_relative(&max.replacen('x', "x/", 1)), None);
        let deep = std::vec!["d"; WOLF_DEPTH].join("/");
        assert_eq!((wolf_relative(&deep), wolf_relative(&std::format!("{deep}/d"))), (Some(deep.as_str()), None));
        assert_eq!(wolf_relative(&"x".repeat(WOLF_NAME_BYTES+1)), None);
        assert_eq!(wolf_desktop_path("//data/a"), None);
    }
}
