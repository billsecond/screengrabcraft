//! The other recordings a video uses: tracks of a video can play from recordings besides its
//! own (another take, more recorded later, another screen), each kept by where its file is.
//!
//! The video's own recording is source 0; every other one has a number of its own from 1 up,
//! kept for good, and a path: from the video's own folder where the file is in it or under it
//! (so the two move together), else whole. The host reads them (the engine and this crate do no
//! I/O); one it couldn't read is left out of [`Sources`]' read ones, and its tracks are black and
//! silent until it's found.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::recording::Recording;

/// The most other recordings a video uses.
pub const MAX_SOURCES: usize = 32;
/// The longest path kept for one (characters).
const MAX_PATH: usize = 4096;

/// Another recording a video uses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    /// Its number: 1 and up (0 is the video's own recording), kept for good.
    pub id: u32,
    /// Its file: from the video's own folder where it's in it or under it, else whole.
    pub path: String,
}

/// The other recordings a video uses (only their numbers and paths are saved), and those the
/// host has read.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(from = "Vec<Source>", into = "Vec<Source>")]
pub struct Sources {
    list: Vec<Source>,
    read: BTreeMap<u32, Arc<Recording>>,
}

impl From<Vec<Source>> for Sources {
    fn from(list: Vec<Source>) -> Sources {
        Sources { list, read: BTreeMap::new() }
    }
}

impl From<Sources> for Vec<Source> {
    fn from(s: Sources) -> Vec<Source> {
        s.list
    }
}

/// Two are the same when they list the same recordings (whether they're read is the host's).
impl PartialEq for Sources {
    fn eq(&self, other: &Sources) -> bool {
        self.list == other.list
    }
}

impl std::fmt::Debug for Sources {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sources").field("list", &self.list).field("read", &self.read.keys().collect::<Vec<_>>()).finish()
    }
}

/// A path as it's kept: one line, not too long; none if it's empty.
pub(crate) fn clean_path(path: &str) -> Option<String> {
    let s: String = path.chars().filter(|c| !c.is_control()).take(MAX_PATH).collect();
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

impl Sources {
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Every one, in the order they were added.
    pub fn list(&self) -> &[Source] {
        &self.list
    }

    pub fn get(&self, id: u32) -> Option<&Source> {
        self.list.iter().find(|s| s.id == id)
    }

    /// The recording numbered `id`, if the host has read it.
    pub fn recording(&self, id: u32) -> Option<&Arc<Recording>> {
        self.read.get(&id)
    }

    /// Those listed but not read (missing, or not read yet).
    pub fn unread(&self) -> Vec<&Source> {
        self.list.iter().filter(|s| !self.read.contains_key(&s.id)).collect()
    }

    /// The recording numbered `id`, read by the host; not listed: nothing happens.
    pub fn attach(&mut self, id: u32, rec: Arc<Recording>) -> bool {
        if self.get(id).is_none() {
            return false;
        }
        self.read.insert(id, rec);
        true
    }

    /// Another recording added: its number.
    pub(crate) fn add(&mut self, path: &str, rec: Arc<Recording>) -> Option<u32> {
        if self.list.len() >= MAX_SOURCES {
            return None;
        }
        let path = clean_path(path)?;
        let id = self.list.iter().map(|s| s.id).max().unwrap_or(0).checked_add(1)?;
        self.list.push(Source { id, path });
        self.read.insert(id, rec);
        Some(id)
    }

    /// As read from a file: numbered 1 and up, each once, paths clean, not too many. What was
    /// read before is kept for those still listed.
    pub(crate) fn checked(self) -> Sources {
        let mut list: Vec<Source> = Vec::new();
        for s in self.list.into_iter().take(MAX_SOURCES * 4) {
            if s.id == 0 || list.iter().any(|k| k.id == s.id) || list.len() >= MAX_SOURCES {
                continue;
            }
            if let Some(path) = clean_path(&s.path) {
                list.push(Source { id: s.id, path });
            }
        }
        let read = self.read.into_iter().filter(|(id, _)| list.iter().any(|s| s.id == *id)).collect();
        Sources { list, read }
    }

    /// Its name for people: its file's name without the folder or `.sgvideo`.
    pub fn name(&self, id: u32) -> Option<String> {
        self.get(id).map(|s| file_stem(&s.path))
    }
}

/// A path's last part, without its extension.
pub fn file_stem(path: &str) -> String {
    let last = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let stem = match last.rsplit_once('.') {
        Some((a, _)) if !a.is_empty() => a,
        _ => last,
    };
    stem.chars().take(80).collect()
}

/// Whether a path is whole: from a drive, a share or the root.
fn is_whole(p: &str) -> bool {
    let b = p.as_bytes();
    p.starts_with('/') || p.starts_with('\\') || (b.len() >= 2 && b.get(1) == Some(&b':') && b.first().is_some_and(u8::is_ascii_alphabetic))
}

/// The folder a file is in (with no `/` or `\` at its end), if it has one.
fn folder_of(path: &str) -> Option<&str> {
    path.rfind(['/', '\\']).map(|i| path.get(..i).unwrap_or(""))
}

/// Where a recording added to a video is kept: from the video's own folder where the file is in
/// it or under it, else its whole path. (`project` is the video's own file.)
pub fn stored_path(project: Option<&str>, file: &str) -> String {
    let norm = |p: &str| p.replace('\\', "/");
    let Some(dir) = project.and_then(folder_of).filter(|d| !d.is_empty()) else { return file.to_string() };
    let (dir, f) = (norm(dir), norm(file));
    let prefix = format!("{}/", dir.trim_end_matches('/'));
    // Windows' paths are the same whatever the case of their letters.
    let windows = dir.as_bytes().get(1) == Some(&b':');
    let under = if windows { f.to_lowercase().starts_with(&prefix.to_lowercase()) } else { f.starts_with(&prefix) };
    match f.get(prefix.len()..) {
        Some(rest) if under && !rest.is_empty() => rest.to_string(),
        _ => file.to_string(),
    }
}

/// Where a recording kept as `stored` is: from the video's own folder if it was kept so, else as
/// it is.
pub fn resolved_path(project: Option<&str>, stored: &str) -> String {
    if is_whole(stored) {
        return stored.to_string();
    }
    match project.and_then(folder_of).filter(|d| !d.is_empty()) {
        Some(dir) => {
            let sep = if dir.contains('\\') && !dir.contains('/') { "\\" } else { "/" };
            let rest = if sep == "\\" { stored.replace('/', "\\") } else { stored.to_string() };
            format!("{dir}{sep}{rest}")
        }
        None => stored.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recording_beside_the_video_is_kept_by_its_name_and_found_again_there() {
        let project = Some("C:/Captures/Week.sgvideo");
        assert_eq!(stored_path(project, "C:/Captures/Take 2.sgvideo"), "Take 2.sgvideo");
        assert_eq!(stored_path(project, "c:\\captures\\more\\Take 3.sgvideo"), "more/Take 3.sgvideo");
        assert_eq!(stored_path(project, "D:/Elsewhere/Take.sgvideo"), "D:/Elsewhere/Take.sgvideo");
        assert_eq!(stored_path(None, "D:/Elsewhere/Take.sgvideo"), "D:/Elsewhere/Take.sgvideo");
        assert_eq!(stored_path(Some("/home/a/v.sgvideo"), "/home/a/b/t.sgvideo"), "b/t.sgvideo");
        assert_eq!(resolved_path(project, "Take 2.sgvideo"), "C:/Captures/Take 2.sgvideo");
        assert_eq!(resolved_path(Some("C:\\Captures\\Week.sgvideo"), "more/Take 3.sgvideo"), "C:\\Captures\\more\\Take 3.sgvideo");
        assert_eq!(resolved_path(project, "D:/Elsewhere/Take.sgvideo"), "D:/Elsewhere/Take.sgvideo");
        assert_eq!(resolved_path(project, "\\\\share\\Take.sgvideo"), "\\\\share\\Take.sgvideo");
        assert_eq!(resolved_path(None, "Take.sgvideo"), "Take.sgvideo");
        assert_eq!(file_stem("C:/Captures/Take 2.sgvideo"), "Take 2");
        assert_eq!(file_stem("noext"), "noext");
        assert_eq!(file_stem(".hidden"), ".hidden");
    }

    #[test]
    fn sources_read_from_a_file_are_numbered_once_and_clean() {
        let junk = vec![
            Source { id: 0, path: "own.sgvideo".into() },
            Source { id: 3, path: "  a.sgvideo\n".into() },
            Source { id: 3, path: "b.sgvideo".into() },
            Source { id: 9, path: "   ".into() },
            Source { id: u32::MAX, path: "x".repeat(10_000) },
        ];
        let s = Sources::from(junk).checked();
        assert_eq!(s.list().iter().map(|s| s.id).collect::<Vec<_>>(), vec![3, u32::MAX]);
        assert_eq!(s.list()[0].path, "a.sgvideo");
        assert_eq!(s.list()[1].path.chars().count(), MAX_PATH);
        // Saved as a plain list; read back the same, none of them read.
        let json = serde_json::to_value(&s).unwrap();
        assert!(json.is_array());
        let back: Sources = serde_json::from_value(json).unwrap();
        assert_eq!(back, s);
        assert_eq!(back.unread().len(), 2);
        // Numbered past the largest: none past u32::MAX.
        let mut full = s;
        assert!(full.add("c.sgvideo", Arc::new(blank())).is_none());
    }

    fn blank() -> Recording {
        Recording::open(Box::new(crate::recording::blank(16, 16, 10, 1_000_000, "").unwrap())).unwrap()
    }

    #[test]
    fn at_most_so_many_are_added() {
        let mut s = Sources::default();
        for k in 0..MAX_SOURCES {
            assert_eq!(s.add(&format!("t{k}.sgvideo"), Arc::new(blank())), Some(k as u32 + 1));
        }
        assert!(s.add("one more.sgvideo", Arc::new(blank())).is_none());
        assert!(s.unread().is_empty());
        assert!(!s.attach(999, Arc::new(blank())), "only one listed is read");
    }
}
