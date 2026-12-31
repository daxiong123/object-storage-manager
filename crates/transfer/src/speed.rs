//! 每次运行单独采样，保留五秒内的通知点和窗口起点之前的最后一个点。
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const WINDOW: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Speed {
    last: Instant,
    bytes: u64,
    span: Duration,
    elapsed: Duration,
    enough_progress: bool,
}

impl Speed {
    #[cfg(feature = "test-support")]
    pub fn from_samples(samples: &[(Instant, u64)]) -> Self {
        let mut sampler = Sampler::default();
        samples
            .iter()
            .map(|&(t, bytes)| sampler.record(t, bytes))
            .last()
            .expect("至少一个速度样本")
    }

    pub fn expires(self) -> Instant {
        self.last + WINDOW
    }
    pub fn bytes_per_second(self, now: Instant) -> Option<f64> {
        if !self.enough_progress
            || self.bytes == 0
            || self.span < Duration::from_secs(1)
            || now >= self.expires()
        {
            return None;
        }
        Some(self.bytes as f64 / self.span.as_secs_f64())
    }
    pub fn remaining(self, now: Instant, done: u64, total: Option<u64>) -> Option<u64> {
        let left = total?.checked_sub(done)?;
        if left == 0 || self.elapsed < Duration::from_secs(3) {
            return None;
        }
        Some((left as f64 / self.bytes_per_second(now)?).ceil() as u64)
    }
}

#[derive(Default)]
pub(super) struct Sampler {
    start: Option<Instant>,
    points: VecDeque<(Instant, u64)>,
}

impl Sampler {
    pub fn record(&mut self, now: Instant, done: u64) -> Speed {
        let start = *self.start.get_or_insert(now);
        // 五秒停顿后从一个新的样本开始，避免把停顿前的吞吐量带到恢复后的首个点。
        if self
            .points
            .back()
            .is_some_and(|&(t, n)| now.duration_since(t) >= WINDOW || done < n)
        {
            self.points.clear();
            self.start = Some(now);
        }
        if let Some(&(t, n)) = self.points.back()
            && n == done
        {
            return self.rate(t, n, start);
        }
        while self
            .points
            .get(1)
            .is_some_and(|&(t, _)| now.duration_since(t) >= WINDOW)
        {
            self.points.pop_front();
        }
        self.points.push_back((now, done));
        self.rate(now, done, self.start.expect("采样已有起点"))
    }
    fn rate(&self, now: Instant, done: u64, start: Instant) -> Speed {
        let &(a, n) = self.points.front().expect("采样队列不能为空");
        let span = now.duration_since(a).min(WINDOW);
        let mut bytes = done - n;
        if now.duration_since(a) > WINDOW {
            let &(b, m) = &self.points[1];
            let preceding = now.duration_since(a) - WINDOW;
            let fraction = preceding.as_secs_f64() / b.duration_since(a).as_secs_f64();
            bytes = bytes.saturating_sub(((m - n) as f64 * fraction).round() as u64);
        }
        // 零点是计时基准，不当成一次字节进展。
        let enough_progress = self
            .points
            .get(usize::from(n == 0))
            .is_some_and(|&(at, _)| now.duration_since(at) >= Duration::from_secs(1));
        Speed {
            last: now,
            span,
            bytes,
            elapsed: now.duration_since(start),
            enough_progress,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rate_and_eta_use_actual_sample_time_and_drop_stale_samples() {
        let mut sampler = Sampler::default();
        let t = Instant::now();
        let mib = 1 << 20;
        for i in 0..=5 {
            let now = t + Duration::from_secs(i);
            let done = 4 * mib * i;
            let s = sampler.record(now, done);
            assert_eq!(s.bytes_per_second(now), (i > 1).then_some((4 * mib) as f64));
            assert_eq!(
                s.remaining(now, done, Some(100 * mib)),
                (i >= 3).then_some(25 - i)
            );
            assert!(s.remaining(now, done, None).is_none());
            assert!(s.remaining(now, done, Some(done)).is_none());
            assert!(s.bytes_per_second(now + WINDOW).is_none());
        }
        let now = t + Duration::from_secs(11);
        assert!(
            sampler
                .record(now, 60 * mib)
                .bytes_per_second(now)
                .is_none()
        );
    }
    #[test]
    fn rolling_window_does_not_accumulate_or_count_an_old_burst() {
        let mut sampler = Sampler::default();
        let t = Instant::now();
        let mut done = 0;
        for i in 0..=200 {
            let now = t + Duration::from_millis(i * 109);
            done += if i < 100 { 10900 } else { 109 };
            let s = sampler.record(now, done);
            if i >= 150 {
                assert!((s.bytes_per_second(now).unwrap() - 1000.).abs() < 0.25);
                assert_eq!(s.remaining(now, done, Some(done + 1001)), Some(2));
            }
        }
        assert!(sampler.points.len() < 50);
    }
}
