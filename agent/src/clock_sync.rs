use std::collections::VecDeque;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockQuality {
    Excellent,
    Good,
    Degraded,
    Bad,
}

impl ClockQuality {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Excellent => "excellent",
            Self::Good => "good",
            Self::Degraded => "degraded",
            Self::Bad => "bad",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimeSyncSample {
    pub rtt_ms: f64,
    pub offset_ms: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClockSnapshot {
    pub offset_ms: f64,
    pub median_rtt_ms: f64,
    pub jitter_ms: f64,
    pub quality: ClockQuality,
}

#[derive(Debug)]
pub struct RollingClock {
    samples: VecDeque<(Instant, TimeSyncSample)>,
    max_samples: usize,
}

impl RollingClock {
    pub fn new(max_samples: usize) -> Self {
        Self {
            samples: VecDeque::with_capacity(max_samples),
            max_samples,
        }
    }

    pub fn record(&mut self, sample: TimeSyncSample) -> Option<ClockSnapshot> {
        if self.max_samples == 0
            || !(0.0..=250.0).contains(&sample.rtt_ms)
            || !sample.offset_ms.is_finite()
        {
            return self.snapshot();
        }

        if self.samples.len() == self.max_samples {
            self.samples.pop_front();
        }

        self.samples.push_back((Instant::now(), sample));
        self.snapshot()
    }

    pub fn snapshot(&self) -> Option<ClockSnapshot> {
        self.snapshot_at(Instant::now())
    }

    fn snapshot_at(&self, now: Instant) -> Option<ClockSnapshot> {
        if self.samples.is_empty() {
            return None;
        }

        let (last, latest) = self.samples.back()?;
        let age = |time| now.saturating_duration_since(time).as_millis();
        let mut best_samples: Vec<_> = self
            .samples
            .iter()
            .rev()
            .filter(|(time, _)| age(*time) <= 10_000)
            .map(|(_, sample)| *sample)
            .collect();
        // Keep a diagnostic estimate during outages, but never reuse it after recovery.
        if best_samples.is_empty() {
            best_samples.push(*latest);
        }
        best_samples.sort_by(|left, right| left.rtt_ms.total_cmp(&right.rtt_ms));
        best_samples.truncate(5);

        let offsets: Vec<_> = best_samples.iter().map(|sample| sample.offset_ms).collect();
        let rtts: Vec<_> = best_samples.iter().map(|sample| sample.rtt_ms).collect();
        let offset_ms = median(offsets);
        let median_rtt_ms = median(rtts);
        let jitter_ms = standard_deviation(best_samples.iter().map(|sample| sample.offset_ms))
            .max((latest.offset_ms - offset_ms).abs());

        Some(ClockSnapshot {
            offset_ms,
            median_rtt_ms,
            jitter_ms,
            quality: classify_clock(median_rtt_ms, jitter_ms, age(*last) as u64),
        })
    }
}

pub fn derive_sample(
    client_send_mono_ms: i64,
    client_receive_mono_ms: i64,
    server_receive_ms: i64,
    server_send_ms: i64,
) -> Option<TimeSyncSample> {
    if client_receive_mono_ms < client_send_mono_ms || server_send_ms < server_receive_ms {
        return None;
    }

    let round_trip_ms = client_receive_mono_ms.checked_sub(client_send_mono_ms)? as f64;
    let estimated_server_midpoint_ms =
        (i128::from(server_receive_ms) + i128::from(server_send_ms)) as f64 / 2.0;
    let client_midpoint_mono_ms =
        (i128::from(client_send_mono_ms) + i128::from(client_receive_mono_ms)) as f64 / 2.0;

    Some(TimeSyncSample {
        rtt_ms: round_trip_ms,
        offset_ms: estimated_server_midpoint_ms - client_midpoint_mono_ms,
    })
}

pub fn classify_clock(median_rtt_ms: f64, jitter_ms: f64, sample_age_ms: u64) -> ClockQuality {
    if sample_age_ms > 10_000 {
        return ClockQuality::Bad;
    }

    if median_rtt_ms < 30.0 && jitter_ms < 10.0 {
        ClockQuality::Excellent
    } else if median_rtt_ms < 80.0 && jitter_ms < 25.0 {
        ClockQuality::Good
    } else if median_rtt_ms < 250.0 && jitter_ms < 75.0 {
        ClockQuality::Degraded
    } else {
        ClockQuality::Bad
    }
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    let midpoint = values.len() / 2;

    if values.len().is_multiple_of(2) {
        (values[midpoint - 1] + values[midpoint]) / 2.0
    } else {
        values[midpoint]
    }
}

fn standard_deviation(values: impl Iterator<Item = f64>) -> f64 {
    let values: Vec<_> = values.collect();
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    let variance = values
        .iter()
        .map(|value| {
            let delta = value - mean;
            delta * delta
        })
        .sum::<f64>()
        / values.len() as f64;

    variance.sqrt()
}

#[cfg(test)]
mod tests {
    #[test]
    fn equal_latency_prefers_fresh_offsets() {
        let mut clock = super::RollingClock::new(12);
        for offset_ms in [0., 0., 0., 0., 0., 100., 100., 100., 100., 100., 100., 100.] {
            clock.record(super::TimeSyncSample {
                rtt_ms: 5.,
                offset_ms,
            });
        }
        assert_eq!(clock.snapshot().unwrap().offset_ms, 100.);
        assert_eq!(
            clock
                .record(super::TimeSyncSample {
                    rtt_ms: 30.,
                    offset_ms: 0.
                })
                .unwrap()
                .quality,
            super::ClockQuality::Bad
        );
    }
    use super::*;

    #[test]
    fn stale_readings_expire_and_do_not_bias_recovery() {
        use std::time::Duration;
        let mut clock = RollingClock::new(8);
        let t = Instant::now();
        clock.samples.push_back((
            t,
            TimeSyncSample {
                rtt_ms: 1.,
                offset_ms: 50.,
            },
        ));
        assert_eq!(
            clock
                .snapshot_at(t + Duration::from_secs(10))
                .unwrap()
                .quality,
            ClockQuality::Excellent
        );
        let later = t + Duration::from_millis(10001);
        assert_eq!(clock.snapshot_at(later).unwrap().quality, ClockQuality::Bad);
        clock.samples.push_back((
            later,
            TimeSyncSample {
                rtt_ms: 20.,
                offset_ms: 5.,
            },
        ));
        assert_eq!(clock.snapshot_at(later).unwrap().offset_ms, 5.);
    }

    #[test]
    fn rejects_unusable_readings() {
        let sample = TimeSyncSample {
            rtt_ms: 1.0,
            offset_ms: 0.0,
        };
        assert!(RollingClock::new(0).record(sample).is_none());
        assert!(RollingClock::new(3)
            .record(TimeSyncSample {
                offset_ms: f64::NAN,
                ..sample
            })
            .is_none());
        assert!(derive_sample(i64::MIN, i64::MAX, 0, 1).is_none());
    }

    #[test]
    fn derives_ntp_style_offset_from_ping_pong_times() {
        let sample = derive_sample(1_000, 1_050, 10_020, 10_022).unwrap();

        assert_eq!(sample.rtt_ms, 50.0);
        assert_eq!(sample.offset_ms, 8_996.0);
    }

    #[test]
    fn rejects_impossible_samples() {
        assert!(derive_sample(1_050, 1_000, 10_020, 10_022).is_none());
        assert!(derive_sample(1_000, 1_050, 10_022, 10_020).is_none());
    }

    #[test]
    fn keeps_a_snapshot_from_best_recent_samples() {
        let mut clock = RollingClock::new(20);

        clock.record(TimeSyncSample {
            rtt_ms: 300.0,
            offset_ms: 100.0,
        });

        assert!(clock.snapshot().is_none());

        for offset_ms in [41.0, 42.0, 43.0, 44.0, 45.0] {
            clock.record(TimeSyncSample {
                rtt_ms: 40.0,
                offset_ms,
            });
        }

        let snapshot = clock.snapshot().unwrap();
        assert_eq!(snapshot.offset_ms, 43.0);
        assert_eq!(snapshot.median_rtt_ms, 40.0);
        assert_eq!(snapshot.quality, ClockQuality::Good);
    }
}
