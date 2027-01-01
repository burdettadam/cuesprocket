//! Fixed-rate RGB and power tracks for wire v2 receivers.
use crate::wire::{encode_planned, plan, Command};
use std::{
    io::{self, Read, Write},
    time::{Duration, Instant},
};
pub const STRIDE: usize = 457;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    Rgb,
    Power,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Playback {
    pub slot: std::num::NonZeroU8,
    pub output: Output,
    pub epoch: Instant,
}
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub missed: u64,
    pub errors: u64,
    pub p99_us: u64,
}
impl Limits {
    pub fn accepts(&self, s: &Stats) -> bool {
        s.blackout_confirmed
            && s.sent > 0
            && s.missed_frames <= self.missed
            && s.exchange_errors <= self.errors
            && s.reply_us[2] <= self.p99_us
    }
}
impl Stats {
    pub fn fps(&self) -> f64 {
        self.sent as f64 * 1000.0 / self.elapsed_ms.max(1) as f64
    }
    pub fn saved_bytes(&self) -> u64 {
        self.raw_bytes.saturating_sub(self.wire_bytes)
    }
}
pub struct Track {
    data: Vec<u8>,
    widths: Vec<u8>,
    duration: Duration,
}
impl Track {
    pub fn new(data: Vec<u8>, ms: u64) -> io::Result<Self> {
        if !(1..=600000).contains(&ms) || data.len() != STRIDE * (ms * 15).div_ceil(1000) as usize {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid track length",
            ));
        }
        let widths = data
            .chunks_exact(STRIDE)
            .map(|row| plan(&scaled(row)))
            .collect();
        Ok(Self {
            data,
            widths,
            duration: Duration::from_millis(ms),
        })
    }
    pub fn frame(&self, t: Duration) -> Option<&[u8]> {
        if t >= self.duration {
            return None;
        }
        let pos = (t.as_nanos() * 15 / 1_000_000_000) as usize * STRIDE;
        Some(&self.data[pos..pos + STRIDE])
    }
    pub fn next(&self, t: Duration) -> Duration {
        let n = t.min(self.duration).as_nanos() * 15 / 1_000_000_000 + 1;
        Duration::from_nanos((n * 1_000_000_000).div_ceil(15) as u64)
            .min(self.duration)
            .saturating_sub(t)
    }
}
#[derive(Default, Debug, Copy, Clone)]
pub struct Stats {
    pub sent: u64,
    pub wire_bytes: u64,
    pub raw_bytes: u64,
    pub packed: u64,
    pub reply_us: [u64; 3],
    pub elapsed_ms: u64,
    pub blackout_confirmed: bool,
    pub skipped: u64,
    pub max_reply: Duration,
    /// Exchanges taking longer than a frame period.
    pub slow_replies: u64,
    /// Timeline slots never successfully processed, excluding intentional stops.
    pub missed_frames: u64,
    pub exchange_errors: u64,
    pub ack_timeouts: u64,
    pub reopens: u64,
    pub recovery_time: Duration,
}
fn scaled(row: &[u8]) -> [u8; 456] {
    let mut buf = [0; 456];
    for (x, &v) in buf.iter_mut().zip(row) {
        let y = u16::from(v) * 3;
        *x = ((y + 3 + ((y >> 3) & 1)) >> 3) as u8;
    }
    buf
}
pub struct Receiver {
    width_plan: u8,
    replies: Vec<u64>,
    output: Output,
    seq: u16,
    previous: Vec<u8>,
    frame: Vec<u8>,
    ack: String,
    last: Option<Instant>,
    pub stats: Stats,
}
impl Receiver {
    pub fn new(output: Output) -> Self {
        Self {
            output,
            seq: 0,
            width_plan: 0,
            replies: Vec::new(),
            previous: Vec::with_capacity(456),
            frame: Vec::with_capacity(464),
            ack: String::with_capacity(16),
            last: None,
            stats: Stats::default(),
        }
    }
    pub fn start(
        &mut self,
        port: &mut (impl Read + Write),
        track: &Track,
        at: Duration,
    ) -> io::Result<()> {
        let row = track.frame(at).ok_or(io::ErrorKind::InvalidInput)?;
        self.show_planned(
            port,
            row,
            track.widths[(at.as_nanos() * 15 / 1_000_000_000) as usize],
        )
    }
    fn finish(&mut self, start: Instant) {
        self.stats.elapsed_ms = start.elapsed().as_millis() as u64;
        self.stats.blackout_confirmed = true;
        self.replies.sort_unstable();
        let n = self.replies.len();
        if n > 0 {
            self.stats.reply_us = [50, 95, 99].map(|p| self.replies[(n * p).div_ceil(100) - 1]);
        }
    }
    fn width(&self) -> usize {
        if self.output == Output::Rgb {
            456
        } else {
            1
        }
    }
    /// The port must have bounded writes and a short read timeout.
    fn exchange(
        &mut self,
        port: &mut (impl Read + Write),
        data: &[u8],
        op: Command,
    ) -> io::Result<()> {
        let result = self.transact(port, data, op);
        if let Err(e) = &result {
            self.stats.exchange_errors += 1;
            if e.kind() == io::ErrorKind::TimedOut {
                self.stats.ack_timeouts += 1;
            }
        }
        result
    }
    fn transact(
        &mut self,
        port: &mut (impl Read + Write),
        data: &[u8],
        op: Command,
    ) -> io::Result<()> {
        use std::fmt::Write as _;
        let seq = self.seq;
        self.seq = (seq + 1) % 16384;
        encode_planned(
            data,
            seq,
            op,
            &mut self.frame,
            if op == Command::Blackout {
                0
            } else {
                self.width_plan
            },
        )
        .ok_or_else(|| io::Error::other("invalid payload"))?;
        self.ack.clear();
        write!(self.ack, "@2,{seq},{}", data.len()).unwrap();
        let start = Instant::now();
        port.write_all(&self.frame)?;
        port.flush()?;
        let mut line = [0u8; 64];
        let mut len = 0;
        let mut bytes = [0; 128];
        while start.elapsed() < Duration::from_millis(100) {
            match port.read(&mut bytes) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => {
                    for &c in &bytes[..n] {
                        if c == 10 {
                            if &line[..len] == self.ack.as_bytes() {
                                self.stats.max_reply = self.stats.max_reply.max(start.elapsed());
                                return Ok(());
                            }
                            len = 0
                        } else if c != 13 && len < line.len() {
                            line[len] = c;
                            len += 1
                        }
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                            | io::ErrorKind::WouldBlock
                    ) =>
                {
                    continue
                }
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "receiver acknowledgment missing",
        ))
    }
    pub fn blackout(&mut self, port: &mut (impl Read + Write)) -> io::Result<()> {
        self.last = None;
        let dark = &[0; 456][..self.width()];
        for _ in 0..2 {
            if self.exchange(port, dark, Command::Blackout).is_ok() {
                return Ok(());
            }
        }
        self.exchange(port, dark, Command::Blackout)
    }
    pub fn show(&mut self, port: &mut (impl Read + Write), row: &[u8]) -> io::Result<()> {
        self.show_planned(port, row, 0)
    }
    fn show_planned(
        &mut self,
        port: &mut (impl Read + Write),
        row: &[u8],
        width: u8,
    ) -> io::Result<()> {
        self.width_plan = if self.output == Output::Rgb { width } else { 0 };
        if row.len() != STRIDE {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut buf = [0; 456];
        match self.output {
            Output::Power => buf[0] = row[456] >> 1,
            Output::Rgb => buf = scaled(row),
        }
        let data = &buf[..self.width()];
        let now = Instant::now();
        if self.previous == data
            && self
                .last
                .is_some_and(|t| now.duration_since(t) < Duration::from_millis(150))
        {
            self.stats.skipped += 1;
            return Ok(());
        }
        self.last = None;
        self.exchange(port, data, Command::Show { delay_ms: 44 })?;
        self.previous.clear();
        self.previous.extend_from_slice(data);
        self.last = Some(now);
        self.stats.sent += 1;
        self.stats.wire_bytes += self.frame.len() as u64;
        self.stats.raw_bytes += (data.len() + 8) as u64;
        self.stats.packed += u64::from(self.frame.len() < data.len() + 8);
        if self.replies.len() < 9000 {
            self.replies.push(now.elapsed().as_micros() as u64);
        }
        if now.elapsed() > Duration::from_nanos(66_666_667) {
            self.stats.slow_replies += 1
        }
        Ok(())
    }
}

use std::sync::{
    mpsc::{Receiver as Stop, RecvTimeoutError},
    Arc,
};
/// Own one port for a track. A reset on this output never changes the epoch.
pub fn play<P: Read + Write>(
    mut port: P,
    mut link: Receiver,
    track: Arc<Track>,
    epoch: Instant,
    stop: Stop<()>,
    mut reopen: impl FnMut() -> io::Result<P>,
    ready: impl FnOnce(),
) -> io::Result<(P, Receiver)> {
    let mut next_slot = 0;
    let mut reset = false;
    let mut notify = Some(ready);
    link.stats = Stats::default();
    link.replies.clear();
    link.replies.reserve(track.widths.len());
    loop {
        let elapsed = epoch.elapsed();
        if elapsed >= track.duration {
            link.stats.missed_frames +=
                (track.data.len() / STRIDE).saturating_sub(next_slot) as u64;
            break;
        };
        if !matches!(stop.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)) {
            break;
        }
        let wait = track.next(elapsed);
        let before = Instant::now();
        if let Err(err) = link.start(&mut port, &track, elapsed) {
            let recovery = Instant::now();
            let dark = link.blackout(&mut port);
            if reset {
                return Err(err);
            }
            reset = true;
            if dark.is_err() {
                drop(port);
                link.stats.reopens += 1;
                port = reopen()?;
                let boot_started = Instant::now();
                let boot = Duration::from_millis(2200);
                let remaining = track.duration.saturating_sub(epoch.elapsed());
                let cancelled = !matches!(
                    stop.recv_timeout(boot.min(remaining)),
                    Err(RecvTimeoutError::Timeout)
                );
                // Never acknowledge cancellation without a confirmed dark receiver.
                let deadline = boot_started + boot;
                if let Err(err) = link.blackout(&mut port) {
                    // A booting board may discard early commands. Retain ownership until dark.
                    if Instant::now() >= deadline {
                        return Err(err);
                    }
                    loop {
                        std::thread::sleep(
                            deadline
                                .saturating_duration_since(Instant::now())
                                .min(Duration::from_millis(75)),
                        );
                        match link.blackout(&mut port) {
                            Ok(()) => break,
                            Err(e) if Instant::now() >= deadline => return Err(e),
                            Err(_) => {}
                        }
                    }
                }

                if cancelled {
                    link.stats.recovery_time += recovery.elapsed();
                    link.finish(epoch);
                    return Ok((port, link));
                }
            }
            link.stats.recovery_time += recovery.elapsed();
            continue;
        }
        let slot = (elapsed.as_nanos() * 15 / 1_000_000_000) as usize;
        link.stats.missed_frames += slot.saturating_sub(next_slot) as u64;
        next_slot = slot + 1;
        if let Some(f) = notify.take() {
            f()
        }
        if !matches!(
            stop.recv_timeout(wait.saturating_sub(before.elapsed())),
            Err(RecvTimeoutError::Timeout)
        ) {
            break;
        }
    }
    link.blackout(&mut port)?;
    link.finish(epoch);
    Ok((port, link))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Fake {
        out: Vec<u8>,
        reply: std::io::Cursor<Vec<u8>>,
        lost: usize,
    }
    impl Read for Fake {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            self.reply.read(b)
        }
    }
    impl Write for Fake {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.out = b.to_vec();
            let n = b.len();
            let seq = b[n - 6] as usize * 128 + b[n - 5] as usize;
            let mut line = String::from("@2,999,1\r\n");
            if self.lost == 0 {
                line += &format!("@2,{seq},{}\r\n", if b[1] > 127 { 456 } else { n - 8 })
            } else {
                self.lost -= 1
            }
            self.reply = std::io::Cursor::new(line.into_bytes());
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    #[test]
    fn absolute_clock() {
        for _ in 0..500 {
            let t = Track::new(vec![1; STRIDE * 15], 1000).unwrap();
            assert_eq!(t.next(Duration::ZERO).as_nanos(), 66666667);
            assert!(t.frame(Duration::from_secs(1)).is_none());
            assert_eq!(t.frame(Duration::from_millis(999)).unwrap().len(), STRIDE)
        }
        assert!(Track::new(vec![], 100).is_err())
    }
    #[test]
    fn stale_replies_and_blackouts() {
        let mut p = Fake::default();
        for role in [Output::Rgb, Output::Power] {
            let mut r = Receiver::new(role);
            let mut row = [255; STRIDE];
            row[0] = 12;
            row[1] = 4;
            r.show(&mut p, &row).unwrap();
            if role == Output::Rgb {
                assert_eq!(&p.out[1..4], &[4, 2, 96])
            } else {
                assert_eq!(p.out[1], 127)
            }
            r.show(&mut p, &row).unwrap();
            assert_eq!(r.stats.skipped, 1);
            assert_eq!(r.stats.missed_frames, 0);
            p.lost = 2;
            r.blackout(&mut p).unwrap();
            assert_eq!(p.out[p.out.len() - 7], 2);
            assert_eq!(r.stats.exchange_errors, 2);
            p.lost = 3;
            assert!(r.blackout(&mut p).is_err());
        }
    }
    #[test]
    fn recover_without_replaying() {
        for _ in 0..25 {
            let p = Fake {
                lost: 1,
                ..Default::default()
            };
            let (tx, rx) = std::sync::mpsc::channel();
            let t = Arc::new(Track::new(vec![20; STRIDE * 15], 1000).unwrap());
            let (p, r) = play(
                p,
                Receiver::new(Output::Power),
                t,
                Instant::now(),
                rx,
                || panic!(),
                || tx.send(()).unwrap(),
            )
            .unwrap();
            assert_eq!(r.stats.sent, 1);
            assert_eq!(p.out[2], 2)
        }
    }

    #[test]
    fn five_hundred_starts_and_cancellations() {
        let track = Arc::new(Track::new(vec![100; STRIDE * 15], 1000).unwrap());
        let mut link = Receiver::new(Output::Rgb);
        let mut port = Fake::default();
        for _ in 0..500 {
            let (tx, rx) = std::sync::mpsc::channel();
            (port, link) = play(
                port,
                link,
                track.clone(),
                Instant::now(),
                rx,
                || panic!(),
                || tx.send(()).unwrap(),
            )
            .unwrap();
            assert_eq!(link.stats.sent, 1);
            assert_eq!(port.out[457], 2);
            assert!(port.out[1..457].iter().all(|&v| v == 0));
        }
    }
    #[test]
    fn expired_start_stays_dark() {
        let (_tx, rx) = std::sync::mpsc::channel();
        let t = Arc::new(Track::new(vec![80; STRIDE], 50).unwrap());
        let (p, r) = play(
            Fake::default(),
            Receiver::new(Output::Power),
            t,
            Instant::now() - Duration::from_millis(80),
            rx,
            || panic!(),
            || panic!(),
        )
        .unwrap();
        assert_eq!(r.stats.sent, 0);
        assert_eq!(p.out[2], 2)
    }
    #[test]
    fn all_brightness_values_match_reference() {
        let mut p = Fake::default();
        let mut r = Receiver::new(Output::Rgb);
        for i in 0..=255u8 {
            r.show(&mut p, &[i; STRIDE]).unwrap();
            assert_eq!(p.out[1], (f64::from(i) * 0.375).round_ties_even() as u8)
        }
    }
}
