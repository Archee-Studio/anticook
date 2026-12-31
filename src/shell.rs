use std::{
    env,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Default)]
pub struct Shell {
    stop: Arc<AtomicBool>,
    gentle: bool,
}

#[derive(Debug, Default)]
pub struct Said {
    pub out: String,
    pub err: String,
}

const PATIENCE: Duration = Duration::from_secs(30);
const BEAT: Duration = Duration::from_millis(20);

impl Shell {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn gentle(&self) -> Self {
        Self { gentle: true, ..self.clone() }
    }

    pub fn ask(&self, command: &mut Command, input: &str, lines: usize) -> io::Result<Said> {
        let mut child = command
            .current_dir(env::temp_dir())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let said = self.listen(&mut child, input, lines);
        if self.gentle && said.is_err() {
            return said;
        }
        let _ = child.kill();
        let _ = child.wait();
        said
    }

    fn listen(&self, child: &mut Child, input: &str, lines: usize) -> io::Result<Said> {
        let mut stdin = child.stdin.take();
        if let Some(pipe) = &mut stdin {
            pipe.write_all(input.as_bytes())?;
        }
        if input.is_empty() {
            stdin = None;
        }
        let (send, hear) = mpsc::channel();
        if let Some(pipe) = child.stdout.take() {
            follow(pipe, true, send.clone());
        }
        if let Some(pipe) = child.stderr.take() {
            follow(pipe, false, send);
        }
        let (start, mut out, mut err) = (Instant::now(), Vec::new(), Vec::new());
        loop {
            if self.stop.load(Ordering::Relaxed) || start.elapsed() > PATIENCE {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "no answer in time"));
            }
            match hear.recv_timeout(BEAT) {
                Ok((true, bytes)) => out.extend(bytes),
                Ok((false, bytes)) => err.extend(bytes),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if !input.is_empty() && answers(&out) >= lines {
                break;
            }
        }
        drop(stdin);
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        Ok(Said { out: text(&out), err: text(&err) })
    }
}

fn answers(out: &[u8]) -> usize {
    let whole = out.iter().rposition(|byte| *byte == b'\n').unwrap_or(0);
    let known = |line: &&[u8]| line.windows(5).any(|part| part == b"\"id\":");
    out[..whole].split(|byte| *byte == b'\n').filter(known).count()
}

fn follow(mut pipe: impl Read + Send + 'static, out: bool, send: mpsc::Sender<(bool, Vec<u8>)>) {
    thread::spawn(move || {
        let mut bytes = [0; 16384];
        while let Ok(count @ 1..) = pipe.read(&mut bytes) {
            if send.send((out, bytes[..count].to_vec())).is_err() {
                return;
            }
        }
    });
}

pub fn find(program: &str) -> Option<PathBuf> {
    let ends: &[&str] = if cfg!(windows) { &["exe", "cmd", "bat"] } else { &[""] };
    env::split_paths(&env::var_os("PATH")?)
        .flat_map(|folder| ends.iter().map(move |end| folder.join(program).with_extension(end)))
        .find(|path| runs(path))
}

#[cfg(unix)]
fn runs(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata().is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn runs(path: &Path) -> bool {
    path.is_file()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(text: &str) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", text]);
        command
    }

    #[test]
    fn it_hears_both_sides() -> io::Result<()> {
        let said = Shell::default().ask(&mut sh("echo yes; echo no >&2"), "", 0)?;
        assert_eq!((said.out.as_str(), said.err.as_str()), ("yes\n", "no\n"));
        Ok(())
    }

    #[test]
    fn it_leaves_once_every_question_is_answered() -> io::Result<()> {
        let start = Instant::now();
        let said = Shell::default().ask(&mut sh(r#"read a; echo '{"id":0}'; echo '{"id":1}'; sleep 9"#), "go\n", 2)?;
        assert!(said.out.contains("\"id\":1") && start.elapsed() < Duration::from_secs(5));
        Ok(())
    }

    #[test]
    fn a_gentle_question_is_left_to_finish() -> io::Result<()> {
        let shell = Shell::default();
        let mark = env::temp_dir().join(format!("cook-gentle-{}", std::process::id()));
        let mut late = sh("sleep 0.3; touch \"$1\"");
        late.arg("sh").arg(&mark);
        shell.stop();
        assert!(shell.gentle().ask(&mut late, "", 0).is_err());
        let start = Instant::now();
        while !mark.exists() && start.elapsed() < PATIENCE {
            thread::sleep(BEAT);
        }
        std::fs::remove_file(mark)
    }

    #[test]
    fn it_can_be_stopped() {
        let shell = Shell::default();
        let other = shell.clone();
        let start = Instant::now();
        let asking = thread::spawn(move || other.ask(&mut sh("sleep 9"), "", 0));
        shell.stop();
        assert!(asking.join().is_ok_and(|said| said.is_err()) && start.elapsed() < Duration::from_secs(5));
    }
}
