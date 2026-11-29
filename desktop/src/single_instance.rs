//! Keep one running copy. A second launch sends its arguments to the first and exits.

use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;

const MAGIC: &str = "OPENTORRENT1";

pub struct Instance {
    pub incoming: Arc<Mutex<Vec<String>>>,
    listener: Option<TcpListener>,
}

/// Returns None when another copy is running and accepted the arguments.
pub fn acquire(data_dir: &Path, args: &[String]) -> Option<Instance> {
    let port_file = data_dir.join("instance.port");
    if let Some(port) = std::fs::read_to_string(&port_file).ok().and_then(|s| s.trim().parse::<u16>().ok()) {
        if forward(port, args).is_ok() {
            return None;
        }
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).ok();
    if let Some(l) = &listener {
        if let Ok(a) = l.local_addr() {
            let _ = std::fs::write(&port_file, a.port().to_string());
        }
    }
    Some(Instance { incoming: Default::default(), listener })
}

fn forward(port: u16, args: &[String]) -> std::io::Result<()> {
    let mut s = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), Duration::from_millis(400))?;
    s.set_read_timeout(Some(Duration::from_secs(2)))?;
    writeln!(s, "{MAGIC}")?;
    for a in args {
        writeln!(s, "{}", a.replace('\n', " "))?;
    }
    s.shutdown(std::net::Shutdown::Write)?;
    let mut reply = String::new();
    BufReader::new(&s).read_line(&mut reply)?;
    if reply.trim() == "OK" { Ok(()) } else { Err(std::io::Error::other("bad reply")) }
}

impl Instance {
    /// Start the listener thread. "on_message" runs after new arguments arrive.
    pub fn serve(&mut self, on_message: impl Fn() + Send + 'static) {
        let Some(listener) = self.listener.take() else { return };
        let incoming = self.incoming.clone();
        std::thread::Builder::new()
            .name("opentorrent-instance".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    let mut lines = BufReader::new(&stream).lines();
                    if lines.next().and_then(|l| l.ok()).as_deref() != Some(MAGIC) {
                        continue;
                    }
                    let args: Vec<String> = lines.map_while(Result::ok).collect();
                    let _ = (&stream).write_all(b"OK\n");
                    incoming.lock().extend(args);
                    on_message();
                }
            })
            .ok();
    }
}

pub fn log_file(log_dir: &Path) -> PathBuf {
    log_dir.join("opentorrent.log")
}
