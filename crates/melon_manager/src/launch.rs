//! Runs a project's editor or player through `cargo run`, with a live log,
//! build progress and cancel.

use std::collections::VecDeque;
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

use melon_core::package::kill_tree;

const MAX_LINES: usize = 2000;
/// How long after exit the reader threads get to hand over the last lines.
const EXIT_GRACE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Target {
    Editor,
    Player,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Phase {
    /// `0, 0` = progress not known yet.
    Building {
        done: u32,
        total: u32,
    },
    Running,
    Exited {
        code: i32,
        ran: bool,
    },
    Cancelled,
}

pub struct Launch {
    child: Child,
    rx: Receiver<String>,
    lines: VecDeque<String>,
    /// Lines ever received (the log keeps only the last `MAX_LINES`).
    pushed: usize,
    phase: Phase,
    started: Instant,
    ran: bool,
    /// Exit code and the deadline for the pipes to reach EOF.
    exiting: Option<(i32, Instant)>,
    /// Tests: phases handed out one per `poll`, ending the real child's say.
    #[cfg(test)]
    script: Option<VecDeque<Phase>>,
}

/// Cargo jobs for a build the manager starts: two cores stay free, at least 1.
/// The user's own `CARGO_BUILD_JOBS` wins (`None`: leave it alone).
pub fn build_jobs(existing: Option<std::ffi::OsString>, cores: usize) -> Option<String> {
    existing
        .is_none()
        .then(|| cores.saturating_sub(2).max(1).to_string())
}

impl Launch {
    pub fn spawn(
        project: &Path,
        crate_name: &str,
        target: Target,
        cargo: &Path,
        manager_exe: &Path,
    ) -> Result<Launch, String> {
        let suffix = match target {
            Target::Editor => "editor",
            Target::Player => "player",
        };
        let mut cmd = Command::new(cargo);
        cmd.args(["run", "-p", &format!("{crate_name}_{suffix}")])
            .current_dir(project)
            .env("MELON_MANAGER_EXE", manager_exe)
            .env("CARGO_TERM_PROGRESS_WHEN", "always")
            .env("CARGO_TERM_PROGRESS_WIDTH", "80");
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        if let Some(jobs) = build_jobs(std::env::var_os("CARGO_BUILD_JOBS"), cores) {
            cmd.env("CARGO_BUILD_JOBS", jobs);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        Self::start(cmd)
    }

    fn start(mut cmd: Command) -> Result<Launch, String> {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Cannot start cargo: {e}. Is Rust installed?"))?;
        let (tx, rx) = channel();
        if let Some(out) = child.stdout.take() {
            read_lines(out, tx.clone());
        }
        if let Some(err) = child.stderr.take() {
            read_lines(err, tx);
        }
        Ok(Launch {
            child,
            rx,
            lines: VecDeque::new(),
            pushed: 0,
            phase: Phase::Building { done: 0, total: 0 },
            started: Instant::now(),
            ran: false,
            exiting: None,
            #[cfg(test)]
            script: None,
        })
    }

    /// Drains new log lines, updates the phase and checks whether the child exited.
    pub fn poll(&mut self) -> &Phase {
        #[cfg(test)]
        if let Some(script) = &mut self.script {
            if let Some(p) = script.pop_front() {
                self.phase = p;
            }
            return &self.phase;
        }
        if matches!(self.phase, Phase::Exited { .. } | Phase::Cancelled) {
            return &self.phase;
        }
        let disconnected = self.drain();
        if self.exiting.is_none()
            && let Ok(Some(status)) = self.child.try_wait()
        {
            self.exiting = Some((status.code().unwrap_or(-1), Instant::now() + EXIT_GRACE));
        }
        // The reader threads may still hold the last lines: wait for EOF, but
        // not for a grandchild that keeps the pipes open.
        if let Some((code, deadline)) = self.exiting
            && (disconnected || Instant::now() >= deadline)
        {
            self.phase = Phase::Exited {
                code,
                ran: self.ran,
            };
        }
        &self.phase
    }

    /// Tests: a launch that walks through `phases`, one per `poll`.
    #[cfg(test)]
    pub fn fake(phases: Vec<Phase>) -> Launch {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", "launch::tests::fake_cargo_entry"]);
        let mut l = Launch::start(cmd).unwrap();
        l.script = Some(phases.into());
        l
    }

    pub fn lines(&self) -> &VecDeque<String> {
        &self.lines
    }

    pub fn pushed(&self) -> usize {
        self.pushed
    }

    pub fn cancel(&mut self) {
        if matches!(self.phase, Phase::Exited { .. } | Phase::Cancelled) {
            return;
        }
        kill_tree(&mut self.child);
        self.phase = Phase::Cancelled;
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// Moves queued lines into the log; true once both readers are done.
    fn drain(&mut self) -> bool {
        loop {
            match self.rx.try_recv() {
                Ok(line) => self.push_line(line),
                Err(TryRecvError::Empty) => return false,
                Err(TryRecvError::Disconnected) => return true,
            }
        }
    }

    pub(crate) fn push_line(&mut self, line: String) {
        if is_running_line(&line) {
            self.ran = true;
            self.phase = Phase::Running;
        } else if let (Phase::Building { .. }, Some((done, total))) =
            (&self.phase, parse_progress(&line))
        {
            self.phase = Phase::Building { done, total };
        }
        if self.lines.len() == MAX_LINES {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
        self.pushed += 1;
    }
}

/// Reads `pipe` until EOF, sending lines split on `\n` and `\r` (cargo's
/// progress bar redraws with `\r`). Invalid UTF-8 is replaced, never an error.
fn read_lines(mut pipe: impl Read + Send + 'static, tx: Sender<String>) {
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        let mut line = Vec::new();
        let send = |line: &mut Vec<u8>| {
            if !line.is_empty() {
                let _ = tx.send(String::from_utf8_lossy(line).into_owned());
                line.clear();
            }
        };
        while let Ok(n) = pipe.read(&mut buf) {
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                if b == b'\n' || b == b'\r' {
                    send(&mut line);
                } else {
                    line.push(b);
                }
            }
        }
        send(&mut line);
    });
}

/// `"    Building [=====>  ] 212/365: naga"` -> `(212, 365)`.
pub fn parse_progress(line: &str) -> Option<(u32, u32)> {
    let rest = line.trim().strip_prefix("Building [")?;
    let rest = rest[rest.find(']')? + 1..].trim();
    let counts = rest.split(':').next()?;
    let (done, total) = counts.split_once('/')?;
    Some((done.trim().parse().ok()?, total.trim().parse().ok()?))
}

pub fn is_running_line(line: &str) -> bool {
    line.trim().starts_with("Running `")
}

pub fn first_error(lines: &VecDeque<String>) -> Option<usize> {
    lines.iter().position(|l| l.starts_with("error"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_jobs_leaves_two_cores() {
        assert_eq!(build_jobs(None, 16), Some("14".into()));
        assert_eq!(build_jobs(None, 2), Some("1".into()));
        assert_eq!(build_jobs(None, 1), Some("1".into()));
        assert_eq!(build_jobs(Some("3".into()), 16), None);
    }

    fn fake(mode: &str) -> Command {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "launch::tests::fake_cargo_entry",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("MELON_FAKE_CARGO", mode);
        cmd
    }

    /// Acts as the fake cargo when the test binary is re-run with `MELON_FAKE_CARGO`.
    #[test]
    fn fake_cargo_entry() {
        use std::io::Write;
        let Ok(mode) = std::env::var("MELON_FAKE_CARGO") else {
            return;
        };
        match mode.as_str() {
            "spam" => {
                let mut err = std::io::BufWriter::new(std::io::stderr().lock());
                for i in 0..200_000 {
                    writeln!(err, "line {i}").unwrap();
                }
            }
            "sleep_child" => {
                let mut grandchild = fake("sleep")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .unwrap();
                eprintln!("GRANDCHILD {}", grandchild.id());
                let _ = grandchild.wait();
            }
            "tail" => {
                let mut err = std::io::BufWriter::new(std::io::stderr().lock());
                for i in 0..5000 {
                    writeln!(err, "line {i}").unwrap();
                }
                writeln!(err, "error: boom").unwrap();
                err.flush().unwrap();
                std::process::exit(101);
            }
            _ => std::thread::sleep(Duration::from_secs(60)),
        }
    }

    fn pid_alive(pid: u32) -> bool {
        if cfg!(windows) {
            let out = Command::new("tasklist")
                .args(["/FI", &format!("PID eq {pid}"), "/NH"])
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).contains(&pid.to_string())
        } else {
            Command::new("kill")
                .args(["-0", &pid.to_string()])
                .status()
                .is_ok_and(|s| s.success())
        }
    }

    #[test]
    fn progress_parses() {
        assert_eq!(
            parse_progress("    Building [=====>  ] 212/365: naga"),
            Some((212, 365))
        );
        assert_eq!(parse_progress("Building [==>   ] 3/10"), Some((3, 10)));
        assert_eq!(parse_progress("   Compiling naga v0.1"), None);
        assert_eq!(parse_progress("Building [junk"), None);
    }

    #[test]
    fn running_line_detected() {
        assert!(is_running_line("     Running `target/debug/x.exe`"));
        assert!(!is_running_line("   Compiling x"));
    }

    #[test]
    fn first_error_finds_error_lines() {
        let lines: VecDeque<String> = ["a", "warning: b", "error[E0432]: c", "error: d"]
            .map(String::from)
            .into();
        assert_eq!(first_error(&lines), Some(2));
        assert_eq!(first_error(&VecDeque::new()), None);
    }

    #[test]
    fn lines_capped_at_2000() {
        let mut l = Launch::start(fake("sleep")).unwrap();
        l.cancel();
        for i in 0..2500 {
            l.push_line(format!("l{i}"));
        }
        assert_eq!(l.lines().len(), 2000);
        assert_eq!(l.lines().front().unwrap(), "l500");
    }

    #[test]
    fn missing_cargo_message() {
        let err = Launch::spawn(
            Path::new("."),
            "x",
            Target::Editor,
            Path::new("C:/no/cargo.exe"),
            Path::new("m.exe"),
        )
        .err()
        .unwrap();
        assert!(err.starts_with("Cannot start cargo:"), "{err}");
    }

    #[test]
    fn drains_long_output() {
        let mut l = Launch::start(fake("spam")).unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        while !matches!(l.poll(), Phase::Exited { .. }) {
            assert!(Instant::now() < end, "did not exit");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            l.poll(),
            &Phase::Exited {
                code: 0,
                ran: false
            }
        );
        assert!(l.lines().iter().any(|s| s == "line 199999"));
    }

    #[test]
    fn last_lines_survive_exit() {
        let mut l = Launch::start(fake("tail")).unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        while !matches!(l.poll(), Phase::Exited { .. }) {
            assert!(Instant::now() < end, "did not exit");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            l.poll(),
            &Phase::Exited {
                code: 101,
                ran: false
            }
        );
        let i = first_error(l.lines()).expect("error line kept");
        assert_eq!(l.lines()[i], "error: boom");
    }

    #[test]
    fn cancel_kills_tree() {
        let mut l = Launch::start(fake("sleep_child")).unwrap();
        let end = Instant::now() + Duration::from_secs(15);
        let pid = loop {
            l.poll();
            if let Some(p) = l
                .lines()
                .iter()
                .find_map(|s| s.strip_prefix("GRANDCHILD ")?.parse::<u32>().ok())
            {
                break p;
            }
            assert!(Instant::now() < end, "no GRANDCHILD line");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(pid_alive(pid));
        l.cancel();
        assert_eq!(l.poll(), &Phase::Cancelled);
        let end = Instant::now() + Duration::from_secs(2);
        while pid_alive(pid) {
            assert!(Instant::now() < end, "grandchild still alive");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}
