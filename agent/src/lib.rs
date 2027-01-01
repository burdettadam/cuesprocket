//! Offline scene scheduling and device contracts. Optional drivers are feature-gated.
#[cfg(feature = "audio")]
pub mod audio;
#[cfg(feature = "radio")]
pub mod ble;
#[cfg(all(feature = "radio", target_os = "linux"))]
pub mod ble_linux;
#[cfg(all(feature = "ble", target_os = "linux"))]
pub mod catalog;
pub mod clock_sync;
#[cfg(feature = "ble")]
pub mod magicband;
pub mod player;
#[cfg(feature = "rfid")]
pub mod pn532;
pub mod runtime;
pub mod scene;
pub mod wire;

pub mod hardware {
    use serde_json::{json, Value};
    use std::{collections::BTreeMap, error::Error, fmt};

    pub type HardwareResult<T> = Result<T, HardwareError>;

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct BandScan {
        pub uid_hash: String,
        pub uid: Option<Vec<u8>>,
        pub atqa: Option<[u8; 2]>,
        pub sak: Option<u8>,
        pub ats: Option<Vec<u8>>,
        pub raw_target_data: Option<Vec<u8>>,
        pub tag_type: String,
        pub reader: String,
        pub scan_mono_ms: i64,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum HardwareError {
        MissingCommandField {
            command_type: String,
            field: &'static str,
        },
        UnsupportedCommand(String),
        Driver(String),
    }

    impl fmt::Display for HardwareError {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Self::MissingCommandField {
                    command_type,
                    field,
                } => write!(formatter, "{command_type} command is missing {field}"),
                Self::UnsupportedCommand(command_type) => {
                    write!(formatter, "unsupported hardware command {command_type}")
                }
                Self::Driver(message) => write!(formatter, "hardware driver error: {message}"),
            }
        }
    }

    impl Error for HardwareError {}

    pub trait BandScanner: Send {
        /// Forget presence once at show completion. Only a fresh read may emit a scan.
        fn rearm_after_scene(&mut self) {}

        fn poll_scan(&mut self, now_mono_ms: i64) -> HardwareResult<Option<BandScan>>;

        fn drain_pending_scans(
            &mut self,
            _now_mono_ms: i64,
            _limit: usize,
        ) -> HardwareResult<Vec<BandScan>> {
            Ok(Vec::new())
        }

        fn health_snapshot(&self) -> Value {
            json!({"status": "unknown"})
        }

        fn set_polling_enabled(&mut self, _enabled: bool, _reason: &str) -> HardwareResult<()> {
            Ok(())
        }
    }

    pub trait LedController: Send {
        fn run_effect(
            &mut self,
            zone: &str,
            effect: &str,
            params: &BTreeMap<String, Value>,
        ) -> HardwareResult<()>;

        fn health_snapshot(&self) -> Value {
            json!({"status": "unknown"})
        }
    }

    pub trait AudioOutput: Send {
        fn stop(&mut self) {}

        fn play_asset(
            &mut self,
            asset_id: &str,
            params: &BTreeMap<String, Value>,
        ) -> HardwareResult<()>;

        fn health_snapshot(&self) -> Value {
            json!({"status": "unknown"})
        }
    }

    pub trait BandEffectEmitter: Send {
        fn emit_effect(
            &mut self,
            effect: &str,
            params: &BTreeMap<String, Value>,
        ) -> HardwareResult<()>;

        fn health_snapshot(&self) -> Value {
            json!({"status": "unknown"})
        }
    }

    pub trait WirelessLedPowerController: Send {
        fn set_enabled(
            &mut self,
            enabled: bool,
            params: &BTreeMap<String, Value>,
        ) -> HardwareResult<()>;

        fn health_snapshot(&self) -> Value {
            json!({"status": "unknown"})
        }
    }
}
