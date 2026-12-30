//! Dry run with a simulated 100 ms server offset. No devices are opened.
use cuesprocket_agent::{
    scene::{queue_commands, Scene},
    wire::{encode, Command},
};
use serde_json::json;
fn main() {
    let payload = json!({
        "scene_instance_id": "harbor",
        "start_at_server_ms": 1100,
        "duration_ms": 500,
        "commands": [
            {"at_ms": 0, "type": "led", "effect": "solid"},
            {"at_ms": 500, "type": "led", "effect": "off"}
        ]
    });
    let scene = Scene::from_payload(&payload).expect("valid example");
    let schedule = queue_commands(&scene, 100.0, 900, 25).unwrap();
    for (seq, cue) in schedule.iter().enumerate() {
        let dark = cue.command.effect.as_deref() == Some("off");
        let rgb = if dark { [0, 0, 0] } else { [0, 16, 8] };
        let operation = if dark {
            Command::Blackout
        } else {
            Command::Show { delay_ms: 44 }
        };
        let strip = encode(&rgb.repeat(152), seq as u16, operation).unwrap();
        let power = encode(&[0], seq as u16, operation).unwrap();
        println!(
            "{} ms: strip {} bytes, power {} bytes",
            cue.run_at_local_mono_ms,
            strip.len(),
            power.len()
        );
        #[cfg(feature = "ble")]
        {
            use cuesprocket_agent::magicband::Light;
            let light = if dark { Light::Off } else { Light::Rgb6(rgb) };
            println!(
                "BLE preview: {} bytes",
                light.advertisement(None).unwrap().bytes().len()
            );
        }
    }
}
