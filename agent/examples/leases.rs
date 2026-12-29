use cuesprocket_agent::scene::*;
fn main() {
    for n in [500u64, 1000, 2000, 4000, 8000] {
        let mut samples = Vec::new();
        for _ in 0..5 {
            let mut scene = Scene {
                scene_instance_id: String::new(),
                start_at_server_ms: 0,
                duration_ms: n * 10,
                commands: (0..n)
                    .map(|i| SceneCommand {
                        at_ms: i * 10,
                        command_type: "led".into(),
                        zone: Some("ring".into()),
                        effect: Some("solid".into()),
                        asset_id: None,
                        params: Default::default(),
                    })
                    .collect(),
            };
            let t = std::time::Instant::now();
            normalize_led_leases(&mut scene, Default::default()).unwrap();
            samples.push(t.elapsed().as_micros());
            std::hint::black_box(scene);
        }
        samples.sort();
        println!("{n} cues {} us", samples[2]);
    }
}
