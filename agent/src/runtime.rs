//! Transport-independent scene scheduling and output ownership.
use crate::scene::ScheduledCommand;
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub enum Output {
    Strip,
    Power,
    Radio,
    Scanner,
    Audio,
}
impl Output {
    pub const ALL: [Self; 5] = [
        Self::Strip,
        Self::Power,
        Self::Radio,
        Self::Scanner,
        Self::Audio,
    ];
}
#[derive(Default, Debug, Clone)]
pub struct Owners([Option<u64>; 5]);
impl Owners {
    pub fn latest(&self, lane: Output) -> Option<u64> {
        self.0[lane as usize]
    }
    pub fn permits(&self, lane: Output, run: u64) -> bool {
        self.latest(lane).is_none_or(|previous| previous <= run)
    }
    /// Apply after successful hardware dispatch only. Keep a high-water mark after release.
    pub fn commit(&mut self, run: u64, lane: Output, active: bool, leases: &mut Leases) -> bool {
        if !self.permits(lane, run) {
            return false;
        }
        self.0[lane as usize] = Some(run);
        leases.0[lane as usize] = active;
        true
    }
    pub fn pending(&self, run: u64, leases: &Leases) -> impl Iterator<Item = Output> {
        let snapshot = self.clone();
        let flags = leases.0;
        Output::ALL
            .into_iter()
            .filter(move |&lane| flags[lane as usize] && snapshot.latest(lane) == Some(run))
    }
}
#[derive(Default, Debug, Clone)]
pub struct Leases([bool; 5]);
/// Stable, same-deadline batch. Advance the cursor only after dispatch.
pub fn due_group(queue: &[ScheduledCommand], cursor: usize, now: i64) -> Option<Range<usize>> {
    let at = queue.get(cursor)?.run_at_local_mono_ms;
    if now < at {
        return None;
    }
    Some(
        cursor
            ..cursor
                + queue[cursor..]
                    .iter()
                    .take_while(|x| x.run_at_local_mono_ms == at)
                    .count(),
    )
}
/// Bounded tail estimate. Increases immediately, decays only after old samples expire.
#[derive(Debug)]
pub struct LeadWindow {
    floor: u64,
    ceiling: u64,
    history: [u64; 32],
    next: usize,
}
impl LeadWindow {
    pub fn new(floor: u64, ceiling: u64) -> Option<Self> {
        (floor > 0 && floor <= ceiling).then_some(Self {
            floor,
            ceiling,
            history: [0; 32],
            next: 0,
        })
    }
    pub fn observe(
        &mut self,
        prepare_ms: u64,
        transit_ms: u64,
        uncertainty_ms: u64,
        guard_ms: u64,
    ) -> u64 {
        self.history[self.next] = prepare_ms
            .saturating_add(transit_ms)
            .saturating_add(uncertainty_ms)
            .saturating_add(guard_ms);
        self.next = (self.next + 1) % self.history.len();
        self.recommended()
    }
    pub fn recommended(&self) -> u64 {
        self.history
            .iter()
            .copied()
            .max()
            .unwrap_or_default()
            .clamp(self.floor, self.ceiling)
    }
}
/// A sustained busy period suppresses repeats. An idle transition resets feedback.
#[derive(Debug, Default)]
pub struct FeedbackGate(Option<i64>);
impl FeedbackGate {
    pub fn reset(&mut self) {
        self.0 = None;
    }
    pub fn allow(&mut self, now: i64, interval: i64) -> bool {
        if self
            .0
            .is_some_and(|last| now.saturating_sub(last) < interval.max(0))
        {
            return false;
        }
        self.0 = Some(now);
        true
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_takeover() {
        let mut owners = Owners::default();
        let mut a = Leases::default();
        let mut b = Leases::default();
        for lane in Output::ALL {
            assert!(owners.commit(0, lane, true, &mut a));
        }
        owners.commit(1, Output::Strip, true, &mut b);
        assert!(!owners.commit(0, Output::Strip, false, &mut a));
        assert_eq!(owners.pending(0, &a).count(), 4);
        assert_eq!(owners.pending(1, &b).count(), 1);
        owners.commit(1, Output::Strip, false, &mut b);
        assert!(!owners.permits(Output::Strip, 0));
        assert_eq!(owners.pending(1, &b).count(), 0);
    }
    #[test]
    fn bounded() {
        let mut w = LeadWindow::new(150, 500).unwrap();
        assert_eq!(w.observe(180, 18, 5, 20), 223);
        assert_eq!(w.observe(u64::MAX, 100, 1, 1), 500);
        for _ in 0..32 {
            w.observe(0, 0, 1, 20);
        }
        assert_eq!(w.recommended(), 150);
        let mut f = FeedbackGate::default();
        assert!(f.allow(0, 200));
        assert!(!f.allow(1, 200));
        f.reset();
        assert!(f.allow(2, 200));
    }
}

impl Leases {
    pub fn any(&self) -> bool {
        self.0.contains(&true)
    }
}
/// Translate a measured output delay to a send deadline without crossing admission.
pub fn compensated_deadline(at: i64, delay_ms: u64, admitted: i64) -> i64 {
    at.saturating_sub(i64::try_from(delay_ms).unwrap_or(i64::MAX))
        .max(admitted)
}
#[cfg(test)]
mod replay {
    use super::*;
    #[test]
    fn batches_and_deadlines() {
        let event = |t| ScheduledCommand {
            run_at_local_mono_ms: t,
            command: crate::scene::SceneCommand {
                at_ms: 0,
                command_type: "led".into(),
                effect: None,
                zone: None,
                asset_id: None,
                params: Default::default(),
            },
        };
        let q = [event(5), event(5), event(8)];
        assert_eq!(due_group(&q, 0, 4), None);
        assert_eq!(due_group(&q, 0, 9), Some(0..2));
        assert_eq!(due_group(&q, 2, 8), Some(2..3));
        assert_eq!(due_group(&q, 3, 9), None);
        assert_eq!(compensated_deadline(500, 90, 200), 410);
        assert_eq!(compensated_deadline(500, u64::MAX, 200), 200);
    }
    #[test]
    fn stress_takeovers() {
        let mut owners = Owners::default();
        for n in 1..=10000 {
            let mut leases = Leases::default();
            for lane in Output::ALL {
                assert!(owners.commit(n, lane, true, &mut leases));
                assert!(!owners.commit(n - 1, lane, false, &mut leases));
            }
            assert_eq!(owners.pending(n, &leases).count(), 5);
        }
    }
}
/// A stop supersedes all queued work. Only the newest subsequent update survives.
pub struct OutputQueue<T> {
    state: std::sync::Mutex<(Option<T>, Option<T>, bool)>,
    wake: std::sync::Condvar,
    capacity: usize,
}
pub enum Pending<T> {
    Work(T, usize),
    Refresh,
    Closed,
}
impl<T> OutputQueue<T> {
    pub fn new(capacity: usize) -> Self {
        Self {
            state: std::sync::Mutex::new((None, None, false)),
            wake: std::sync::Condvar::new(),
            capacity: capacity.clamp(1, 2),
        }
    }
    pub fn submit(&self, job: T, stop: bool) -> Option<(usize, usize)> {
        let mut q = self.state.lock().unwrap();
        if q.2 || (!stop && self.capacity == 1 && q.0.is_some()) {
            return None;
        }
        let before = usize::from(q.0.is_some()) + usize::from(q.1.is_some());
        if stop {
            q.0 = Some(job);
            q.1 = None;
        } else {
            q.1 = Some(job);
        }
        let n = usize::from(q.0.is_some()) + usize::from(q.1.is_some());
        self.wake.notify_one();
        Some((n, before + 1 - n))
    }
    pub fn next(&self, refresh: bool) -> Pending<T> {
        let mut q = self.state.lock().unwrap();
        loop {
            if q.2 {
                return Pending::Closed;
            }
            if let Some(v) = q.0.take() {
                return Pending::Work(v, usize::from(q.1.is_some()));
            }
            if let Some(v) = q.1.take() {
                return Pending::Work(v, 0);
            }
            if refresh {
                let (result, timeout) = self
                    .wake
                    .wait_timeout(q, std::time::Duration::from_millis(50))
                    .unwrap();
                q = result;
                if timeout.timed_out() && !q.2 && q.0.is_none() && q.1.is_none() {
                    return Pending::Refresh;
                }
            } else {
                q = self.wake.wait(q).unwrap();
            }
        }
    }
    pub fn close(&self) {
        *self.state.lock().unwrap() = (None, None, true);
        self.wake.notify_all();
    }
}
#[test]
fn stop_supersedes_pending() {
    let q = OutputQueue::new(2);
    q.submit(1, false);
    for i in 0..1000 {
        assert_eq!(q.submit(i, true), Some((1, 1)));
    }
    q.submit(2, false);
    assert!(matches!(q.next(false), Pending::Work(999, 1)));
    q.close();
    assert!(matches!(q.next(false), Pending::Closed));
    assert!(q.submit(1, false).is_none());
}
