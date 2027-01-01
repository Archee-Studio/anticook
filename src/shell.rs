use serde::{
    Deserialize, Deserializer,
    de::{IgnoredAny, MapAccess, SeqAccess, Visitor},
};
use std::{
    env, fmt,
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
const POLL_MIN: Duration = Duration::from_millis(1);
const BEAT: Duration = Duration::from_millis(20);
const GRACE: Duration = Duration::from_secs(1);

enum Piece {
    Out(Vec<u8>),
    Err(Vec<u8>),
    Done,
}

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
        let mut open = 0usize;
        if let Some(pipe) = child.stdout.take() {
            open += 1;
            follow(pipe, true, send.clone());
        }
        if let Some(pipe) = child.stderr.take() {
            open += 1;
            follow(pipe, false, send.clone());
        }
        drop(send);
        let (start, mut out, mut err) = (Instant::now(), Vec::new(), Vec::new());
        let (mut scanned, mut answered, mut ended) = (0usize, 0usize, None);
        let mut wait = POLL_MIN;
        while open > 0 {
            if self.stop.load(Ordering::Relaxed) || start.elapsed() > PATIENCE {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "no answer in time"));
            }
            match hear.recv_timeout(wait) {
                Ok(Piece::Out(bytes)) => {
                    wait = POLL_MIN;
                    let start_at = out.len();
                    if out.is_empty() {
                        out = bytes;
                    } else {
                        out.extend_from_slice(&bytes);
                    }
                    if !input.is_empty()
                        && answered < lines
                        && let Some(rel) = out[start_at..].iter().rposition(|byte| *byte == b'\n')
                    {
                        let whole = start_at + rel;
                        answered += answers_up_to(&out[scanned..whole], lines - answered);
                        scanned = whole + 1;
                    }
                    if !input.is_empty() && answered >= lines {
                        break;
                    }
                }
                Ok(Piece::Err(bytes)) => {
                    wait = POLL_MIN;
                    if err.is_empty() {
                        err = bytes;
                    } else {
                        err.extend_from_slice(&bytes);
                    }
                    if !input.is_empty() && answered >= lines {
                        break;
                    }
                }
                Ok(Piece::Done) => {
                    wait = POLL_MIN;
                    open -= 1;
                    if open == 0 {
                        let _ = child.try_wait()?;
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if ended.is_none() && child.try_wait()?.is_some() {
                        ended = Some(Instant::now());
                    }
                    if ended.is_some_and(|at| at.elapsed() > GRACE) {
                        break;
                    }
                    wait = (wait * 2).min(BEAT);
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        drop(stdin);
        Ok(Said { out: text(out), err: text(err) })
    }
}

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned())
}

#[cfg(unix)]
fn alone(command: &mut Command) -> &mut Command {
    std::os::unix::process::CommandExt::process_group(command, 0)
}

#[cfg(not(unix))]
fn alone(command: &mut Command) -> &mut Command {
    command
}

enum Key {
    Type,
    Id,
    Method,
    Other,
}

impl<'de> Deserialize<'de> for Key {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Field;
        impl<'de> Visitor<'de> for Field {
            type Value = Key;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON object key")
            }
            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(match value {
                    "type" => Key::Type,
                    "id" => Key::Id,
                    "method" => Key::Method,
                    _ => Key::Other,
                })
            }
        }
        deserializer.deserialize_identifier(Field)
    }
}

struct IsControlResponse(bool);

impl<'de> Deserialize<'de> for IsControlResponse {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Kind;
        impl<'de> Visitor<'de> for Kind {
            type Value = IsControlResponse;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON value")
            }
            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(IsControlResponse(value == "control_response"))
            }
            fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(IsControlResponse(false))
            }
            fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(IsControlResponse(false))
            }
            fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(IsControlResponse(false))
            }
            fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(IsControlResponse(false))
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(IsControlResponse(false))
            }
            fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(IsControlResponse(false))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(IsControlResponse(false))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(IsControlResponse(false))
            }
        }
        deserializer.deserialize_any(Kind)
    }
}

struct Answer(bool);

impl<'de> Deserialize<'de> for Answer {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Object;
        impl<'de> Visitor<'de> for Object {
            type Value = Answer;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let (mut control, mut has_id, mut has_method) = (false, false, false);
                while let Some(key) = map.next_key::<Key>()? {
                    match key {
                        Key::Type => control = map.next_value::<IsControlResponse>()?.0,
                        Key::Id => {
                            map.next_value::<IgnoredAny>()?;
                            has_id = true;
                        }
                        Key::Method => {
                            map.next_value::<IgnoredAny>()?;
                            has_method = true;
                        }
                        Key::Other => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(Answer(control || has_id && !has_method))
            }
        }
        deserializer.deserialize_map(Object)
    }
}

fn has_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|window| window == needle)
}

fn is_answer(line: &[u8]) -> bool {
    let trimmed = line.trim_ascii_start();
    if trimmed.first() != Some(&b'{') {
        return false;
    }
    if !trimmed.contains(&b'\\') && !has_bytes(trimmed, b"\"id\"") && !has_bytes(trimmed, b"control_response") {
        return false;
    }
    serde_json::from_slice::<Answer>(line).is_ok_and(|answer| answer.0)
}

fn answers_up_to(whole: &[u8], limit: usize) -> usize {
    let mut found = 0;
    for line in whole.split(|byte| *byte == b'\n') {
        if is_answer(line) {
            found += 1;
            if found >= limit {
                break;
            }
        }
    }
    found
}

fn follow(mut pipe: impl Read + Send + 'static, out: bool, send: mpsc::Sender<Piece>) {
    thread::spawn(move || {
        let mut bytes = [0; 8192];
        let mut open = true;
        while let Ok(count @ 1..) = pipe.read(&mut bytes) {
            if open {
                let piece = if out { Piece::Out(bytes[..count].to_vec()) } else { Piece::Err(bytes[..count].to_vec()) };
                open = send.send(piece).is_ok();
            }
        }
        if open {
            let _ = send.send(Piece::Done);
        }
    });
}

#[cfg(unix)]
pub fn find(program: &str) -> Option<PathBuf> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let paths = env::var_os("PATH")?;
    let prog_bytes = program.as_bytes();
    if prog_bytes.starts_with(b"/") {
        let candidate = Path::new(program);
        return runs(candidate).then(|| candidate.to_path_buf());
    }
    let raw = paths.as_bytes();
    let mut seen: [&[u8]; 32] = [&[]; 32];
    let mut seen_len = 0usize;
    let mut buf = [0u8; 512];
    let mut overflow = PathBuf::new();
    for folder in raw.split(|&byte| byte == b':') {
        if seen[..seen_len].contains(&folder) {
            continue;
        }
        if seen_len < seen.len() {
            seen[seen_len] = folder;
            seen_len += 1;
        }
        let needed = folder.len().checked_add(prog_bytes.len()).and_then(|n| n.checked_add(1));
        if let Some(cap) = needed
            && cap <= buf.len()
        {
            let mut len = 0usize;
            if !folder.is_empty() {
                buf[..folder.len()].copy_from_slice(folder);
                len = folder.len();
                if !folder.ends_with(b"/") {
                    buf[len] = b'/';
                    len += 1;
                }
            }
            buf[len..len + prog_bytes.len()].copy_from_slice(prog_bytes);
            len += prog_bytes.len();
            let raw_path = OsStr::from_bytes(&buf[..len]);
            if runs(Path::new(raw_path)) {
                return finish(PathBuf::from(raw_path));
            }
        } else {
            overflow.clear();
            if !folder.is_empty() {
                overflow.push(OsStr::from_bytes(folder));
            }
            overflow.push(program);
            if runs(&overflow) {
                return finish(overflow);
            }
        }
    }
    None
}

#[cfg(not(unix))]
pub fn find(program: &str) -> Option<PathBuf> {
    let paths = env::var_os("PATH")?;
    let mut candidate = PathBuf::new();
    #[cfg(windows)]
    let has_end = ["exe", "cmd", "bat"]
        .iter()
        .any(|end| Path::new(program).extension().is_some_and(|ext| ext.eq_ignore_ascii_case(end)));
    #[cfg(windows)]
    let mut name = std::ffi::OsString::new();
    for folder in env::split_paths(&paths) {
        #[cfg(windows)]
        {
            if has_end {
                candidate.clear();
                candidate.push(&folder);
                candidate.push(program);
                if runs(&candidate) {
                    return finish(candidate);
                }
            } else {
                for end in ["exe", "cmd", "bat"] {
                    name.clear();
                    name.push(program);
                    name.push(".");
                    name.push(end);
                    candidate.clear();
                    candidate.push(&folder);
                    candidate.push(&name);
                    if runs(&candidate) {
                        return finish(candidate);
                    }
                }
            }
        }
        #[cfg(not(windows))]
        {
            candidate.clear();
            candidate.push(&folder);
            candidate.push(program);
            if runs(&candidate) {
                return finish(candidate);
            }
        }
    }
    None
}

fn finish(candidate: PathBuf) -> Option<PathBuf> {
    if candidate.is_absolute() { Some(candidate) } else { path::absolute(candidate).ok() }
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
    fn answer_matching_handles_json_edge_cases() {
        for yes in [
            r#"{"id":0}"#.as_bytes(),
            br#"{"id":null}"#,
            br#"{"type":"control_response"}"#,
            br#"{"type":"control_response","method":"ask"}"#,
            br#"{"type":"other","type":"control_response"}"#,
            br#"{"type":"control_\u0072esponse"}"#,
            br#"{"\u0069d":1}"#,
            br#"{"type":123,"id":1}"#,
            br#"{"type":true,"id":1}"#,
            br#"{"type":null,"id":1}"#,
            br#"{"type":1.5,"id":1}"#,
            br#"{"type":-1,"id":1}"#,
            br#"{"type":[1,{"a":2}],"id":1}"#,
            br#"{"type":{"a":1},"id":1}"#,
            b"  {\"id\":1}\r",
        ] {
            assert!(is_answer(yes), "{}", String::from_utf8_lossy(yes));
        }
        for no in [
            b"".as_slice(),
            b"not json",
            b"[]",
            b"123",
            br#"{"id":1,"method":"may I"}"#,
            br#"{"id":1,"method":null}"#,
            br#"{"method":"note","params":{"id":1}}"#,
            br#"{"type":"control_response","type":"other"}"#,
            br#"{"id":1} trailing"#,
            br#"{"id":1"#,
        ] {
            assert!(!is_answer(no), "{}", String::from_utf8_lossy(no));
        }
        assert_eq!(answers_up_to(b"{\"id\":0}\n\n{\"id\":1}\n{\"id\":2}", 2), 2);
        assert_eq!(answers_up_to(b"{\"id\":0}\n\n{\"id\":1}\n{\"id\":2}", 5), 3);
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
