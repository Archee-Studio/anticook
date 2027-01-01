use std::{
    env,
    io::{self, Read, Write},
    path::{self, Path, PathBuf},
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
    brisk: bool,
}

#[derive(Debug, Default)]
pub struct Said {
    pub out: String,
    pub err: String,
}

const PATIENCE: Duration = Duration::from_secs(30);
const BEAT: Duration = Duration::from_millis(20);
const GRACE: Duration = Duration::from_secs(1);

impl Shell {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn brisk(&self) -> Self {
        Self { brisk: true, ..self.clone() }
    }

    pub fn ask(&self, command: &mut Command, input: &str, lines: usize) -> io::Result<Said> {
        let mut child = alone(command)
            .current_dir(env::temp_dir())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let said = self.listen(&mut child, input, lines);
        if self.brisk {
            let _ = child.kill();
            let _ = child.wait();
        } else {
            thread::spawn(move || child.wait());
        }
        said
    }

    fn listen(&self, child: &mut Child, input: &str, lines: usize) -> io::Result<Said> {
        let mut stdin = child.stdin.take();
        if input.is_empty() || stdin.as_mut().is_some_and(|pipe| pipe.write_all(input.as_bytes()).is_err()) {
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
        let mut ended = None;
        loop {
            if self.stop.load(Ordering::Relaxed) || start.elapsed() > PATIENCE {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "no answer in time"));
            }
            match hear.recv_timeout(BEAT) {
                Ok((true, bytes)) => out.extend(bytes),
                Ok((false, bytes)) => err.extend(bytes),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if ended.is_none() && child.try_wait()?.is_some() {
                        ended = Some(Instant::now());
                    }
                    if ended.is_some_and(|at| at.elapsed() > GRACE) {
                        break;
                    }
                    continue;
                }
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

#[cfg(unix)]
fn alone(command: &mut Command) -> &mut Command {
    std::os::unix::process::CommandExt::process_group(command, 0)
}

#[cfg(not(unix))]
fn alone(command: &mut Command) -> &mut Command {
    command
}

fn answers(out: &[u8]) -> usize {
    let whole = out.iter().rposition(|byte| *byte == b'\n').unwrap_or(0);
    let known = |line: &&[u8]| {
        serde_json::from_slice::<serde_json::Value>(line).is_ok_and(|line| {
            line["type"] == "control_response" || line.get("id").is_some() && line.get("method").is_none()
        })
    };
    out[..whole].split(|byte| *byte == b'\n').filter(known).count()
}

fn follow(mut pipe: impl Read + Send + 'static, out: bool, send: mpsc::Sender<(bool, Vec<u8>)>) {
    thread::spawn(move || {
        let mut bytes = [0; 16384];
        while let Ok(count @ 1..) = pipe.read(&mut bytes) {
            let _ = send.send((out, bytes[..count].to_vec()));
        }
    });
}

pub fn find(program: &str) -> Option<PathBuf> {
    let ends: &[&str] = if cfg!(windows) { &["exe", "cmd", "bat"] } else { &[""] };
    env::split_paths(&env::var_os("PATH")?)
        .filter_map(|folder| path::absolute(folder).ok())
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
pub(crate) mod tests {
    use super::*;

    pub(crate) fn den(test: &str, programs: &[(&str, &str)]) -> io::Result<Option<PathBuf>> {
        use std::{fs, os::unix::fs::PermissionsExt};
        if env::var_os("COOK_DEN").is_some() {
            return Ok(env::home_dir());
        }
        let base = env::temp_dir().join(format!("cook-{}-{}", test.replace("::", "-"), std::process::id()));
        fs::create_dir_all(base.join("bin"))?;
        for (name, text) in programs {
            let program = base.join("bin").join(name);
            fs::write(&program, format!("#!/bin/sh\n{text}\n"))?;
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
        }
        let path = env::join_paths([base.join("bin"), "/usr/bin".into(), "/bin".into()]).unwrap_or_default();
        let said = Command::new(env::current_exe()?)
            .args([test, "--exact", "--nocapture"])
            .env_clear()
            .envs([("HOME", &base), ("XDG_STATE_HOME", &base.join("state"))])
            .envs([("PATH", path), ("COOK_DEN", "1".into())])
            .output()?;
        fs::remove_dir_all(base)?;
        assert!(said.status.success(), "{}", String::from_utf8_lossy(&said.stderr));
        Ok(None)
    }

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
        let said =
            Shell::default().brisk().ask(&mut sh(r#"read a; echo '{"id":0}'; echo '{"id":1}'; sleep 9"#), "go\n", 2)?;
        assert!(said.out.contains("\"id\":1") && start.elapsed() < Duration::from_secs(5));
        Ok(())
    }

    #[test]
    fn a_tool_is_left_to_finish_what_it_saves() -> io::Result<()> {
        let shell = Shell::default();
        let mark = env::temp_dir().join(format!("cook-finish-{}", std::process::id()));
        let mut late = sh("sleep 0.3; touch \"$1\"");
        late.arg("sh").arg(&mark);
        shell.stop();
        assert!(shell.ask(&mut late, "", 0).is_err());
        let start = Instant::now();
        while !mark.exists() && start.elapsed() < PATIENCE {
            thread::sleep(BEAT);
        }
        std::fs::remove_file(mark)
    }

    #[test]
    fn a_tool_that_still_talks_is_not_cut_off_while_it_saves() -> io::Result<()> {
        let shell = Shell::default();
        let mark = env::temp_dir().join(format!("cook-talks-{}", std::process::id()));
        let mut late = sh("echo one; sleep 0.3; echo two; sleep 0.2; echo three; touch \"$1\"");
        late.arg("sh").arg(&mark);
        shell.stop();
        assert!(shell.ask(&mut late, "", 0).is_err());
        let start = Instant::now();
        while !mark.exists() && start.elapsed() < Duration::from_secs(5) {
            thread::sleep(BEAT);
        }
        std::fs::remove_file(mark)
    }

    #[test]
    fn a_helper_the_tool_leaves_behind_does_not_hold_up_the_answer() -> io::Result<()> {
        let start = Instant::now();
        let said = Shell::default().ask(&mut sh("sleep 6 & echo yes"), "", 0)?;
        assert_eq!(said.out, "yes\n");
        assert!(start.elapsed() < Duration::from_secs(5));
        Ok(())
    }

    #[test]
    fn only_an_answer_counts_as_one() -> io::Result<()> {
        let talk = concat!(
            r#"echo '{"method":"note","params":{"id":"x"}}'; echo '{"id":7,"method":"may I"}'; "#,
            r#"sleep 0.3; echo '{"id":0,"result":{}}'; echo '{"id":1,"result":{}}'; sleep 9"#
        );
        let said = Shell::default().brisk().ask(&mut sh(talk), "go\n", 2)?;
        assert!(said.out.contains(r#"{"id":1,"#), "{}", said.out);
        Ok(())
    }

    #[test]
    fn a_tool_that_hangs_up_first_still_says_why() -> io::Result<()> {
        let said = Shell::default().ask(&mut sh("exec <&-; echo broken settings >&2"), &"x".repeat(1 << 20), 1)?;
        assert_eq!(said.err, "broken settings\n");
        Ok(())
    }

    #[test]
    fn ctrl_c_on_cook_does_not_reach_a_tool_that_saves() -> io::Result<()> {
        let said = Shell::default().ask(&mut sh("echo $$; ps -o pgid= -p $$"), "", 0)?;
        let numbers: Vec<&str> = said.out.split_whitespace().collect();
        assert!(numbers.len() == 2 && numbers[0] == numbers[1], "{numbers:?}");
        Ok(())
    }

    #[test]
    fn a_tool_in_a_folder_named_from_here_starts_from_any_folder() -> io::Result<()> {
        let test = "shell::tests::a_tool_in_a_folder_named_from_here_starts_from_any_folder";
        let Some(base) = den(test, &[("tool", "echo here")])? else { return Ok(()) };
        if env::var_os("PATH").is_some_and(|path| path != "bin") {
            let mut again = Command::new(env::current_exe()?);
            let again = again.args([test, "--exact"]).env("PATH", "bin").current_dir(base).status()?;
            assert!(again.success());
            return Ok(());
        }
        let said = Shell::default().ask(&mut Command::new(find("tool").unwrap_or_default()), "", 0)?;
        assert_eq!(said.out, "here\n");
        Ok(())
    }

    #[test]
    fn it_can_be_stopped() {
        let shell = Shell::default().brisk();
        let other = shell.clone();
        let start = Instant::now();
        let asking = thread::spawn(move || other.ask(&mut sh("sleep 9"), "", 0));
        shell.stop();
        assert!(asking.join().is_ok_and(|said| said.is_err()) && start.elapsed() < Duration::from_secs(5));
    }
}
