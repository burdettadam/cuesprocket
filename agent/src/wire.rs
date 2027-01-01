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
    out.extend_from_slice(payload);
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
