use std::collections::BTreeMap;

use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    pub scene_instance_id: String,
    pub start_at_server_ms: i64,
    pub duration_ms: u64,
    pub commands: Vec<SceneCommand>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SceneCommand {
    pub at_ms: u64,
    pub command_type: String,
    pub zone: Option<String>,
    pub effect: Option<String>,
    pub asset_id: Option<String>,
    pub params: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LedLeaseConfig {
    pub default_lease_ms: u64,
    pub min_lease_ms: u64,
    pub max_lease_ms: u64,
}

impl Default for LedLeaseConfig {
    fn default() -> Self {
        Self {
            default_lease_ms: 5_000,
            min_lease_ms: 250,
            max_lease_ms: 15_000,
        }
    }
}

impl Scene {
    pub fn from_payload(payload: &Value) -> Result<Self, SceneParseError> {
        let commands = payload
            .get("commands")
            .ok_or(SceneParseError::MissingField("commands"))?
            .as_array()
            .ok_or(SceneParseError::InvalidField("commands"))?
            .iter()
            .map(SceneCommand::from_payload)
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Self {
            scene_instance_id: required_string(payload, "scene_instance_id")?,
            start_at_server_ms: required_i64(payload, "start_at_server_ms")?,
            duration_ms: required_u64(payload, "duration_ms")?,
            commands,
        })
    }
}

impl SceneCommand {
    fn from_payload(payload: &Value) -> Result<Self, SceneParseError> {
        let params = match payload.get("params") {
            None | Some(Value::Null) => BTreeMap::new(),
            Some(Value::Object(map)) => map.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            _ => return Err(SceneParseError::InvalidField("params")),
        };
        Ok(Self {
            at_ms: required_u64(payload, "at_ms")?,
            command_type: required_string(payload, "type")?,
            zone: optional_string(payload, "zone")?,
            effect: optional_string(payload, "effect")?,
            asset_id: optional_string(payload, "asset_id")?,
            params,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SceneParseError {
    MissingField(&'static str),
    InvalidField(&'static str),
}

impl std::fmt::Display for SceneParseError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingField(field) => write!(formatter, "missing scene field {field}"),
            Self::InvalidField(field) => write!(formatter, "invalid scene field {field}"),
        }
    }
}

impl std::error::Error for SceneParseError {}

fn required_string(payload: &Value, field: &'static str) -> Result<String, SceneParseError> {
    payload
        .get(field)
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .ok_or_else(|| {
            if payload.get(field).is_some() {
                SceneParseError::InvalidField(field)
            } else {
                SceneParseError::MissingField(field)
            }
        })
}

fn optional_string(
    payload: &Value,
    field: &'static str,
) -> Result<Option<String>, SceneParseError> {
    match payload.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        _ => Err(SceneParseError::InvalidField(field)),
    }
}

fn required_i64(payload: &Value, field: &'static str) -> Result<i64, SceneParseError> {
    payload.get(field).and_then(Value::as_i64).ok_or_else(|| {
        if payload.get(field).is_some() {
            SceneParseError::InvalidField(field)
        } else {
            SceneParseError::MissingField(field)
        }
    })
}

fn required_u64(payload: &Value, field: &'static str) -> Result<u64, SceneParseError> {
    payload.get(field).and_then(Value::as_u64).ok_or_else(|| {
        if payload.get(field).is_some() {
            SceneParseError::InvalidField(field)
        } else {
            SceneParseError::MissingField(field)
        }
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScheduledCommand {
    pub run_at_local_mono_ms: i64,
    pub command: SceneCommand,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SceneScheduleError {
    InvalidTiming,
    ArrivedLate {
        now_mono_ms: i64,
        latest_safe_start_mono_ms: i64,
    },
}

pub fn queue_commands(
    scene: &Scene,
    server_offset_ms: f64,
    now_mono_ms: i64,
    late_guard_ms: i64,
) -> Result<Vec<ScheduledCommand>, SceneScheduleError> {
    schedule(scene, server_offset_ms, now_mono_ms, late_guard_ms)
        .map(|start| time_commands(scene.commands.iter().cloned(), start))
}
/// Move the commands out on admission. Rejected scenes retain their commands.
pub fn take_commands(
    scene: &mut Scene,
    server_offset_ms: f64,
    now_mono_ms: i64,
    late_guard_ms: i64,
) -> Result<Vec<ScheduledCommand>, SceneScheduleError> {
    let start = schedule(scene, server_offset_ms, now_mono_ms, late_guard_ms)?;
    Ok(time_commands(scene.commands.drain(..), start))
}
fn schedule(
    scene: &Scene,
    server_offset_ms: f64,
    now_mono_ms: i64,
    late_guard_ms: i64,
) -> Result<i64, SceneScheduleError> {
    let invalid = SceneScheduleError::InvalidTiming;
    let start = (scene.start_at_server_ms as f64 - server_offset_ms).round();
    if !((i64::MIN as f64)..-(i64::MIN as f64)).contains(&start)
        || late_guard_ms < 0
        || scene.duration_ms == 0
        || scene.commands.iter().any(|c| c.at_ms > scene.duration_ms)
    {
        return Err(invalid);
    }
    let local_start_mono_ms = start as i64;
    let duration = i64::try_from(scene.duration_ms).map_err(|_| invalid.clone())?;
    local_start_mono_ms
        .checked_add(duration)
        .ok_or_else(|| invalid.clone())?;
    let latest_safe_start_mono_ms = local_start_mono_ms
        .checked_sub(late_guard_ms)
        .ok_or(invalid)?;

    if now_mono_ms > latest_safe_start_mono_ms {
        return Err(SceneScheduleError::ArrivedLate {
            now_mono_ms,
            latest_safe_start_mono_ms,
        });
    }

    Ok(local_start_mono_ms)
}
fn time_commands(
    commands: impl Iterator<Item = SceneCommand>,
    local_start_mono_ms: i64,
) -> Vec<ScheduledCommand> {
    let mut scheduled_commands: Vec<_> = commands
        .map(|command| ScheduledCommand {
            run_at_local_mono_ms: local_start_mono_ms + command.at_ms as i64,
            command,
        })
        .collect();

    scheduled_commands.sort_by_key(|scheduled| scheduled.run_at_local_mono_ms);
    scheduled_commands
}

pub fn normalize_led_leases(
    scene: &mut Scene,
    config: LedLeaseConfig,
) -> Result<(), SceneScheduleError> {
    if config.min_lease_ms == 0 || config.min_lease_ms > config.max_lease_ms {
        return Err(SceneScheduleError::InvalidTiming);
    }
    scene.commands.sort_by_key(|c| c.at_ms);
    // Walk backwards so equal timestamps retain their original order.
    let mut stops = BTreeMap::new();
    let mut all = None;
    for cmd in scene.commands.iter_mut().rev() {
        if cmd.command_type != "led" {
            continue;
        }
        match cmd.effect.as_deref() {
            Some("off") => {
                match cmd.zone.as_deref() {
                    Some("all") => all = Some(cmd.at_ms),
                    Some(zone) => {
                        stops.insert(zone, cmd.at_ms);
                    }
                    None => (),
                }
                continue;
            }
            Some("overlay_blink") => continue,
            _ => (),
        }
        let duration = match cmd.params.get("duration_ms").and_then(value_as_u64) {
            Some(d) if cmd.params.get("allow_long_lease") == Some(&Value::Bool(true)) => {
                d.max(config.min_lease_ms)
            }
            Some(d) => clamp_lease(d, config),
            None => {
                let stop = cmd
                    .zone
                    .as_deref()
                    .and_then(|z| stops.get(z).copied().into_iter().chain(all).min());
                clamp_lease(
                    stop.map(|t| (t - cmd.at_ms).saturating_add(250))
                        .unwrap_or(config.default_lease_ms),
                    config,
                )
            }
        };
        cmd.params.insert("duration_ms".into(), json!(duration));
    }
    Ok(())
}

fn clamp_lease(duration_ms: u64, config: LedLeaseConfig) -> u64 {
    duration_ms.clamp(config.min_lease_ms, config.max_lease_ms)
}

fn value_as_u64(value: &Value) -> Option<u64> {
    match value {
        Value::Number(number) => number
            .as_u64()
            .or_else(|| number.as_i64().and_then(|value| u64::try_from(value).ok()))
            .or_else(|| {
                number.as_f64().and_then(|value| {
                    if value.is_finite() && value >= 0.0 {
                        Some(value.round() as u64)
                    } else {
                        None
                    }
                })
            }),
        Value::String(raw) => raw.trim().parse::<u64>().ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn converts_server_scene_time_to_local_monotonic_schedule() {
        let scene = Scene {
            scene_instance_id: "scn_123".to_string(),
            start_at_server_ms: 10_000,
            duration_ms: 2_000,
            commands: vec![
                SceneCommand {
                    at_ms: 250,
                    command_type: "audio".to_string(),
                    zone: None,
                    effect: None,
                    asset_id: Some("audio_success".to_string()),
                    params: BTreeMap::new(),
                },
                SceneCommand {
                    at_ms: 0,
                    command_type: "led".to_string(),
                    zone: Some("all".to_string()),
                    effect: Some("pulse".to_string()),
                    asset_id: None,
                    params: BTreeMap::new(),
                },
            ],
        };

        assert!(queue_commands(&scene, f64::NAN, 0, 0).is_err());
        let mut bad = scene.clone();
        bad.commands[0].at_ms = u64::MAX;
        assert!(queue_commands(&bad, 0., 0, 0).is_err());
        bad.commands.clear();
        bad.duration_ms = i64::MAX as u64;
        assert!(queue_commands(&bad, 0., 0, 0).is_err());
        let scheduled = queue_commands(&scene, 40.0, 8_000, 100).unwrap();

        assert_eq!(scheduled[0].run_at_local_mono_ms, 9_960);
        assert_eq!(scheduled[0].command.command_type, "led");
        assert_eq!(scheduled[1].run_at_local_mono_ms, 10_210);
        assert_eq!(scheduled[1].command.command_type, "audio");
    }

    #[test]
    fn rejects_scenes_that_arrive_too_late_to_prearm() {
        let scene = Scene {
            scene_instance_id: "scn_late".to_string(),
            start_at_server_ms: 10_000,
            duration_ms: 500,
            commands: vec![],
        };

        assert_eq!(
            queue_commands(&scene, 40.0, 9_900, 100),
            Err(SceneScheduleError::ArrivedLate {
                now_mono_ms: 9_900,
                latest_safe_start_mono_ms: 9_860
            })
        );
    }

    #[test]
    fn parses_schedule_scene_payloads() {
        let scene = Scene::from_payload(&json!({
            "scene_instance_id": "scn_123",
            "start_at_server_ms": 10_000,
            "duration_ms": 1_500,
            "commands": [
                {
                    "at_ms": 0,
                    "type": "led",
                    "zone": "zone_a",
                    "effect": "alert",
                    "params": {"color": "#33AAFF", "brightness": 0.8}
                }
            ]
        }))
        .unwrap();

        assert_eq!(scene.scene_instance_id, "scn_123");
        assert_eq!(scene.commands[0].command_type, "led");
        assert_eq!(scene.commands[0].effect.as_deref(), Some("alert"));
        assert_eq!(scene.commands[0].params["color"], "#33AAFF");
    }

    #[test]
    fn normalizes_led_lease_from_future_same_zone_off() {
        let mut scene = Scene::from_payload(&json!({
            "scene_instance_id": "scn_lease",
            "start_at_server_ms": 10_000,
            "duration_ms": 4_000,
            "commands": [
                {"at_ms": 500, "type": "led", "zone": "inner", "effect": "pattern", "params": {}},
                {"at_ms": 2_000, "type": "led", "zone": "inner", "effect": "off", "params": {}}
            ]
        }))
        .unwrap();

        scene.commands.reverse();
        normalize_led_leases(&mut scene, LedLeaseConfig::default()).unwrap();

        assert_eq!(scene.commands[0].params["duration_ms"], json!(1_750));
    }

    #[test]
    fn normalizes_led_lease_from_future_all_off() {
        let mut scene = Scene::from_payload(&json!({
            "scene_instance_id": "scn_all_off",
            "start_at_server_ms": 10_000,
            "duration_ms": 4_000,
            "commands": [
                {"at_ms": 500, "type": "led", "zone": "outer", "effect": "pulse", "params": {}},
                {"at_ms": 1_500, "type": "led", "zone": "all", "effect": "off", "params": {}}
            ]
        }))
        .unwrap();

        normalize_led_leases(&mut scene, LedLeaseConfig::default()).unwrap();

        assert_eq!(scene.commands[0].params["duration_ms"], json!(1_250));
    }

    #[test]
    fn clamps_led_lease_unless_long_lease_is_explicitly_allowed() {
        let mut scene = Scene::from_payload(&json!({
            "scene_instance_id": "scn_clamp",
            "start_at_server_ms": 10_000,
            "duration_ms": 40_000,
            "commands": [
                {"at_ms": 0, "type": "led", "zone": "all", "effect": "pattern", "params": {"duration_ms": 60_000}},
                {"at_ms": 1, "type": "led", "zone": "inner", "effect": "pulse", "params": {"duration_ms": 60_000, "allow_long_lease": true}},
                {"at_ms": 2, "type": "led", "zone": "outer", "effect": "solid", "params": {}}
            ]
        }))
        .unwrap();

        normalize_led_leases(&mut scene, LedLeaseConfig::default()).unwrap();

        assert_eq!(scene.commands[0].params["duration_ms"], json!(15_000));
        assert_eq!(scene.commands[1].params["duration_ms"], json!(60_000));
        assert_eq!(scene.commands[2].params["duration_ms"], json!(5_000));
    }

    #[test]
    fn overlay_blink_keeps_its_short_explicit_duration() {
        let mut scene = Scene::from_payload(&json!({
            "scene_instance_id": "scn_overlay",
            "start_at_server_ms": 10_000,
            "duration_ms": 8_000,
            "commands": [
                {"at_ms": 0, "type": "led", "zone": "all", "effect": "device_preset", "params": {}},
                {"at_ms": 500, "type": "led", "zone": "inner", "effect": "overlay_blink", "params": {"duration_ms": 520}},
                {"at_ms": 6_500, "type": "led", "zone": "all", "effect": "off", "params": {}}
            ]
        }))
        .unwrap();

        normalize_led_leases(&mut scene, LedLeaseConfig::default()).unwrap();

        assert_eq!(scene.commands[0].params["duration_ms"], json!(6_750));
        assert_eq!(scene.commands[1].params["duration_ms"], json!(520));
    }
}

#[test]
fn invalid_lease_range_is_rejected_before_mutation() {
    let mut scene = Scene {
        scene_instance_id: String::new(),
        start_at_server_ms: 0,
        duration_ms: 1,
        commands: vec![],
    };
    let invalid = LedLeaseConfig {
        min_lease_ms: 100,
        max_lease_ms: 99,
        default_lease_ms: 100,
    };
    assert_eq!(
        normalize_led_leases(&mut scene, invalid),
        Err(SceneScheduleError::InvalidTiming)
    );
}

#[test]
fn reject_wrong_command_shapes() {
    for key in ["params", "zone", "effect", "asset_id"] {
        let mut command = serde_json::json!({"type":"led","at_ms":0});
        command[key] = serde_json::json!([]);
        assert!(SceneCommand::from_payload(&command).is_err());
    }
}
