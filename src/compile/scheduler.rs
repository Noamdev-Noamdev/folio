//! Autocompile scheduler: idle debounce + adaptive interval, never overlapping.
//!
//! * After the user stops typing for `debounce`, compile.
//! * While typing continuously, compile at most every
//!   `n = clamp(factor * last_compile_duration, min, max)` (measured from the first
//!   edit that is not yet compiled).
//! * Only one compile at a time; edits during a compile cause exactly one follow-up.

use std::time::{Duration, Instant};

use crate::config::AutoCompileConfig;

#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    /// Start a compile now.
    Compile,
    /// Nothing to do until this moment (repaint then).
    WaitUntil(Instant),
    /// Nothing pending.
    Idle,
}

#[derive(Debug)]
pub struct Scheduler {
    pub debounce: Duration,
    pub min: Duration,
    pub max: Duration,
    pub factor: f32,
    last_edit: Option<Instant>,
    /// First edit since the last compile started.
    dirty_since: Option<Instant>,
    running: bool,
    last_duration: Duration,
}

impl Scheduler {
    pub fn new(cfg: &AutoCompileConfig) -> Self {
        let mut s = Self {
            debounce: Duration::ZERO,
            min: Duration::ZERO,
            max: Duration::ZERO,
            factor: 1.5,
            last_edit: None,
            dirty_since: None,
            running: false,
            last_duration: Duration::from_millis(800),
        };
        s.configure(cfg);
        s
    }

    pub fn configure(&mut self, cfg: &AutoCompileConfig) {
        self.debounce = Duration::from_millis(cfg.debounce_ms);
        self.min = Duration::from_millis(cfg.min_interval_ms);
        self.max = Duration::from_millis(cfg.max_interval_ms.max(cfg.min_interval_ms));
        self.factor = cfg.factor.max(0.1);
    }

    /// The current continuous-typing interval n.
    pub fn interval(&self) -> Duration {
        self.last_duration.mul_f32(self.factor).clamp(self.min, self.max)
    }

    pub fn on_edit(&mut self, now: Instant) {
        self.last_edit = Some(now);
        if self.dirty_since.is_none() {
            self.dirty_since = Some(now);
        }
    }

    /// Mark everything as compiled (e.g. after a manual compile started).
    pub fn on_started(&mut self) {
        self.running = true;
        self.dirty_since = None;
    }

    pub fn on_finished(&mut self, duration: Duration) {
        self.running = false;
        self.last_duration = duration;
    }

    /// A compile ended that shouldn't influence n (background full build).
    pub fn on_finished_keep(&mut self) {
        self.running = false;
    }

    pub fn has_pending(&self) -> bool {
        self.dirty_since.is_some()
    }

    pub fn poll(&self, now: Instant) -> Decision {
        let Some(dirty_since) = self.dirty_since else { return Decision::Idle };
        if self.running {
            // A follow-up is pending; we'll be polled again when the compile finishes.
            return Decision::Idle;
        }
        let last_edit = self.last_edit.unwrap_or(dirty_since);
        let idle_at = last_edit + self.debounce;
        let continuous_at = dirty_since + self.interval();
        if now >= idle_at || now >= continuous_at {
            Decision::Compile
        } else {
            Decision::WaitUntil(idle_at.min(continuous_at))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> AutoCompileConfig {
        AutoCompileConfig { enabled: true, debounce_ms: 800, min_interval_ms: 1500, max_interval_ms: 10_000, factor: 1.5 }
    }
    fn ms(x: u64) -> Duration {
        Duration::from_millis(x)
    }

    #[test]
    fn idle_debounce() {
        let t0 = Instant::now();
        let mut s = Scheduler::new(&cfg());
        assert_eq!(s.poll(t0), Decision::Idle);
        s.on_edit(t0);
        assert_eq!(s.poll(t0 + ms(100)), Decision::WaitUntil(t0 + ms(800)));
        assert_eq!(s.poll(t0 + ms(800)), Decision::Compile);
    }

    #[test]
    fn continuous_typing_uses_adaptive_interval() {
        let t0 = Instant::now();
        let mut s = Scheduler::new(&cfg());
        s.on_finished(ms(4000)); // slow document: n = 6 s
        assert_eq!(s.interval(), ms(6000));
        // Type every 200 ms; debounce never fires.
        let mut t = t0;
        let mut compiled_at = None;
        for _ in 0..40 {
            s.on_edit(t);
            if s.poll(t) == Decision::Compile {
                compiled_at = Some(t);
                break;
            }
            t += ms(200);
        }
        assert_eq!(compiled_at, Some(t0 + ms(6000)));
    }

    #[test]
    fn fast_doc_clamped_to_min() {
        let mut s = Scheduler::new(&cfg());
        s.on_finished(ms(300));
        assert_eq!(s.interval(), ms(1500));
        s.on_finished(ms(60_000));
        assert_eq!(s.interval(), ms(10_000));
    }

    #[test]
    fn no_overlap_and_one_followup() {
        let t0 = Instant::now();
        let mut s = Scheduler::new(&cfg());
        s.on_edit(t0);
        assert_eq!(s.poll(t0 + ms(900)), Decision::Compile);
        s.on_started();
        // Edits while compiling: nothing starts.
        s.on_edit(t0 + ms(1000));
        s.on_edit(t0 + ms(1100));
        assert_eq!(s.poll(t0 + ms(5000)), Decision::Idle);
        assert!(s.has_pending());
        s.on_finished(ms(1000));
        // Follow-up compile is due right away (debounce passed during compile).
        assert_eq!(s.poll(t0 + ms(5000)), Decision::Compile);
        s.on_started();
        s.on_finished(ms(1000));
        assert_eq!(s.poll(t0 + ms(9000)), Decision::Idle);
    }
}
