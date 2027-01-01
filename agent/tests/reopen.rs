//! Exercise the actual receiver reboot interval without opening a serial device.
use cuesprocket_agent::player::{play, Output, Receiver, Track, STRIDE};
use std::{
    io::{self, Cursor, Read, Write},
    sync::{mpsc, Arc},
    time::Instant,
};
#[derive(Default)]
struct Board {
    silent: bool,
    reply: Cursor<Vec<u8>>,
    writes: Vec<(u8, u8)>,
}
impl Read for Board {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.reply.read(b)
    }
}
impl Write for Board {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        if self.silent {
            return Ok(b.len());
        }
        assert_eq!(b.len(), 9);
        self.writes.push((b[2], b[1]));
        let seq = u16::from(b[3]) * 128 + u16::from(b[4]);
        {
            self.reply = Cursor::new(format!("@2,0,1\r\n@2,{seq},1\r\n").into_bytes());
        }
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn silent() -> Board {
    Board {
        silent: true,
        ..Board::default()
    }
}
fn track(seconds: usize) -> Arc<Track> {
    let mut bytes = vec![0; seconds * 15 * STRIDE];
    for i in 0..seconds * 15 {
        bytes[(i + 1) * STRIDE - 1] = if i < 30 { 20 } else { 80 };
    }
    Arc::new(Track::new(bytes, seconds as u64 * 1000).unwrap())
}
#[test]
fn reopen_confirms_dark_then_skips_elapsed_frames() {
    let (tx, rx) = mpsc::channel();
    let mut opens = 0;
    let (port, link) = play(
        silent(),
        Receiver::new(Output::Power),
        track(10),
        Instant::now(),
        rx,
        || {
            opens += 1;
            Ok(Board::default())
        },
        || tx.send(()).unwrap(),
    )
    .unwrap();
    assert_eq!(opens, 1);
    assert_eq!(link.stats.reopens, 1);
    assert!(link.stats.missed_frames >= 33);
    assert_eq!(link.stats.exchange_errors, 4);
    assert_eq!(link.stats.sent, 1);
    assert_eq!(port.writes, [(2, 0), (1, 40), (2, 0)]);
}
#[test]
fn stop_during_reopen_and_expiry_never_relight() {
    for cancel in [true, false] {
        let (tx, rx) = mpsc::channel();
        let mut opened = false;
        let (port, link) = play(
            silent(),
            Receiver::new(Output::Power),
            track(if cancel { 10 } else { 1 }),
            Instant::now(),
            rx,
            || {
                opened = true;
                if cancel {
                    tx.send(()).unwrap()
                }
                Ok(Board::default())
            },
            || panic!("unexpected readiness"),
        )
        .unwrap();
        assert!(opened);
        if cancel {
            assert!(link.stats.recovery_time.as_millis() < 1500)
        } else {
            assert_eq!(link.stats.missed_frames, 15)
        }
        assert_eq!(link.stats.sent, 0);
        assert!(!port.writes.is_empty());
        assert!(port.writes.iter().all(|&v| v == (2, 0)));
    }
}
#[test]
fn silent_replacement_is_a_hard_failure() {
    let (_tx, rx) = mpsc::channel();
    let mut opens = 0;
    let result = play(
        silent(),
        Receiver::new(Output::Power),
        track(10),
        Instant::now(),
        rx,
        || {
            opens += 1;
            Ok(silent())
        },
        || panic!("unexpected readiness"),
    );
    assert!(result.is_err());
    assert_eq!(opens, 1);
}
#[test]
fn concurrent_outputs_fail_closed_independently() {
    std::thread::scope(|scope| {
        for role in [Output::Rgb, Output::Power] {
            scope.spawn(move || {
                let (_tx, rx) = mpsc::channel();
                let result = play(
                    silent(),
                    Receiver::new(role),
                    track(1),
                    Instant::now(),
                    rx,
                    || Err(io::Error::other("unplugged")),
                    || panic!("false readiness"),
                );
                assert!(result.is_err());
            });
        }
    });
}
