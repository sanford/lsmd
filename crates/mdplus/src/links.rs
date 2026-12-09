// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Links that point into the file system: what they name, and where.

use std::path::{Path, PathBuf};

/// The file part of a link that points into the file system rather than
/// the web: `docs/a b.md` for `docs/a%20b.md#usage`.
pub fn local_path(url: &str) -> Option<String> {
    let scheme = url.find(':').is_some_and(|i| {
        url[..i]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
            && i > 1
    });
    if scheme || url.starts_with("//") {
        return None;
    }
    let path = url.split(['#', '?']).next().unwrap_or("");
    Some(percent_decode(path))
}

/// The file a link's path (from [`local_path`]) points to, from a document
/// in `base`. A leading `/` means `site`, the top of the repository, as on
/// GitHub, rather than the top of the disk.
pub fn local_target(base: &Path, site: Option<&Path>, path: &str) -> PathBuf {
    match (path.strip_prefix('/'), site) {
        (Some(rest), Some(site)) => site.join(rest),
        _ => base.join(path),
    }
}

/// Decodes `%20` and friends. Invalid escapes are kept as they are.
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = s.get(i + 1..i + 3)
            && let Ok(b) = u8::from_str_radix(hex, 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_local_paths() {
        assert_eq!(
            local_path("docs/a%20b.md#x").as_deref(),
            Some("docs/a b.md")
        );
        assert_eq!(local_path("#top").as_deref(), Some(""));
        assert_eq!(local_path("https://x.io/a.md"), None);
        assert_eq!(local_path("mailto:me@x.io"), None);
        assert_eq!(local_path("C:/x.md").as_deref(), Some("C:/x.md"));
    }
}
