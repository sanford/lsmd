//! The Markdown files under a directory, from mdplus, and what lsmd adds:
//! how their ages read, and where it keeps the index of their links.

pub use mdplus::folder::*;

use std::path::PathBuf;
use std::time::SystemTime;

/// `~/.lsmd/index/`: a file per directory browsed. It holds the titles and
/// links of every document browsed, so `~/.lsmd` is kept to its owner.
pub fn index_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    let lsmd = PathBuf::from(home).join(".lsmd");
    let dir = lsmd.join("index");
    std::fs::create_dir_all(&dir).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&lsmd, std::fs::Permissions::from_mode(0o700));
    }
    Some(dir)
}

/// "5m ago", "3d ago", ...: short enough for a column.
pub fn ago(time: Option<SystemTime>, now: SystemTime) -> String {
    let Some(secs) = time
        .and_then(|t| now.duration_since(t).ok())
        .map(|d| d.as_secs())
    else {
        return String::new();
    };
    const MIN: u64 = 60;
    const HOUR: u64 = 60 * MIN;
    const DAY: u64 = 24 * HOUR;
    match secs {
        s if s < MIN => "now".into(),
        s if s < HOUR => format!("{}m ago", s / MIN),
        s if s < DAY => format!("{}h ago", s / HOUR),
        s if s < 14 * DAY => format!("{}d ago", s / DAY),
        s if s < 60 * DAY => format!("{}w ago", s / (7 * DAY)),
        s if s < 365 * DAY => format!("{}mo ago", s / (30 * DAY)),
        s => format!("{}y ago", s / (365 * DAY)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn formats_ages() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(10_000_000);
        let ago_secs = |s| ago(Some(now - Duration::from_secs(s)), now);
        assert_eq!(ago_secs(5), "now");
        assert_eq!(ago_secs(300), "5m ago");
        assert_eq!(ago_secs(7200), "2h ago");
        assert_eq!(ago_secs(3 * 86400), "3d ago");
        assert_eq!(ago(None, now), "");
    }
}
