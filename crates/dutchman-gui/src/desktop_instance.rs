//! File handoff using the Sync helper's lock and loopback listener.
use crate::i18n::{self, Locale, Text};
use crate::sync_helper::instance;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::Duration;
const HELLO: &str = "dutchman-desktop/1";
const REPLY: &str = "ok";
const PATIENCE: Duration = Duration::from_millis(1500);
pub enum Launch {
    First(Guard),
    Running,
}
pub struct Guard(instance::Guard);
impl Guard {
    pub fn serve(&self, paths: Sender<PathBuf>) -> std::io::Result<()> {
        self.0.serve_with(paths, greeted)
    }
}
pub fn launch(dir: &Path, path: &Path) -> std::io::Result<Launch> {
    let payload = serde_json::to_string(path).map_err(std::io::Error::other)?;
    if payload.len() > 60000 {
        return Err(std::io::Error::other(i18n::text(
            Locale::default(),
            Text::DesktopInstancePathTooLong,
        )));
    }
    match instance::launch_request(dir, "desktop.lock", &format!("{HELLO}{payload}"))? {
        instance::Launch::First(guard) => Ok(Launch::First(Guard(guard))),
        instance::Launch::Running => Ok(Launch::Running),
    }
}
fn greeted(mut stream: TcpStream) -> Option<PathBuf> {
    let _ = stream.set_read_timeout(Some(PATIENCE));
    let _ = stream.set_write_timeout(Some(PATIENCE));
    let mut line = String::new();
    // A greeting is one short line; never read more than that from a stranger.
    let mut reader = BufReader::new((&stream).take(65536));
    let read = reader.read_line(&mut line);
    drop(reader);
    if read.is_err() {
        return None;
    }
    let payload = line.trim_end().strip_prefix(HELLO)?;
    let path: PathBuf = serde_json::from_str(payload).ok()?;
    writeln!(stream, "{REPLY}").ok()?;
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn second_launch_hands_off_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("design with spaces.sc");
        let Launch::First(guard) = launch(dir.path(), &path).unwrap() else {
            panic!("first instance")
        };
        let (send, receive) = std::sync::mpsc::channel();
        guard.serve(send).unwrap();
        assert!(matches!(
            launch(dir.path(), &path).unwrap(),
            Launch::Running
        ));
        assert_eq!(receive.recv_timeout(Duration::from_secs(5)).unwrap(), path);
    }
}
