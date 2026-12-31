//! 只有传输队列的请求具有方向额度。绑定在单次尝试的异步作用域，
//! 上传在构造请求体时取出句柄，因为 HTTP 客户端可在另一个任务中轮询它。
use std::{
    future::Future,
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{Mutex, watch},
    time::Instant,
};

#[derive(Clone)]
pub struct Bandwidth {
    rate: watch::Sender<u64>,
    bucket: Arc<Mutex<Bucket>>,
}

#[derive(Default)]
struct Bucket {
    // 定点数保留不足一个字节的余量，最高额度为配置的一秒字节数。
    credit: u64,
    rate: u64,
    last: Option<Instant>,
}

const UNIT: u64 = 1_000_000_000;

impl Bucket {
    fn grant(&mut self, rate: u64, requested: usize, now: Instant) -> Result<usize, Duration> {
        let Some(last) = self.last.replace(now) else {
            self.rate = rate;
            self.credit = rate * UNIT;
            return self.debit(requested);
        };
        let elapsed = now
            .saturating_duration_since(last)
            .as_nanos()
            .min(UNIT as u128) as u64;
        self.credit = if self.rate == 0 {
            rate * UNIT
        } else {
            (self.credit + self.rate * elapsed)
                .min(self.rate * UNIT)
                .min(rate * UNIT)
        };
        self.rate = rate;
        self.debit(requested)
    }

    fn debit(&mut self, requested: usize) -> Result<usize, Duration> {
        if self.rate == 0 {
            return Ok(requested);
        }
        // 单次不超过约 1/40 秒额度，避免弱网下一个大块独占预算。
        let n = requested.min((self.rate / 40).max(1) as usize);
        let cost = n as u64 * UNIT;
        if self.credit >= cost {
            self.credit -= cost;
            Ok(n)
        } else {
            Err(Duration::from_nanos(
                (cost - self.credit).div_ceil(self.rate),
            ))
        }
    }
}

impl Default for Bandwidth {
    fn default() -> Self {
        Self {
            rate: watch::channel(0).0,
            bucket: Default::default(),
        }
    }
}
impl Bandwidth {
    /// 配置有变化时唤醒等待任务并返回 true。
    pub fn set_kib_per_second(&self, kib: u32) -> bool {
        assert!(kib <= 1024 * 1024, "限速超出 1 GiB/s");
        let next = u64::from(kib) * 1024;
        self.rate.send_if_modified(|rate| {
            if *rate == next {
                return false;
            }
            *rate = next;
            true
        })
    }

    pub async fn scope<T>(&self, waiting: Arc<AtomicBool>, future: impl Future<Output = T>) -> T {
        // 作用域取消时关闭发送端，取消 HTTP 客户端里尚在等待的请求体。
        let (_alive, cancelled) = watch::channel(());
        let traffic = Traffic {
            limiter: self.clone(),
            waiting,
            cancelled,
        };
        ACTIVE.scope(traffic, future).await
    }
}

tokio::task_local! {static ACTIVE: Traffic;}

#[derive(Clone)]
pub(super) struct Traffic {
    limiter: Bandwidth,
    waiting: Arc<AtomicBool>,
    cancelled: watch::Receiver<()>,
}

impl Traffic {
    pub fn current() -> Option<Self> {
        ACTIVE.try_with(Clone::clone).ok()
    }

    pub async fn acquire(&mut self, requested: usize) -> io::Result<usize> {
        let limiter = &self.limiter;
        if *limiter.rate.borrow() == 0 && self.cancelled.has_changed().is_ok() {
            return Ok(requested);
        }
        let mut rate = limiter.rate.subscribe();
        self.waiting.store(true, Ordering::Release);
        let result = tokio::select! {
            biased;
            _=self.cancelled.changed()=>Err(io::Error::new(io::ErrorKind::Interrupted,"传输尝试已停止")),
            n=async {
                // Tokio mutex 按请求顺序分配。持异步锁等待额度，取消会自动释放排队位置。
                let mut bucket=limiter.bucket.lock().await;
                loop {
                    let limit=*rate.borrow_and_update();
                    match bucket.grant(limit,requested,Instant::now()) {
                        Ok(n)=>return n,
                        Err(delay)=>tokio::select! {
                            _=tokio::time::sleep(delay)=>{},
                            changed=rate.changed()=>changed.expect("限速器在使用时被释放"),
                        }
                    }
                }
            }=>Ok(n)
        };
        self.waiting.store(false, Ordering::Release);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direction_budget_includes_all_writers_and_caps_idle_bursts() {
        let start = Instant::now();
        let mut b = Bucket::default();
        for rate in [1024, 1 << 20, 2 << 20, 1 << 30] {
            let mut totals = [0u64; 2];
            let mut t = start;
            let end = t + Duration::from_secs(35);
            let warm = t + Duration::from_secs(5);
            b.last = None;
            let mut i = 0;
            while t < end {
                match b.grant(rate, 65536, t) {
                    Ok(amount) => {
                        if t >= warm {
                            totals[i] += amount as u64
                        }
                        i = 1 - i;
                    }
                    Err(wait) => t += wait,
                }
            }
            assert!(totals.iter().all(|&n| n > 0));
            let ratio = (totals[0] + totals[1]) as f64 / (30 * rate) as f64;
            assert!((0.9..=1.05).contains(&ratio));
            let t = end + Duration::from_secs(100);
            let mut total = 0;
            while let Ok(bytes) = b.grant(rate, 65536, t) {
                total += bytes as u64
            }
            assert!(total <= rate);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn two_uploads_and_two_downloads_use_independent_shared_rates() {
        let start = Instant::now();
        let up = Bandwidth::default();
        let down = Bandwidth::default();
        up.set_kib_per_second(1024);
        down.set_kib_per_second(2048);
        let worker = |limiter: Bandwidth| async move {
            limiter
                .scope(Default::default(), async {
                    let mut stream = Traffic::current().unwrap();
                    let mut bytes = 0u64;
                    loop {
                        let n = stream.acquire(65536).await.unwrap();
                        let t = start.elapsed().as_secs();
                        if t >= 35 {
                            break;
                        }
                        if t >= 5 {
                            bytes += n as u64;
                        }
                    }
                    bytes
                })
                .await
        };
        let (a, b, c, d) = tokio::join!(
            worker(up.clone()),
            worker(up),
            worker(down.clone()),
            worker(down)
        );
        assert!([a, b, c, d].into_iter().all(|n| n > 0));
        for (total, cap) in [(a + b, 1024), (c + d, 2048)] {
            let ratio = total as f64 / (cap * 1024 * 30) as f64;
            assert!((0.9..=1.05).contains(&ratio), "rate ratio={ratio}");
        }
    }

    #[tokio::test]
    async fn removing_limit_wakes_waiter_and_scope_exit_cancels_detached_body() {
        let limiter = Bandwidth::default();
        limiter.set_kib_per_second(1);
        let waiting = Arc::new(AtomicBool::new(false));
        let mut body = limiter
            .scope(waiting.clone(), async {
                let mut body = Traffic::current().unwrap();
                for _ in 0..40 {
                    assert_eq!(body.acquire(1000).await.unwrap(), 25);
                }
                let (size, _) = tokio::join!(body.acquire(1024), async {
                    assert!(waiting.load(Ordering::Acquire));
                    limiter.set_kib_per_second(0)
                });
                assert_eq!(size.unwrap(), 1024);
                body
            })
            .await;
        assert!(!waiting.load(Ordering::Acquire));
        assert_eq!(
            body.acquire(1).await.unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert!(Traffic::current().is_none());
    }
}
