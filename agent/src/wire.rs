//! CueSprocket wire v2 receiver frames. Payload values are already scaled to seven bits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Command {
    Show { delay_ms: u8 },
    Blackout,
}

pub fn encode(payload: &[u8], sequence: u16, command: Command) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    encode_into(payload, sequence, command, &mut out)?;
    Some(out)
}
/// Reuse the caller's allocation. Invalid input leaves it unchanged.
pub fn encode_into(
    payload: &[u8],
    sequence: u16,
    command: Command,
    out: &mut Vec<u8>,
) -> Option<()> {
    encode_planned(payload, sequence, command, out, 0)
}
// Delta prediction resets at every sync byte. Never expand a noisy frame.
pub(crate) fn plan(data: &[u8]) -> u8 {
    let mut histogram = [0usize; 6];
    let mut prev = [0u8; 3];
    for (i, &x) in data.iter().enumerate() {
        let d = x.abs_diff(prev[i % 3]);
        prev[i % 3] = x;
        histogram[(8 - d.leading_zeros() as usize).min(5)] += 1;
    }
    let (mut escaped, mut best, mut width) = (data.len(), data.len(), 0);
    for (k, count) in histogram.iter().take(5).enumerate() {
        escaped -= count;
        let cost = 3 + ((k + 1) * data.len()).div_ceil(7) + escaped;
        if cost < best {
            best = cost;
            width = (k + 1) as u8;
        }
    }
    width
}
pub(crate) fn encode_planned(
    payload: &[u8],
    sequence: u16,
    command: Command,
    out: &mut Vec<u8>,
    width: u8,
) -> Option<()> {
    let n = payload.len();
    if !(n == 1 || (3..=456).contains(&n) && n.is_multiple_of(3))
        || sequence >= 16384
        || payload.iter().any(|&b| b > 127)
    {
        return None;
    }
    let (op, delay) = match command {
        Command::Show { delay_ms } if delay_ms <= 127 => (1, delay_ms),
        Command::Blackout if payload.iter().all(|&x| x == 0) => (2, 0),
        _ => return None,
    };
    out.clear();
    out.reserve(n + 8);
    out.push(255);
    if width == 0 {
        out.extend_from_slice(payload);
    } else {
        out.extend([128 + width, (n >> 7) as u8, (n & 127) as u8]);
        let escape = (1u32 << width) - 1;
        let (mut bits, mut used) = (0u32, 0u8);
        let mut prev = [0i32; 3];
        for (i, &v) in payload.iter().enumerate() {
            let delta = i32::from(v) - prev[i % 3];
            prev[i % 3] = i32::from(v);
            let code = ((delta << 1) ^ (delta >> 31)) as u32;
            if code >= escape {
                bits |= (escape | (u32::from(v) << width)) << used;
                used += 7;
            } else {
                bits |= code << used;
            }
            used += width;
            while used >= 7 {
                out.push((bits & 127) as u8);
                bits >>= 7;
                used -= 7;
            }
        }
        if used > 0 {
            out.push(bits as u8);
        }
    }

    out.extend([op, (sequence >> 7) as u8, (sequence & 127) as u8, delay]);
    let mut crc = 0xffffu16;
    for &byte in &out[1..] {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = (crc << 1) ^ if crc & 0x8000 != 0 { 0x1021 } else { 0 };
        }
    }
    out.extend([(crc >> 14) as u8, (crc >> 7) as u8 & 127, crc as u8 & 127]);
    Some(())
}

#[test]
fn shared_vectors() {
    let show = Command::Show { delay_ms: 0 };
    assert_eq!(
        encode(&[127], 0, show).unwrap(),
        [255, 127, 1, 0, 0, 0, 0, 63, 71]
    );
    assert_eq!(
        &encode(&[96; 456], 0, show).unwrap()[457..],
        &[1, 0, 0, 0, 1, 60, 20]
    );
    assert!(encode(&[1], 0, Command::Blackout).is_none());
    assert!(encode(&[0], 16384, show).is_none());
}
// Generated codec parity samples from the reference Python encoder.
#[test]
fn packed_vectors() {
    for (k, len, crc) in [
        (1, 77, [0, 63, 81]),
        (2, 78, [3, 63, 121]),
        (4, 79, [0, 89, 88]),
        (8, 79, [0, 73, 26]),
        (16, 79, [0, 88, 58]),
        (128, 464, [0, 80, 37]),
    ] {
        let data: Vec<_> = (0..456).map(|i| ((i * 37 + i / 3) % k) as u8).collect();
        let mut frame = Vec::new();
        encode_planned(
            &data,
            321,
            Command::Show { delay_ms: 44 },
            &mut frame,
            plan(&data),
        )
        .unwrap();
        assert_eq!(frame.len(), len);
        assert_eq!(frame[len - 3..], crc);
    }
}
