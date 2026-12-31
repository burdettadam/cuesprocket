//! Indexed local manifests and a bounded cache of verified, derived cues.
use crate::magicband::{wearable_track_with_layout, FrameLayout, TrackCue};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Deserialize, PartialEq, Eq)]
struct Item {
    id: String,
    slot: u64,
    duration_ms: u64,
    sha256: String,
}
type Stamp = (u64, u64, i64, i64, u64, Option<[u8; 32]>);
fn stamp(path: &Path) -> Option<Stamp> {
    let m = fs::metadata(path).ok()?;
    // Two writes can share the same inode, length and kernel clock tick.
    // Give recent files a content stamp until the timestamp is stable.
    // Switching to the metadata-only stamp deliberately invalidates once.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    let digest = if m.ctime().saturating_add(2) >= now.as_secs() as i64 {
        let mut hash = Sha256::new();
        std::io::copy(&mut fs::File::open(path).ok()?, &mut hash).ok()?;
        Some(hash.finalize().into())
    } else {
        None
    };
    Some((m.dev(), m.ino(), m.ctime(), m.ctime_nsec(), m.len(), digest))
}
#[derive(PartialEq)]
struct Key {
    slot: u64,
    stamp: Stamp,
    lead: i64,
    wake: u64,
}

const MAX_ENTRIES: usize = 64;
const MAX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Default, Clone, Copy, Debug)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub compiled: u64,
    /// Reserved cue storage in the cache, excluding external Arc owners.
    pub bytes: usize,
}

pub struct Catalog {
    layout: FrameLayout,
    priority: Vec<u64>,
    stats: CacheStats,
    budget: usize,
    root: PathBuf,
    manifests: Vec<(PathBuf, Option<Stamp>)>,
    items: HashMap<u64, Item>,
    entries: VecDeque<(Key, Arc<Vec<TrackCue>>)>,
}
impl Catalog {
    pub fn load(root: &Path, names: &[&str]) -> Option<Self> {
        Self::load_with_layout(root, names, FrameLayout::STANDARD)
    }
    pub fn load_with_layout(root: &Path, names: &[&str], layout: FrameLayout) -> Option<Self> {
        let mut priority = Vec::new();
        let mut items = HashMap::new();
        let mut manifests = Vec::new();
        for name in names {
            let path = root.join(name);
            let version = stamp(&path);
            if version.is_some() {
                let list: Vec<Item> = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
                for item in list {
                    if !valid_id(&item.id)
                        || !(1..=255).contains(&item.slot)
                        || !(500..=600000).contains(&item.duration_ms)
                    {
                        return None;
                    }
                    if let Some(old) = items.get(&item.slot) {
                        if old != &item {
                            return None;
                        }
                    } else {
                        priority.push(item.slot);
                        items.insert(item.slot, item);
                    }
                }
            }
            manifests.push((path, version));
        }
        let catalog = Self {
            layout,
            root: root.to_owned(),
            manifests,
            priority,
            stats: CacheStats::default(),
            budget: MAX_BYTES,
            items,
            entries: VecDeque::new(),
        };
        catalog.current(root).then_some(catalog)
    }
    pub fn current(&self, root: &Path) -> bool {
        self.root == root && self.manifests.iter().all(|(p, v)| stamp(p) == *v)
    }
    pub fn stats(&self) -> CacheStats {
        self.stats
    }
    /// The first manifest has priority. Visit in reverse so its first
    /// entries stay hot even when cue storage reaches the byte limit.
    pub fn prewarm(&mut self, lead: i64, wake: u64) {
        for i in (0..self.priority.len().min(MAX_ENTRIES)).rev() {
            let _ = self.compile(self.priority[i], lead, wake);
        }
    }
    pub fn get(
        &mut self,
        id: &str,
        slot: u64,
        duration: u64,
        lead: i64,
        wake: u64,
    ) -> Option<Arc<Vec<TrackCue>>> {
        let item = self.items.get(&slot)?;
        if id != item.id || duration != item.duration_ms || !self.current(&self.root) {
            return None;
        }
        self.compile(slot, lead, wake)
    }
    fn compile(&mut self, slot: u64, lead: i64, wake: u64) -> Option<Arc<Vec<TrackCue>>> {
        let item = self.items.get(&slot)?;
        let path = self.root.join(format!("{}.rgb", item.id));
        let key = Key {
            slot,
            stamp: stamp(&path)?,
            lead,
            wake,
        };
        if key.stamp.4 != self.layout.bytes(item.duration_ms)? as u64 {
            return None;
        }
        let result = if let Some(i) = self.entries.iter().position(|(k, _)| *k == key) {
            self.stats.hits += 1;
            let entry = self.entries.remove(i)?;
            let result = entry.1.clone();
            self.entries.push_front(entry);
            return Some(result);
        } else {
            self.stats.misses += 1;
            let bytes = fs::read(&path).ok()?;
            if format!("{:x}", Sha256::digest(&bytes)) != item.sha256
                || stamp(&path) != Some(key.stamp)
            {
                return None;
            }
            Arc::new(
                wearable_track_with_layout(self.layout, &bytes, item.duration_ms, lead, wake)
                    .ok()?,
            )
        };
        self.stats.compiled += 1;
        let bytes = result.capacity() * std::mem::size_of::<TrackCue>();
        if bytes <= self.budget {
            while self.entries.len() >= MAX_ENTRIES || self.stats.bytes + bytes > self.budget {
                let (_, old) = self.entries.pop_back()?;
                self.stats.bytes -= old.capacity() * std::mem::size_of::<TrackCue>();
            }
            self.entries.push_front((key, result.clone()));
            self.stats.bytes += bytes;
        }
        Some(result)
    }
}
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn verified_hits_reuse_cues_and_manifest_changes_invalidate() {
        let dir = std::env::temp_dir().join(format!("cue-index-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let frames = vec![22u8; 15 * 457];
        fs::write(dir.join("pulse.rgb"), &frames).unwrap();
        let row = serde_json::json!({"id":"pulse","slot":1,"duration_ms":1000,"sha256":format!("{:x}",Sha256::digest(&frames))});
        fs::write(dir.join("list.json"), serde_json::json!([row]).to_string()).unwrap();
        let lists = ["list.json", "extra.json"];
        let mut c = Catalog::load(&dir, &lists).unwrap();
        c.prewarm(0, 0);
        let first = c.entries[0].1.clone();
        let next = c.get("pulse", 1, 1000, 0, 0).unwrap();
        assert!(Arc::ptr_eq(&first, &next));
        assert_eq!(
            (c.stats().hits, c.stats().misses, c.stats().compiled),
            (1, 1, 1)
        );
        assert!(c.stats().bytes > 0);
        c.budget = c.stats().bytes;
        c.get("pulse", 1, 1000, 0, 1).unwrap();
        assert!(c.stats().bytes <= c.budget);
        assert_eq!(c.entries.len(), 1);
        c.budget = MAX_BYTES;
        c.get("pulse", 1, 1000, 0, 0).unwrap();
        for i in 1..=63 {
            c.get("pulse", 1, 1000, i, 0).unwrap();
        }
        c.get("pulse", 1, 1000, 0, 0).unwrap();
        c.get("pulse", 1, 1000, 64, 0).unwrap();
        assert_eq!(c.entries.len(), 64);
        assert!(!c.entries.iter().any(|(key, _)| key.lead == 1));
        let original = dir.join("pulse.rgb");
        fs::write(&original, vec![0; frames.len()]).unwrap();
        assert!(c.get("pulse", 1, 1000, 0, 0).is_none());
        let replacement = dir.join("staged");
        fs::write(&replacement, &frames).unwrap();
        fs::rename(replacement, original).unwrap();
        assert!(c.get("pulse", 1, 1000, 0, 0).is_some());
        fs::write(dir.join("extra.json"), "[]").unwrap();
        assert!(c.get("pulse", 1, 1000, 0, 0).is_none());
        fs::remove_dir_all(dir).unwrap();
    }
}
