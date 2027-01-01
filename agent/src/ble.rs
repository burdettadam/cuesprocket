//! Finite, single-owner BLE manufacturer advertisements.
use crate::hardware::{HardwareError, HardwareResult};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub(crate) fn invalid(message: &str) -> HardwareError {
    HardwareError::Driver(message.into())
}

#[derive(Clone)]
pub struct Advertisement {
    data: Vec<u8>,
    interval: Duration,
    kind: u8,
}

impl Advertisement {
    /// Non-connectable legacy advertisement. Use a company identifier you may use.
    pub fn manufacturer(company: u16, payload: &[u8], interval_ms: u64) -> HardwareResult<Self> {
        Self::encode(company, payload, interval_ms, false)
    }

    pub(crate) fn encode(
        company: u16,
        payload: &[u8],
        ms: u64,
        connectable: bool,
    ) -> HardwareResult<Self> {
        let min = if connectable { 20 } else { 100 };
        if payload.is_empty() || payload.len() > 24 || !(min..=10240).contains(&ms) {
            return Err(invalid(
                "invalid BLE payload length or advertising interval",
            ));
        }
        let flags = if connectable { 6 } else { 4 };
        let mut data = vec![2, 1, flags, (payload.len() + 3) as u8, 255];
        data.extend(company.to_le_bytes());
        data.extend_from_slice(payload);
        Ok(Self {
            data,
            interval: Duration::from_millis(ms),
            kind: if connectable { 0 } else { 3 },
        })
    }

    pub fn bytes(&self) -> &[u8] {
        &self.data
    }
    pub fn interval(&self) -> Duration {
        self.interval
    }
    pub fn kind(&self) -> u8 {
        self.kind
    }
}

pub trait Radio: Send + 'static {
    fn start(&mut self, ad: &Advertisement) -> HardwareResult<()>;
    fn stop(&mut self) -> HardwareResult<()>;
    /// Change a live advertisement within one finite lease.
    fn replace(&mut self, _previous: &Advertisement, next: &Advertisement) -> HardwareResult<()> {
        self.stop()?;
        self.start(next)
    }
}

struct Lease {
    cancel: mpsc::Sender<()>,
    stopped: Arc<OnceLock<bool>>,
    finished: mpsc::Receiver<HardwareResult<()>>,
}

type Job = Box<dyn FnOnce() + Send>;
struct Worker {
    jobs: mpsc::SyncSender<Job>,
    thread: JoinHandle<()>,
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Outcomes {
    pub started: u64,
    pub completed: u64,
    pub cancelled: u64,
    pub failed: u64,
}
pub struct Broadcaster<R: Radio> {
    outcomes: Arc<Mutex<Outcomes>>,
    radio: Arc<Mutex<R>>,
    lease: Option<Lease>,
    worker: Option<Worker>,
    failed: bool,
}

impl<R: Radio> Broadcaster<R> {
    pub fn new(radio: R) -> Self {
        Self {
            radio: Arc::new(Mutex::new(radio)),
            lease: None,
            outcomes: Default::default(),
            worker: None,
            failed: false,
        }
    }

    pub fn outcomes(&self) -> Outcomes {
        *self.outcomes.lock().unwrap()
    }
    pub fn status(&self) -> &'static str {
        if self.failed {
            return "failed";
        }
        match &self.lease {
            None => "idle",
            Some(lease) if lease.stopped.get() == Some(&true) => "idle",
            Some(lease)
                if self.worker.as_ref().is_some_and(|w| w.thread.is_finished())
                    || lease.stopped.get().is_some() =>
            {
                "failed"
            }
            Some(_) => "advertising",
        }
    }

    /// Stop and confirm cleanup before reusing the controller, including during replacement.
    pub fn stop(&mut self) -> HardwareResult<()> {
        let result = if let Some(lease) = self.lease.take() {
            let _ = lease.cancel.send(());
            lease
                .finished
                .recv()
                .unwrap_or_else(|_| Err(invalid("BLE worker failed")))
        } else if self.failed {
            self.radio
                .lock()
                .map_err(|_| invalid("BLE worker failed"))?
                .stop()
        } else {
            Ok(())
        };
        self.failed = result.is_err();
        result
    }

    pub fn broadcast(&mut self, ad: &Advertisement, duration_ms: u64) -> HardwareResult<()> {
        self.sequence(vec![(ad.clone(), duration_ms)])
    }

    /// Each step ends at an absolute deadline. A replacement cancels and drains
    /// the whole sequence before taking the adapter, including pending retries.
    pub(crate) fn sequence(&mut self, steps: Vec<(Advertisement, u64)>) -> HardwareResult<()> {
        if steps.is_empty()
            || steps.len() > 256
            || steps.iter().any(|(_, ms)| !(1..=120_000).contains(ms))
            || steps.iter().map(|(_, ms)| ms).sum::<u64>() > 120_000
        {
            return Err(invalid("invalid BLE duration"));
        }
        let mut steps = steps.into_iter();
        let (ad, duration_ms) = steps.next().unwrap();
        self.stop()?;
        // Only the timer lives on this lazy, persistent worker. Synchronous
        // start preserves driver error reporting. stop waits for the previous
        // job to release the device, so commands cannot build up in a queue.
        if self.worker.is_none() {
            let (jobs, pending) = mpsc::sync_channel::<Job>(1);
            let thread = thread::Builder::new()
                .name("cue-ble".into())
                .spawn(move || {
                    while let Ok(job) = pending.recv() {
                        job();
                    }
                })
                .map_err(|_| invalid("could not start BLE worker"))?;
            self.worker = Some(Worker { jobs, thread });
        }
        let counts = self.outcomes.clone();
        let (cancel, rx) = mpsc::channel();
        let (done, finished) = mpsc::channel();
        let radio = self.radio.clone();
        let mut device = self
            .radio
            .lock()
            .map_err(|_| invalid("BLE worker failed"))?;
        if let Err(err) = device.start(&ad) {
            counts.lock().unwrap().failed += 1;
            self.failed = true;
            let _ = device.stop();
            return Err(err);
        }
        counts.lock().unwrap().started += 1;
        let stopped = Arc::new(OnceLock::new());
        let outcome = stopped.clone();
        let deadline = std::time::Instant::now() + Duration::from_millis(duration_ms);
        let run = move || -> HardwareResult<()> {
            let mut previous = ad;
            let mut end = deadline;
            let mut failure = None;
            let mut cancelled = false;
            loop {
                if !matches!(
                    rx.recv_timeout(end.saturating_duration_since(std::time::Instant::now())),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    cancelled = true;
                    break;
                }
                let Some((next, ms)) = steps.next() else {
                    break;
                };
                end += Duration::from_millis(ms);
                if end <= std::time::Instant::now() {
                    continue;
                }
                let mut radio = radio.lock().map_err(|_| invalid("BLE worker failed"))?;
                if rx.try_recv().is_ok() {
                    cancelled = true;
                    break;
                }
                if let Err(err) = radio.replace(&previous, &next) {
                    failure = Some(err);
                    break;
                }
                previous = next;
            }
            let result = radio
                .lock()
                .map_err(|_| invalid("BLE worker failed"))?
                .stop();
            let result = failure.map_or(result, Err);
            {
                let mut c = counts.lock().unwrap();
                if result.is_err() {
                    c.failed += 1;
                } else if cancelled {
                    c.cancelled += 1;
                } else {
                    c.completed += 1;
                }
            }
            let _ = outcome.set(result.is_ok());
            result
        };
        let job = Box::new(move || {
            let _ = done.send(run());
        });
        self.worker.as_ref().unwrap().jobs.send(job).map_err(|_| {
            self.failed = true;
            let _ = device.stop();
            {
                self.outcomes.lock().unwrap().failed += 1;
                invalid("could not schedule BLE cleanup")
            }
        })?;
        self.lease = Some(Lease {
            cancel,
            finished,
            stopped,
        });
        Ok(())
    }
}

impl<R: Radio> Drop for Broadcaster<R> {
    fn drop(&mut self) {
        let _ = self.stop();
        if let Some(worker) = self.worker.take() {
            drop(worker.jobs);
            let _ = worker.thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Mock(mpsc::Sender<bool>);
    impl Radio for Mock {
        fn start(&mut self, _: &Advertisement) -> HardwareResult<()> {
            self.0.send(true).unwrap();
            Ok(())
        }
        fn stop(&mut self) -> HardwareResult<()> {
            self.0.send(false).unwrap();
            Ok(())
        }
    }
    #[test]
    fn sequence_reuses_one_live_lease() {
        struct Session(mpsc::Sender<u8>);
        impl Radio for Session {
            fn start(&mut self, _: &Advertisement) -> HardwareResult<()> {
                self.0.send(1).unwrap();
                Ok(())
            }
            fn replace(&mut self, old: &Advertisement, new: &Advertisement) -> HardwareResult<()> {
                assert_ne!(old.bytes(), new.bytes());
                self.0.send(2).unwrap();
                Ok(())
            }
            fn stop(&mut self) -> HardwareResult<()> {
                self.0.send(3).unwrap();
                Ok(())
            }
        }
        let (tx, rx) = mpsc::channel();
        let mut radio = Broadcaster::new(Session(tx));
        let ad = |n| Advertisement::manufacturer(1, &[n], 100).unwrap();
        radio.sequence(vec![(ad(1), 5), (ad(2), 3000)]).unwrap();
        assert_eq!(rx.recv().unwrap(), 1);
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), 2);
        radio.stop().unwrap();
        assert_eq!(rx.recv().unwrap(), 3);
    }
    #[test]
    fn validates_before_replacing_and_cancels_on_drop() {
        let (tx, rx) = mpsc::channel();
        let mut radio = Broadcaster::new(Mock(tx));
        let ad = Advertisement::manufacturer(0x1234, &[1; 24], 100).unwrap();
        assert_eq!(ad.bytes().len(), 31);
        assert_eq!(&ad.bytes()[5..7], &[0x34, 0x12]);
        assert!(Advertisement::manufacturer(1, &[1; 25], 100).is_err());
        assert!(Advertisement::manufacturer(1, &[1], 99).is_err());
        radio.broadcast(&ad, 3000).unwrap();
        let worker_id = radio.worker.as_ref().unwrap().thread.thread().id();
        assert!(radio.broadcast(&ad, 0).is_err());
        radio.broadcast(&ad, 3000).unwrap();
        assert_eq!(
            radio.worker.as_ref().unwrap().thread.thread().id(),
            worker_id
        );
        drop(radio);
        assert_eq!(rx.iter().collect::<Vec<_>>(), [true, false, true, false]);
    }
    #[test]
    fn asynchronous_replace_failure_is_not_completion() {
        struct Broken;
        impl Radio for Broken {
            fn start(&mut self, _: &Advertisement) -> HardwareResult<()> {
                Ok(())
            }
            fn stop(&mut self) -> HardwareResult<()> {
                Ok(())
            }
            fn replace(&mut self, _: &Advertisement, _: &Advertisement) -> HardwareResult<()> {
                Err(invalid("lost adapter"))
            }
        }
        let mut r = Broadcaster::new(Broken);
        let a = Advertisement::manufacturer(1, &[1], 100).unwrap();
        r.sequence(vec![(a.clone(), 10), (a, 2000)]).unwrap();
        let start = std::time::Instant::now();
        while r.status() == "advertising" && start.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(r.outcomes().failed, 1);
        assert_eq!(r.outcomes().completed, 0);
        assert!(r.stop().is_err());
    }
    #[test]
    fn cleanup_failure_blocks_replacement() {
        struct Broken;
        impl Radio for Broken {
            fn start(&mut self, _: &Advertisement) -> HardwareResult<()> {
                Ok(())
            }
            fn stop(&mut self) -> HardwareResult<()> {
                Err(invalid("controller unavailable"))
            }
        }
        let mut radio = Broadcaster::new(Broken);
        let ad = Advertisement::manufacturer(1, &[1], 100).unwrap();
        radio.broadcast(&ad, 1000).unwrap();
        assert!(radio.broadcast(&ad, 1000).is_err());
        assert_eq!(radio.status(), "failed");
        assert_eq!(radio.outcomes().failed, 1);
        assert!(radio.broadcast(&ad, 1000).is_err());
    }
    #[test]
    fn expiry_stops_without_a_host_tick() {
        let (tx, rx) = mpsc::channel();
        let mut radio = Broadcaster::new(Mock(tx));
        radio
            .broadcast(&Advertisement::manufacturer(1, &[1], 100).unwrap(), 10)
            .unwrap();
        assert!(rx.recv().unwrap());
        assert!(!rx.recv_timeout(Duration::from_secs(2)).unwrap());
        radio.stop().unwrap();
        assert_eq!(radio.status(), "idle");
    }

    #[test]
    fn replacement_cancels_the_remaining_steps() {
        let (tx, rx) = mpsc::channel();
        let mut radio = Broadcaster::new(Mock(tx));
        let ad = Advertisement::manufacturer(1, &[1], 100).unwrap();
        radio
            .sequence(vec![
                (ad.clone(), 15),
                (ad.clone(), 5000),
                (ad.clone(), 100),
            ])
            .unwrap();
        for expected in [true, false, true] {
            assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), expected);
        }
        radio.broadcast(&ad, 3000).unwrap();
        drop(radio);
        assert_eq!(rx.iter().collect::<Vec<_>>(), [false, true, false]);
    }
}
