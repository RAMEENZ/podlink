//! Local socket between the daemon and its clients (window, CLI): a Unix
//! socket in the user's runtime directory on Linux, a named pipe on Windows.
//! One JSON request per connection, one JSON line back.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::thread;
use std::time::Duration;

use interprocess::local_socket::{ListenerOptions, Name, Stream, prelude::*};
use serde::{Deserialize, Serialize};

use crate::state::Status;

#[derive(Debug, Serialize, Deserialize)]
pub struct Request {
    pub cmd: String,
    #[serde(default)]
    pub arg: String,
}

fn name() -> io::Result<Name<'static>> {
    #[cfg(unix)]
    {
        use interprocess::local_socket::GenericFilePath;
        crate::platform::runtime_dir()
            .join("podlink.sock")
            .to_fs_name::<GenericFilePath>()
    }
    #[cfg(windows)]
    {
        use interprocess::local_socket::GenericNamespaced;
        let user = std::env::var("USERNAME").unwrap_or_default();
        format!("podlink-{user}").to_ns_name::<GenericNamespaced>()
    }
}

fn request(cmd: &str, arg: &str) -> io::Result<String> {
    let mut conn = Stream::connect(name()?)?;
    #[cfg(unix)]
    conn.set_recv_timeout(Some(Duration::from_secs(5)))?;
    let mut line = serde_json::to_string(&Request {
        cmd: cmd.into(),
        arg: arg.into(),
    })?;
    line.push('\n');
    conn.write_all(line.as_bytes())?;
    let mut reply = String::new();
    BufReader::new(conn).read_line(&mut reply)?;
    Ok(reply)
}

/// The daemon's state, or None when it is not running.
pub fn status() -> Option<Status> {
    request("status", "").ok().and_then(|r| serde_json::from_str(&r).ok())
}

/// Queue a command in the daemon; results show up in the status (busy / error).
pub fn command(cmd: &str, arg: &str) -> io::Result<()> {
    let reply = request(cmd, arg)?;
    if reply.trim() != r#""ok""# {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Commande non confirmée par PodLink",
        ));
    }
    Ok(())
}

/// Serve requests in the background: `handler` answers each one with a line.
pub fn serve(handler: impl Fn(Request) -> String + Send + Sync + 'static) -> io::Result<()> {
    let listener = ListenerOptions::new()
        .name(name()?)
        // A socket left behind by a crashed daemon (we checked none answers).
        .try_overwrite(true)
        .max_spin_time(Duration::from_secs(1))
        .create_sync()?;
    let handler = std::sync::Arc::new(handler);
    thread::spawn(move || {
        for conn in listener.incoming().filter_map(Result::ok) {
            let handler = handler.clone();
            thread::spawn(move || {
                #[cfg(unix)]
                {
                    let timeout = Some(Duration::from_secs(5));
                    if conn.set_recv_timeout(timeout).is_err() || conn.set_send_timeout(timeout).is_err() {
                        return;
                    }
                }
                let mut reader = BufReader::new(&conn).take(4096);
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() || !line.ends_with('\n') {
                    return;
                }
                let Ok(req) = serde_json::from_str::<Request>(&line) else {
                    return;
                };
                let mut reply = handler(req);
                reply.push('\n');
                let _ = (&conn).write_all(reply.as_bytes());
            });
        }
    });
    Ok(())
}

/// Remove the socket file when the daemon quits (Unix; pipes vanish by themselves).
pub fn cleanup() {
    #[cfg(unix)]
    let _ = std::fs::remove_file(crate::platform::runtime_dir().join("podlink.sock"));
}
