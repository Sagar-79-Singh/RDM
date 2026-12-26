use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

#[derive(Debug)]
pub struct Limiter {
    rate: Option<u64>,
    tokens: f64,
    last: Instant,
}
impl Default for Limiter {
    fn default() -> Self {
        Self {
            rate: None,
            tokens: 0.0,
            last: Instant::now(),
        }
    }
}
impl Limiter {
    pub fn acquire(&mut self, amount: usize, rate: Option<u64>) -> Option<Duration> {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last).as_secs_f64();
        self.last = now;
        if self.rate != rate {
            self.rate = rate;
            self.tokens = 0.0;
        }
        let Some(rate) = rate.filter(|r| *r > 0) else {
            return None;
        };
        let burst = (rate as f64 / 4.0).clamp(1.0, 65_536.0);
        self.tokens = (self.tokens + elapsed * rate as f64).min(burst.max(amount as f64));
        if self.tokens >= amount as f64 {
            self.tokens -= amount as f64;
            return None;
        }
        let wait = (amount as f64 - self.tokens) / rate as f64;
        Some(Duration::from_secs_f64(wait.max(0.001)))
    }
}

pub async fn wait(
    limiter: &parking_lot::Mutex<Limiter>,
    amount: usize,
    rate: Option<u64>,
    cancel: &CancellationToken,
) -> bool {
    loop {
        if cancel.is_cancelled() {
            return false;
        }
        let delay = limiter.lock().acquire(amount, rate);
        if let Some(delay) = delay {
            tokio::select! { _ = cancel.cancelled() => return false, _ = tokio::time::sleep(delay.min(Duration::from_secs(2))) => {} }
        } else {
            return true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unlimited_is_immediate() {
        assert!(Limiter::default().acquire(100, None).is_none());
    }
}
