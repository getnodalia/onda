// SPDX-License-Identifier: MIT OR Apache-2.0
//! The application's side of one running plug-in: a host process and the connection to it.

use std::io::{self, Read};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::protocol::{Reply, Request, TOKEN_BYTES, TOKEN_VARIABLE};

/// How long the host may take to connect.
const START: Duration = Duration::from_secs(10);

/// A host process. It ends when this is dropped.
#[derive(Debug)]
pub struct Client {
    child: Child,
    stream: TcpStream,
}

/// A secret for one connection, from the randomness the operating system seeds hashing with.
fn token() -> [u8; TOKEN_BYTES] {
    use std::hash::{BuildHasher, Hasher, RandomState};
    let mut out = [0; TOKEN_BYTES];
    for half in out.as_chunks_mut::<8>().0 {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u32(std::process::id());
        *half = hasher.finish().to_le_bytes();
    }
    out
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn accept(listener: &TcpListener, secret: &[u8], child: &mut Child) -> Result<TcpStream, String> {
    let deadline = Instant::now() + START;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    loop {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let mut got = [0; TOKEN_BYTES];
                let presented = stream
                    .set_nonblocking(false)
                    .and_then(|()| stream.set_read_timeout(Some(Duration::from_secs(2))))
                    .and_then(|()| stream.read_exact(&mut got));
                // Another program on this computer knocking is not our host.
                if presented.is_ok() && got == secret {
                    return Ok(stream);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(e) => return Err(e.to_string()),
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!("the plug-in host ended at once ({status})"));
        }
        if Instant::now() >= deadline {
            return Err("the plug-in host did not connect".to_owned());
        }
    }
}

impl Client {
    /// Start `host` and wait for it to connect back.
    pub fn start(host: &Path) -> Result<Self, String> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .map_err(|e| format!("no connection for the plug-in host: {e}"))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let secret = token();
        let mut child = Command::new(host)
            .arg("run")
            .arg(port.to_string())
            .env(TOKEN_VARIABLE, hex(&secret))
            .stdin(Stdio::null())
            // A plug-in may print anything; nothing of it is needed.
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("the plug-in host could not start: {e}"))?;
        match accept(&listener, &secret, &mut child) {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                Ok(Self { child, stream })
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(e)
            }
        }
    }

    /// Send a request and wait up to `timeout` for the answer. After an error the connection is
    /// not to be used again.
    pub fn call(&mut self, request: &Request, timeout: Duration) -> Result<Reply, String> {
        let gone = |e: io::Error| match e.kind() {
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => {
                "the plug-in stopped answering".to_owned()
            }
            _ => "the plug-in crashed".to_owned(),
        };
        self.stream
            .set_read_timeout(Some(timeout))
            .and_then(|()| self.stream.set_write_timeout(Some(timeout)))
            .map_err(gone)?;
        request.write(&mut self.stream).map_err(gone)?;
        match Reply::read(&mut self.stream).map_err(gone)? {
            Reply::Error(message) => Err(message),
            reply => Ok(reply),
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
