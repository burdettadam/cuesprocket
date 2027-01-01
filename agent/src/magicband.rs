//! Experimental MagicBand+ lighting adapter. No command catalog is embedded.
// Packet layout reference: https://github.com/Haw8411/magic-band-plus-lights
// MagicBand and MagicBand+ are trademarks of Disney Enterprises, Inc. This project is not
// affiliated with, endorsed, or sponsored by Disney.
//
// MIT License
//
// Copyright (c) 2025 Haw8411
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.

use crate::ble::{invalid, Advertisement, Broadcaster, Radio};
use crate::hardware::{BandEffectEmitter, HardwareResult};
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
pub enum Light {
    Wake,
    Off,
    Single { timing: u8, mask: u8, color: u8 },
    Dual { inner: u8, outer: u8 },
    Rgb6([u8; 3]),
    Five([u8; 5]),
}

fn frame(body: &[u8]) -> HardwareResult<Advertisement> {
    Advertisement::encode(0x0183, body, 20, true)
}

impl Light {
    pub fn advertisement(self, vibration: Option<u8>) -> HardwareResult<Advertisement> {
        let haptic = match vibration {
            None => None,
            Some(v @ (5..=8 | 10 | 11)) => Some((v << 4) | 11),
            _ => return Err(invalid("unknown vibration code")),
        };
        let tail = haptic.unwrap_or(0xb0);
        match self {
            Self::Wake if haptic.is_none() => frame(&[0xe1, 0, 0xcc, 3, 0, 1, 0]),
            Self::Off if haptic.is_none() => Self::Single {
                timing: 9,
                mask: 0,
                color: 29,
            }
            .advertisement(None),
            Self::Single {
                timing,
                mask,
                color,
            } if matches!(timing, 3 | 4 | 6 | 9) && mask <= 4 && color < 32 => frame(&[
                0xe1,
                0,
                0xe9,
                5,
                0,
                timing,
                14,
                (mask << 5) | color,
                haptic.unwrap_or(0),
            ]),
            Self::Dual { inner, outer } if inner < 32 && outer < 32 => {
                frame(&[0xe2, 0, 0xe9, 6, 0, 34, 15, 64 | inner, 64 | outer, tail])
            }
            Self::Rgb6(rgb) if rgb.iter().all(|v| *v < 64) => {
                let [r, g, b] = rgb.map(|v| v << 1);
                frame(&[0xe1, 0, 0xe9, 8, 0, 14, 210, 85, r, g, b, tail])
            }
            Self::Five(colors) if colors.iter().all(|v| *v < 32) => {
                let mut data = vec![0xe1, 0, 0xe9, 9, 0, 14, 15];
                data.extend(colors.map(|v| 160 | v));
                data.push(tail);
                frame(&data)
            }
            _ => Err(invalid("invalid lighting parameters")),
        }
    }
}

pub struct MagicBand<R: Radio> {
    sender: Broadcaster<R>,
    presets: BTreeMap<String, Advertisement>,
    refresh_frames: bool,
}

impl<R: Radio> MagicBand<R> {
    pub fn new(radio: R) -> Self {
        Self {
            sender: Broadcaster::new(radio),
            presets: BTreeMap::new(),
            refresh_frames: false,
        }
    }

    /// Opt in only on a dedicated controller. Legacy preset encoding is unchanged.
    pub fn set_frame_refresh(&mut self, enabled: bool) {
        self.refresh_frames = enabled;
    }

    /// Local manufacturer body only, excluding the company ID and flags.
    pub fn register(&mut self, name: &str, body: &[u8]) -> HardwareResult<()> {
        if name.is_empty()
            || name.len() > 80
            || name == "off"
            || self.presets.contains_key(name)
            || !matches!(body, [0xe1 | 0xe2, 0, 0xcc | 0xe9, _, _, _, _, ..])
        {
            return Err(invalid("invalid or duplicate local preset"));
        }
        self.presets.insert(name.into(), frame(body)?);
        Ok(())
    }

    /// Alternate a local effect and wake on one cancellable radio lease.
    pub fn interleave(
        &mut self,
        name: &str,
        total: u64,
        effect: u64,
        wake: u64,
    ) -> HardwareResult<()> {
        if !(100..=30000).contains(&total) || effect < 20 || wake < 20 {
            return Err(invalid("invalid effect timing"));
        }
        let preset = self
            .presets
            .get(name)
            .ok_or_else(|| invalid("unknown preset"))?;
        let ping = Light::Wake.advertisement(None)?;
        let mut steps = Vec::new();
        let mut remaining = total;
        for (ad, ms) in [(preset, effect), (&ping, wake)]
            .into_iter()
            .cycle()
            .take(256)
        {
            let slice = remaining.min(ms);
            steps.push((ad.clone(), slice));
            remaining -= slice;
            if remaining == 0 {
                return self.sender.sequence(steps);
            }
        }
        Err(invalid("too many radio slices"))
    }

    pub fn play(&mut self, light: Light, vibration: Option<u8>, ms: u64) -> HardwareResult<()> {
        let ad = light.advertisement(vibration)?;
        self.send(&ad, ms)
    }

    fn send(&mut self, ad: &Advertisement, ms: u64) -> HardwareResult<()> {
        if !(100..=30_000).contains(&ms) {
            return Err(invalid("expected 100 to 30000 ms"));
        }
        self.sender.broadcast(ad, ms)
    }

    pub fn stop(&mut self) -> HardwareResult<()> {
        self.sender.stop()
    }
}

type Params = BTreeMap<String, Value>;

fn duration(p: &Params) -> HardwareResult<u64> {
    for key in ["broadcast_duration_ms", "duration_ms"] {
        if let Some(v) = p.get(key) {
            return v
                .as_u64()
                .or_else(|| v.as_str()?.parse().ok())
                .ok_or_else(|| invalid("invalid milliseconds"));
        }
    }
    for key in ["seconds", "broadcast_seconds"] {
        if let Some(v) = p.get(key) {
            let s = v
                .as_f64()
                .or_else(|| v.as_str()?.parse().ok())
                .ok_or_else(|| invalid("invalid seconds"))?;
            return Ok((s * 1000.).round() as u64);
        }
    }
    Ok(3000)
}

// Timing and palette fields: https://emcot.world/Disney_MagicBand%2B_Bluetooth_Codes
// Radio airtime does not bound wrist LED duration. Use a short finite timer,
// repeat the current color around a fast ping and never replay a past color.
fn refresh_steps(rgb: [u8; 3], ms: u64) -> HardwareResult<Vec<(Advertisement, u64)>> {
    if rgb.iter().any(|v| *v > 63) || !(100..=30_000).contains(&ms) {
        return Err(invalid("invalid frame color or airtime"));
    }
    let [r, g, b] = rgb.map(|v| v << 1);
    let color = frame(&[0xe1, 0, 0xe9, 8, 0, 0, 0xd2, 0x55, r, g, b, 0xb0])?;
    let wake = Light::Wake.advertisement(None)?;
    let dark = rgb == [0; 3];
    let off = frame(&[0xe1, 0, 0xe9, 5, 0, 9, 14, 29, 0xb0])?;
    let primary = if dark { &off } else { &color };
    // A new cue cancels the blackout tail. In silence keep trying for 3 s.
    let mut left = if dark { ms.max(3000) } else { ms };
    let mut steps = Vec::new();
    while left >= 300 {
        let slice = if left >= 800 { 500 } else { left };
        let ping = (slice / 4).min(120);
        let first = (slice - ping) / 2;
        steps.push((primary.clone(), first));
        steps.push((wake.clone(), ping));
        steps.push((
            if dark && left == slice {
                off.clone()
            } else {
                color.clone()
            },
            slice - first - ping,
        ));
        left -= slice;
    }
    if left > 0 {
        steps.push((primary.clone(), left));
    }
    Ok(steps)
}

impl<R: Radio> BandEffectEmitter for MagicBand<R> {
    fn emit_effect(&mut self, effect: &str, params: &Params) -> HardwareResult<()> {
        if effect == "stop" {
            return self.stop();
        }
        let ms = duration(params)?;
        let text = |key: &str| params.get(key).and_then(Value::as_str);
        if matches!(effect, "wake" | "fast_ping") {
            return self.play(Light::Wake, None, ms);
        }
        if self.refresh_frames && (effect == "off" || text("preset") == Some("off")) {
            return self.sender.sequence(refresh_steps([0; 3], ms)?);
        }
        if effect == "off" || text("preset") == Some("off") {
            return self.play(Light::Off, None, ms);
        }
        if effect == "rgb6" && !params.contains_key("preset") {
            let channel = |key: &str| {
                params
                    .get(key)
                    .and_then(Value::as_u64)
                    .and_then(|v| u8::try_from(v).ok())
                    .ok_or_else(|| invalid("expected RGB6 channel"))
            };
            let rgb = [channel("red")?, channel("green")?, channel("blue")?];
            let vibration = params
                .get("vibration")
                .map(|_| channel("vibration"))
                .transpose()?;
            if self.refresh_frames
                && params.get("frame_track") == Some(&Value::Bool(true))
                && vibration.is_none()
            {
                return self.sender.sequence(refresh_steps(rgb, ms)?);
            }
            return self.play(Light::Rgb6(rgb), vibration, ms);
        }
        let name = if params.contains_key("preset") {
            text("preset").ok_or_else(|| invalid("expected preset name"))?
        } else if params.contains_key("light_mode") {
            text("light_mode").ok_or_else(|| invalid("expected light mode"))?
        } else {
            effect
        };
        let ad = self
            .presets
            .get(name)
            .ok_or_else(|| invalid("unregistered host preset"))?
            .clone();
        self.send(&ad, ms)
    }

    fn health_snapshot(&self) -> Value {
        let c = self.sender.outcomes();
        json!({"transport":"ble", "status":self.sender.status(), "delivery_confirmed":false,"started":c.started,"completed":c.completed,"cancelled":c.cancelled,"failed":c.failed})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generated_fields_and_bounds() {
        let ad = Light::Rgb6([3, 22, 61]).advertisement(Some(5)).unwrap();
        assert_eq!(&ad.bytes()[..7], &[2, 1, 6, 15, 255, 131, 1]);
        assert_eq!(&ad.bytes()[15..], &[6, 44, 122, 91]);
        assert_eq!(ad.interval().as_millis(), 20);
        assert_eq!(ad.kind(), 0);
        assert!(Light::Rgb6([64, 0, 0]).advertisement(None).is_err());
        assert!(Light::Five([0, 0, 0, 0, 32]).advertisement(None).is_err());
        assert!(Light::Off.advertisement(Some(5)).is_err());
        for color in 0..32 {
            let one = Light::Single {
                timing: 4,
                mask: 2,
                color,
            }
            .advertisement(None)
            .unwrap();
            assert_eq!(one.bytes()[14], 64 | color);
            let pair = Light::Dual {
                inner: color,
                outer: 31 - color,
            }
            .advertisement(None)
            .unwrap();
            assert_eq!(pair.bytes()[15], 64 | (31 - color));
            let five = Light::Five([color; 5]).advertisement(None).unwrap();
            assert_eq!(&five.bytes()[14..19], &[160 | color; 5]);
        }
    }

    struct Fake;
    impl Radio for Fake {
        fn start(&mut self, _: &Advertisement) -> HardwareResult<()> {
            Ok(())
        }
        fn stop(&mut self) -> HardwareResult<()> {
            Ok(())
        }
    }
    #[test]
    fn host_registration_and_dispatch() {
        let mut band = MagicBand::new(Fake);
        let mut p = Params::new();
        assert_eq!(duration(&p).unwrap(), 3000);
        assert!(band.emit_effect("rgb6", &p).is_err());
        let rgb = Params::from([
            ("red".into(), json!(7)),
            ("green".into(), json!(14)),
            ("blue".into(), json!(21)),
        ]);
        band.emit_effect("rgb6", &rgb).unwrap();
        band.stop().unwrap();
        p.insert("preset".into(), json!("local"));
        assert!(band.emit_effect("cue", &p).is_err());
        let fixture = Light::Rgb6([11, 23, 37]).advertisement(None).unwrap();
        band.register("local", &fixture.bytes()[7..]).unwrap();
        band.interleave("local", 1000, 500, 100).unwrap();
        assert!(band.interleave("missing", 1000, 500, 100).is_err());
        assert!(band.interleave("local", 30000, 20, 20).is_err());
        band.stop().unwrap();
        assert!(band.register("local", &fixture.bytes()[7..]).is_err());
        assert!(band.register("bad", &[0; 25]).is_err());
        p.insert("seconds".into(), json!(1.5));
        assert_eq!(duration(&p).unwrap(), 1500);
        band.emit_effect("cue", &p).unwrap();
        p.insert("duration_ms".into(), json!(30001));
        assert!(band.emit_effect("cue", &p).is_err());
        band.emit_effect("stop", &p).unwrap();
        assert_eq!(band.health_snapshot()["status"], "idle");
    }
}
/// A wearable cue relative to the first visual frame. Negative offsets allow
/// the host to wake the radio and compensate for receiver latency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackCue {
    pub offset_ms: i64,
    pub duration_ms: u64,
    pub color: TrackColor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackColor {
    Wake,
    Rgb6([u8; 3]),
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameLayout {
    pixels: usize,
    fps: usize,
}
impl FrameLayout {
    pub const STANDARD: Self = Self {
        pixels: 152,
        fps: 15,
    };
    pub fn new(pixels: usize, fps: usize) -> HardwareResult<Self> {
        if !(1..=152).contains(&pixels) || !(5..=60).contains(&fps) || (3 * pixels + 8) * fps > 8000
        {
            return Err(invalid("unsupported frame size or serial rate"));
        }
        Ok(Self { pixels, fps })
    }
    pub fn stride(self) -> usize {
        self.pixels * 3 + 1
    }
    pub fn bytes(self, ms: u64) -> Option<usize> {
        usize::try_from(ms)
            .ok()?
            .checked_mul(self.fps)?
            .div_ceil(1000)
            .checked_mul(self.stride())
    }
}
pub fn wearable_track(
    frames: &[u8],
    duration_ms: u64,
    lead_ms: i64,
    wake_ms: u64,
) -> HardwareResult<Vec<TrackCue>> {
    wearable_track_with_layout(FrameLayout::STANDARD, frames, duration_ms, lead_ms, wake_ms)
}
/// Project RGB frames onto a wearable in three windows per second.
pub fn wearable_track_with_layout(
    layout: FrameLayout,
    frames: &[u8],
    duration_ms: u64,
    lead_ms: i64,
    wake_ms: u64,
) -> HardwareResult<Vec<TrackCue>> {
    if !(500..=600_000).contains(&duration_ms)
        || !(-250..=400).contains(&lead_ms)
        || wake_ms > 1500
        || layout.bytes(duration_ms) != Some(frames.len())
    {
        return Err(invalid("invalid wearable track or timing"));
    }
    let mut cues = Vec::new();
    if wake_ms >= 100 {
        cues.push(TrackCue {
            offset_ms: -lead_ms - wake_ms as i64,
            duration_ms: wake_ms,
            color: TrackColor::Wake,
        });
    }
    let stride = layout.stride();
    let count = frames.len() / stride;
    for i in 0..(count * 3).div_ceil(layout.fps) {
        let first = (i * layout.fps).div_ceil(3);
        let end = ((i + 1) * layout.fps).div_ceil(3).min(count);
        let window = &frames[first * stride..end * stride];
        let at = (i as i64 * 1000 + 1) / 3 - lead_ms;
        if at + 100 > duration_ms as i64 {
            break;
        }
        let mut best = 0;
        let mut color = [0; 3];
        for frame in window.chunks_exact(stride) {
            let mut groups = [[0u64; 4]; 8];
            for pixel in frame[..stride - 1].chunks_exact(3) {
                let peak = *pixel.iter().max().unwrap() as u64;
                if peak < 8 {
                    continue;
                }
                let mut mask = 0;
                for &v in pixel {
                    mask = (mask << 1) | usize::from(v as u64 * 2 >= peak);
                }
                let group = &mut groups[mask];
                group[3] += peak;
                for k in 0..3 {
                    group[k] += pixel[k] as u64 * peak;
                }
            }
            for g in groups {
                if g[3] > best {
                    best = g[3];
                    color = [0, 1, 2].map(|k| ((g[k] / best) >> 2) as u8);
                }
            }
        }
        let next = if best == 0 {
            TrackColor::Off
        } else {
            TrackColor::Rgb6(color)
        };
        if let Some(prev) = cues.last_mut() {
            if next == prev.color && at - prev.offset_ms < 950 {
                continue;
            }
            prev.duration_ms = (at - prev.offset_ms) as u64;
        }
        cues.push(TrackCue {
            offset_ms: at,
            duration_ms: duration_ms.saturating_add_signed(-at),
            color: next,
        });
    }
    cues.push(TrackCue {
        offset_ms: duration_ms as i64,
        duration_ms: 700,
        color: TrackColor::Off,
    });
    Ok(cues)
}

/// Three one-second flashes separated by dark intervals, for filming the
/// reference strip and wearable together without using a production scene.
pub fn calibration_frames() -> Vec<u8> {
    let mut bytes = vec![0; 90 * 457];
    for (i, frame) in bytes.chunks_exact_mut(457).enumerate() {
        if i % 30 < 15 {
            for pixel in frame[..456].chunks_exact_mut(3) {
                pixel[i / 30] = 160;
            }
        }
    }
    bytes
}

#[cfg(test)]
mod track_tests {
    use super::*;

    #[test]
    fn calibration_keeps_absolute_deadlines() {
        let cues = wearable_track(&calibration_frames(), 6000, 110, 250).unwrap();
        assert_eq!(cues[0].offset_ms, -360);
        assert_eq!(cues[1].offset_ms, -110);
        assert_eq!(cues[1].color, TrackColor::Rgb6([40, 0, 0]));
        assert_eq!(cues[2].color, TrackColor::Off);
        assert_eq!(cues[3].color, TrackColor::Rgb6([0, 40, 0]));
        assert_eq!(cues[5].color, TrackColor::Rgb6([0, 0, 40]));
        assert_eq!(cues.last().unwrap().offset_ms, 6000);
        assert_eq!(cues.last().unwrap().color, TrackColor::Off);
        for pair in cues.windows(2) {
            assert_eq!(
                pair[0].offset_ms + pair[0].duration_ms as i64,
                pair[1].offset_ms
            );
        }
    }

    #[test]
    fn refreshes_sustained_color_and_ignores_the_power_byte() {
        let mut frames = vec![0; 405 * 457];
        for frame in frames.chunks_exact_mut(457) {
            frame[456] = 255;
        }
        let cues = wearable_track(&frames, 27000, 0, 0).unwrap();
        assert!(cues
            .iter()
            .all(|c| c.color == TrackColor::Off && c.duration_ms <= 1000));
        assert_eq!(cues.last().unwrap().offset_ms, 27000);
        assert!(wearable_track(&frames[1..], 27000, 0, 0).is_err());
        assert!(wearable_track(&frames, 27000, 401, 0).is_err());
    }
}

#[cfg(test)]
mod refresh_tests {
    use super::*;
    #[test]
    fn retries_fit_the_frame_and_use_a_finite_short_timer() {
        for ms in [100, 300, 333, 334, 666, 799, 800, 1000, 30000] {
            let plan = refresh_steps([40, 1, 63], ms).unwrap();
            assert_eq!(plan.iter().map(|step| step.1).sum::<u64>(), ms);
            assert_eq!(&plan[0].0.bytes()[12..], &[0, 210, 85, 80, 2, 126, 176]);
            if ms >= 300 {
                assert_eq!(plan[1].0.bytes()[9], 0xcc);
                assert_eq!(plan[0].0.bytes(), plan[2].0.bytes());
            }
        }
        assert!(refresh_steps([64, 0, 0], 333).is_err());
    }

    #[test]
    fn blackout_has_multiple_encodings_and_finishes_with_cancel() {
        let steps = refresh_steps([0; 3], 700).unwrap();
        assert_eq!(steps.iter().map(|s| s.1).sum::<u64>(), 3000);
        assert_eq!(&steps[0].0.bytes()[14..], &[29, 176]);
        assert_eq!(&steps[2].0.bytes()[15..], &[0, 0, 0, 176]);
        assert_eq!(steps.last().unwrap().0.bytes(), steps[0].0.bytes());
    }
}

#[test]
fn variable_layout() {
    let l = FrameLayout::new(2, 7).unwrap();
    assert_eq!(l.bytes(501), Some(28));
    assert!(wearable_track_with_layout(l, &[0; 28], 501, 0, 0).is_ok());
    assert!(FrameLayout::new(0, 15).is_err());
    assert!(FrameLayout::new(152, 60).is_err());
}
