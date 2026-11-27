//! Warm TeX processes. MiKTeX needs ~0.3 s just to start pdflatex, on every pass.
//! So the next process is started ahead of time: without a file name on the command
//! line it waits at TeX's `**` prompt, and we send the file name on stdin as soon as
//! a compile is due. The startup then happens while the user is still typing.
//!
//! A waiting process has not opened any file yet (not even the format or the log),
//! so it never gets in the way of a running compile with the same job name. When
//! Folio exits, stdin closes and the process ends by itself.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, Once};
use std::time::{Duration, Instant};

/// Everything that is fixed when the process starts (all but the input file).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TexSpec {
    pub exe: String,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub args: Vec<String>,
}

impl TexSpec {
    fn command(&self) -> Command {
        let mut c = super::hidden_command(&self.exe);
        c.current_dir(&self.cwd);
        for (k, v) in &self.env {
            c.env(k, v);
        }
        c.args(&self.args);
        c
    }
}

struct Warm {
    spec: TexSpec,
    child: Child,
    stdin: ChildStdin,
    born: Instant,
}

static POOL: Mutex<Vec<Warm>> = Mutex::new(Vec::new());
static REAPER: Once = Once::new();
/// Compiles that used a warm process (for tests and diagnostics).
static HITS: AtomicUsize = AtomicUsize::new(0);

/// A waiting process that isn't used within this time is stopped (so it doesn't keep
/// the project folder in use after you have moved on).
const MAX_IDLE: Duration = Duration::from_secs(90);
/// Full build (auto/manual), fast preview with and without format: a few kinds at most.
const MAX_POOL: usize = 4;

#[cfg(test)]
pub fn hits() -> usize {
    HITS.load(Ordering::Relaxed)
}

fn kill(mut w: Warm) {
    drop(w.stdin);
    let _ = w.child.kill();
    let _ = w.child.wait();
}

/// Stop all waiting processes.
pub fn clear() {
    let all: Vec<Warm> = std::mem::take(&mut *POOL.lock().unwrap_or_else(|e| e.into_inner()));
    all.into_iter().for_each(kill);
}

fn take(spec: &TexSpec) -> Option<Warm> {
    let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    while let Some(i) = pool.iter().position(|w| &w.spec == spec) {
        let mut w = pool.remove(i);
        if matches!(w.child.try_wait(), Ok(None)) {
            return Some(w);
        }
        kill(w);
    }
    None
}

/// Start a waiting process for `spec`, unless one is already there.
pub fn prewarm(spec: &TexSpec) {
    {
        let pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
        if pool.iter().any(|w| &w.spec == spec) {
            return;
        }
    }
    let mut c = spec.command();
    c.stdin(Stdio::piped());
    let Ok(mut child) = c.spawn() else { return };
    let Some(stdin) = child.stdin.take() else {
        let _ = child.kill();
        return;
    };
    let mut evicted = Vec::new();
    {
        let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
        pool.push(Warm { spec: spec.clone(), child, stdin, born: Instant::now() });
        while pool.len() > MAX_POOL {
            evicted.push(pool.remove(0));
        }
    }
    evicted.into_iter().for_each(kill);
    REAPER.call_once(|| {
        let _ = std::thread::Builder::new().name("tex-reaper".into()).spawn(|| loop {
            std::thread::sleep(Duration::from_secs(10));
            let old: Vec<Warm> = {
                let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
                let (old, keep) = std::mem::take(&mut *pool).into_iter().partition(|w| w.born.elapsed() > MAX_IDLE);
                *pool = keep;
                old
            };
            old.into_iter().for_each(kill);
        });
    });
}

/// The first line TeX reads: a file name, quoted when it contains spaces.
fn first_line(input: &str) -> String {
    if input.contains(' ') {
        format!("\"{input}\"")
    } else {
        input.to_string()
    }
}

/// Run TeX on `input`. With `warm`, use a waiting process when one matches and start
/// the next one right away (it boots while this compile runs).
pub fn run(spec: &TexSpec, input: &str, cancel: &AtomicBool, timeout: Duration, warm: bool) -> Result<bool, String> {
    let mut child = None;
    if warm {
        if let Some(mut w) = take(spec) {
            if writeln!(w.stdin, "{}", first_line(input)).and_then(|_| w.stdin.flush()).is_ok() {
                drop(w.stdin);
                HITS.fetch_add(1, Ordering::Relaxed);
                child = Some(w.child);
            } else {
                let _ = w.child.kill();
                let _ = w.child.wait();
            }
        }
    }
    let child = match child {
        Some(c) => c,
        None => {
            let mut c = spec.command();
            c.arg(input);
            c.spawn().map_err(|e| format!("Kon {:?} niet starten: {e}", spec.exe))?
        }
    };
    if warm {
        prewarm(spec);
    }
    super::wait_child(child, cancel, timeout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(first_line(".folio/shadow/main.tex"), ".folio/shadow/main.tex");
        assert_eq!(first_line("my thesis.tex"), "\"my thesis.tex\"");
    }
}
