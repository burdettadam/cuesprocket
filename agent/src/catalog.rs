//! Indexed local manifests and a bounded cache of verified, derived cues.
use crate::magicband::{wearable_track, TrackCue};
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
type Stamp = (u64, u64, i64, i64, u64);
fn stamp(path: &Path) -> Option<Stamp> {
    let m = fs::metadata(path).ok()?;
    Some((m.dev(), m.ino(), m.ctime(), m.ctime_nsec(), m.len()))
}
#[derive(PartialEq)]
struct Key {
    slot: u64,
    stamp: Stamp,
    lead: i64,
    wake: u64,
}

pub struct Catalog {
    root: PathBuf,
    manifests: Vec<(PathBuf, Option<Stamp>)>,
    items: HashMap<u64, Item>,
    entries: VecDeque<(Key, Arc<Vec<TrackCue>>)>,
}
impl Catalog {
    pub fn load(root: &Path, names: &[&str]) -> Option<Self> {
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
                        items.insert(item.slot, item);
                    }
                }
            }
            manifests.push((path, version));
        }
        let catalog = Self {
            root: root.to_owned(),
            manifests,
            items,
            entries: VecDeque::new(),
        };
        catalog.current(root).then_some(catalog)
    }
    pub fn current(&self, root: &Path) -> bool {
        self.root == root && self.manifests.iter().all(|(p, v)| stamp(p) == *v)
    }
    pub fn prewarm(&mut self, lead: i64, wake: u64) {
        let slots: Vec<_> = self.items.keys().copied().take(64).collect();
        for slot in slots {
            let _ = self.compile(slot, lead, wake);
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
        if key.stamp.4 != (item.duration_ms * 15).div_ceil(1000) * 457 {
            return None;
        }
        let result = if let Some(i) = self.entries.iter().position(|(k, _)| *k == key) {
            self.entries.remove(i)?.1
        } else {
            let bytes = fs::read(&path).ok()?;
            if format!("{:x}", Sha256::digest(&bytes)) != item.sha256
                || stamp(&path) != Some(key.stamp)
            {
                return None;
            }
            Arc::new(wearable_track(&bytes, item.duration_ms, lead, wake).ok()?)
        };
        self.entries.push_front((key, result.clone()));
        self.entries.truncate(64);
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
        for i in 1..=63 {
            c.get("pulse", 1, 1000, i, 0).unwrap();
        }
        c.get("pulse", 1, 1000, 0, 0).unwrap();
        c.get("pulse", 1, 1000, 64, 0).unwrap();
        assert_eq!(c.entries.len(), 64);
        assert!(!c.entries.iter().any(|(key, _)| key.lead == 1));
        fs::write(dir.join("extra.json"), "[]").unwrap();
        assert!(c.get("pulse", 1, 1000, 0, 0).is_none());
        fs::remove_dir_all(dir).unwrap();
    }
}
