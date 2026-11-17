//! Tiny line-based protocol between the settings window / updater and the
//! background engine, over the engine's localhost status port.
//!
//! Client sends one line: `status` (reply: one-line status) or `quit`
//! (reply: `bye`, then the engine shuts down cleanly).

use crate::config::STATUS_ADDR;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

/// Send a command to the running engine. `None` if no engine is running.
pub fn send(cmd: &str) -> Option<String> {
    let addr: SocketAddr = STATUS_ADDR.parse().ok()?;
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(300)).ok()?;
    let _ = s.set_read_timeout(Some(Duration::from_millis(1000)));
    let _ = s.set_write_timeout(Some(Duration::from_millis(500)));
    let _ = s.write_all(format!("{cmd}\n").as_bytes());
    let mut reply = String::new();
    let _ = s.read_to_string(&mut reply);
    Some(reply.trim().to_string())
}

pub fn engine_running() -> bool {
    let Ok(addr) = STATUS_ADDR.parse::<SocketAddr>() else {
        return false;
    };
    TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok()
}

/// Ask the engine to quit and wait (up to `wait`) until it is gone.
/// Returns true when no engine is running afterwards.
pub fn stop_engine(wait: Duration) -> bool {
    if send("quit").is_none() {
        return true;
    }
    let start = Instant::now();
    while start.elapsed() < wait {
        if !engine_running() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    !engine_running()
}
