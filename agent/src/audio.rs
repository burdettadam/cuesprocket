use crate::hardware::{AudioOutput, HardwareError, HardwareResult};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioOutputConfig {
    pub enabled: bool,
    pub asset_dir: PathBuf,
    pub manifest_path: PathBuf,
    pub player: String,
}

#[derive(Debug, Clone, Deserialize)]
struct AudioManifest {
    #[serde(default)]
    assets: Vec<AudioAsset>,
}

#[derive(Debug, Clone, Deserialize)]
struct AudioAsset {
    id: String,
    #[serde(default)]
    local_path: Option<String>,
    #[serde(default)]
    path: Option<String>,
}

impl AudioManifest {
    fn load(path: &Path) -> HardwareResult<Self> {
        let json = fs::read_to_string(path).map_err(|error| {
            HardwareError::Driver(format!(
                "could not read audio manifest {}: {error}",
                path.display()
            ))
        })?;

        serde_json::from_str(&json).map_err(|error| {
            HardwareError::Driver(format!(
                "could not parse audio manifest {}: {error}",
                path.display()
            ))
        })
    }

    fn asset(&self, asset_id: &str) -> Option<&AudioAsset> {
        self.assets.iter().find(|asset| asset.id == asset_id)
    }
}

impl AudioAsset {
    fn relative_path(&self) -> HardwareResult<&str> {
        self.local_path
            .as_deref()
            .or(self.path.as_deref())
            .ok_or_else(|| {
                HardwareError::Driver(format!(
                    "audio asset {} does not define local_path",
                    self.id
                ))
            })
    }
}

pub struct ManifestAudioOutput {
    config: AudioOutputConfig,
    manifest: AudioManifest,
    current: Option<(std::sync::mpsc::Sender<()>, std::thread::JoinHandle<()>)>,
    current_asset_id: Option<String>,
    play_count: u64,
    last_error: Option<String>,
    worker_error: std::sync::Arc<std::sync::OnceLock<String>>,
}

impl ManifestAudioOutput {
    pub fn open(config: AudioOutputConfig) -> HardwareResult<Self> {
        let manifest = AudioManifest::load(&config.manifest_path)?;

        Ok(Self {
            config,
            manifest,
            current: None,
            current_asset_id: None,
            play_count: 0,
            last_error: None,
            worker_error: Default::default(),
        })
    }

    fn resolve_asset_path(&self, asset_id: &str) -> HardwareResult<PathBuf> {
        if !valid_asset_id(asset_id) {
            return Err(HardwareError::Driver(format!(
                "invalid audio asset id {asset_id:?}"
            )));
        }

        let asset = self
            .manifest
            .asset(asset_id)
            .ok_or_else(|| HardwareError::Driver(format!("unknown audio asset id {asset_id:?}")))?;
        let relative_path = asset.relative_path()?;

        if !safe_relative_path(relative_path) {
            return Err(HardwareError::Driver(format!(
                "audio asset {asset_id:?} path is not a safe relative path"
            )));
        }

        let candidate = self.config.asset_dir.join(relative_path);

        if !candidate.exists() {
            return Err(HardwareError::Driver(format!(
                "audio asset {asset_id:?} file is missing: {}",
                candidate.display()
            )));
        }

        let asset_dir = fs::canonicalize(&self.config.asset_dir).map_err(|error| {
            HardwareError::Driver(format!(
                "could not resolve audio asset dir {}: {error}",
                self.config.asset_dir.display()
            ))
        })?;
        let resolved = fs::canonicalize(&candidate).map_err(|error| {
            HardwareError::Driver(format!(
                "could not resolve audio asset {asset_id:?} path {}: {error}",
                candidate.display()
            ))
        })?;

        if !resolved.starts_with(&asset_dir) {
            return Err(HardwareError::Driver(format!(
                "audio asset {asset_id:?} resolves outside {}",
                asset_dir.display()
            )));
        }

        Ok(resolved)
    }

    fn reap_current(&mut self) {
        if self
            .current
            .as_ref()
            .is_some_and(|(_, worker)| worker.is_finished())
        {
            self.stop_current();
        }
    }

    fn stop_current(&mut self) {
        if let Some((stop, worker)) = self.current.take() {
            let _ = stop.send(());
            let _ = worker.join();
        }
        self.current_asset_id = None;
    }

    fn spawn_player(
        &self,
        asset_path: &Path,
        params: &BTreeMap<String, Value>,
    ) -> HardwareResult<Child> {
        let mut command = Command::new(&self.config.player);
        if player_is_mpg123(&self.config.player) {
            command.arg("-q");
            command.arg("-f");
            command.arg(mpg123_scale(params).to_string());
        }

        command
            .arg(asset_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| {
                HardwareError::Driver(format!(
                    "could not start audio player {} for {}: {error}",
                    self.config.player,
                    asset_path.display()
                ))
            })
    }
}

impl AudioOutput for ManifestAudioOutput {
    fn stop(&mut self) {
        self.stop_current();
    }

    fn play_asset(
        &mut self,
        asset_id: &str,
        params: &BTreeMap<String, Value>,
    ) -> HardwareResult<()> {
        self.reap_current();

        let stop_existing = params
            .get("stop_existing")
            .and_then(Value::as_bool)
            .unwrap_or(true);

        if self.current.is_some() && !stop_existing {
            return Err(HardwareError::Driver(
                "audio output is already playing and stop_existing=false".to_string(),
            ));
        }

        let asset_path = self.resolve_asset_path(asset_id).inspect_err(|err| {
            self.last_error = Some(err.to_string());
        })?;
        if stop_existing {
            self.stop_current();
        }
        let mut child = self.spawn_player(&asset_path, params).inspect_err(|err| {
            self.last_error = Some(err.to_string());
        })?;
        let (stop, receiver) = std::sync::mpsc::channel::<()>();
        let limit = params
            .get("duration_ms")
            .and_then(Value::as_u64)
            .filter(|ms| *ms > 0)
            .map(std::time::Duration::from_millis);
        let start = std::time::Instant::now();
        // Each worker owns its player. A stale deadline cannot kill a newer cue.
        self.worker_error = Default::default();
        let error = self.worker_error.clone();
        let worker = std::thread::spawn(move || {
            use std::sync::mpsc::RecvTimeoutError;
            use std::time::Duration;
            loop {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        if !status.success() {
                            let _ = error.set(format!("audio player exited with {status}"));
                        }
                        return;
                    }
                    Err(err) => {
                        let _ = error.set(format!("audio player status unavailable: {err}"));
                        let _ = child.kill();
                        let _ = child.wait();
                        return;
                    }
                    Ok(None) => {}
                }
                let poll = Duration::from_millis(50);
                let wait = limit.map_or(poll, |d| d.saturating_sub(start.elapsed()).min(poll));
                if wait.is_zero()
                    || !matches!(receiver.recv_timeout(wait), Err(RecvTimeoutError::Timeout))
                {
                    let _ = child.kill();
                    let _ = child.wait();
                    return;
                }
            }
        });

        self.play_count = self.play_count.saturating_add(1);
        self.current = Some((stop, worker));
        self.current_asset_id = Some(asset_id.to_string());
        self.last_error = None;
        Ok(())
    }

    fn health_snapshot(&self) -> Value {
        let playing = self
            .current
            .as_ref()
            .is_some_and(|(_, worker)| !worker.is_finished());
        json!({
            "configured": self.config.enabled,
            "connected": null,
            "playing": playing,
            "transport": if player_is_mpg123(&self.config.player) { "mpg123" } else { "process" },
            "worker_error": self.worker_error.get(),
            "asset_dir": self.config.asset_dir.display().to_string(),
            "manifest_path": self.config.manifest_path.display().to_string(),
            "player": self.config.player,
            "current_asset_id": self.current_asset_id.as_ref().filter(|_| playing),
            "play_count": self.play_count,
            "last_error": self.last_error,
            "fade_out_supported": false
        })
    }
}

impl Drop for ManifestAudioOutput {
    fn drop(&mut self) {
        self.stop_current();
    }
}

fn valid_asset_id(asset_id: &str) -> bool {
    !asset_id.is_empty()
        && asset_id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | ':'))
}

fn safe_relative_path(path: &str) -> bool {
    let path = Path::new(path);

    !path.is_absolute()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_) | Component::CurDir))
}

fn player_is_mpg123(player: &str) -> bool {
    Path::new(player)
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name == "mpg123")
}

fn mpg123_scale(params: &BTreeMap<String, Value>) -> u32 {
    let volume = params.get("volume").and_then(value_as_f64).unwrap_or(1.0);
    (volume.clamp(0.0, 1.0) * 32_768.0).round() as u32
}

fn value_as_f64(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(raw) => raw.trim().parse::<f64>().ok(),
        _value => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    #[cfg(unix)]
    fn nonzero_exit_is_reported_without_assuming_speaker_connectivity() {
        let temp = temp_dir("audio-exit");
        fs::create_dir_all(&temp).unwrap();
        fs::write(temp.join("input"), b"test").unwrap();
        let manifest_path = temp.join("manifest.json");
        fs::write(
            &manifest_path,
            json!({"assets": [{"id":"sample", "path":"input"}]}).to_string(),
        )
        .unwrap();
        let mut output = ManifestAudioOutput::open(AudioOutputConfig {
            enabled: true,
            asset_dir: temp.clone(),
            manifest_path,
            player: "/bin/false".into(),
        })
        .unwrap();
        output.play_asset("sample", &BTreeMap::new()).unwrap();
        let (_stop, worker) = output.current.take().unwrap();
        worker.join().unwrap();
        let health = output.health_snapshot();
        assert!(health["worker_error"].is_string());
        assert_eq!(health["playing"], false);
        assert!(health["connected"].is_null());
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn rejected_replacement_preserves_current_audio() {
        let (stop, rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let _ = rx.recv();
        });
        let mut output = ManifestAudioOutput {
            config: AudioOutputConfig {
                enabled: true,
                asset_dir: PathBuf::new(),
                manifest_path: PathBuf::new(),
                player: "unused".into(),
            },
            manifest: AudioManifest { assets: vec![] },
            current: Some((stop, worker)),
            current_asset_id: Some("live".into()),
            play_count: 1,
            last_error: None,
            worker_error: Default::default(),
        };
        assert!(output.play_asset("missing", &BTreeMap::new()).is_err());
        assert_eq!(output.health_snapshot()["current_asset_id"], "live");
        assert!(output.last_error.is_some());
        output.stop();
        assert_eq!(output.health_snapshot()["playing"], false);
    }

    #[test]
    fn resolves_only_manifest_approved_files_under_asset_dir() {
        let temp = temp_dir("audio-resolve");
        let audio_dir = temp.join("audio");
        fs::create_dir_all(&audio_dir).unwrap();
        fs::write(audio_dir.join("spark.mp3"), b"not-real-audio").unwrap();
        fs::write(
            audio_dir.join("manifest.json"),
            json!({
                "assets": [
                    {"id": "spark", "local_path": "spark.mp3"}
                ]
            })
            .to_string(),
        )
        .unwrap();

        let output = ManifestAudioOutput::open(AudioOutputConfig {
            enabled: true,
            asset_dir: audio_dir.clone(),
            manifest_path: audio_dir.join("manifest.json"),
            player: "mpg123".to_string(),
        })
        .unwrap();

        assert_eq!(
            output.resolve_asset_path("spark").unwrap(),
            fs::canonicalize(audio_dir.join("spark.mp3")).unwrap()
        );
        assert!(output.resolve_asset_path("missing").is_err());
        assert!(output.resolve_asset_path("../spark").is_err());

        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn rejects_manifest_path_traversal_even_when_file_exists() {
        let temp = temp_dir("audio-traversal");
        let audio_dir = temp.join("audio");
        fs::create_dir_all(&audio_dir).unwrap();
        fs::write(temp.join("outside.mp3"), b"not-real-audio").unwrap();
        fs::write(
            audio_dir.join("manifest.json"),
            json!({
                "assets": [
                    {"id": "outside", "local_path": "../outside.mp3"}
                ]
            })
            .to_string(),
        )
        .unwrap();

        let output = ManifestAudioOutput::open(AudioOutputConfig {
            enabled: true,
            asset_dir: audio_dir.clone(),
            manifest_path: audio_dir.join("manifest.json"),
            player: "mpg123".to_string(),
        })
        .unwrap();

        assert!(output.resolve_asset_path("outside").is_err());

        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn maps_volume_to_mpg123_scale() {
        let params = BTreeMap::from([("volume".to_string(), json!(0.5))]);
        assert_eq!(mpg123_scale(&params), 16_384);
    }

    fn temp_dir(label: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("cuesprocket-{label}-{unique}"))
    }
}
