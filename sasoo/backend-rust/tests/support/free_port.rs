use std::{
    net::{SocketAddr, TcpStream},
    sync::atomic::{AtomicU16, Ordering},
    time::Duration,
};

static NEXT: AtomicU16 = AtomicU16::new(0);

/// Picks a port for a server process, below the ephemeral range and from a block of 64 per PID.
/// Never bind to probe: on macOS a child spawned by a parallel test can inherit that socket and
/// keep the port in use.
pub fn free_port() -> u16 {
    let start = 20_000 + (std::process::id() % 400) as u16 * 64;
    loop {
        let port = start + NEXT.fetch_add(1, Ordering::Relaxed);
        let address = SocketAddr::from(([127, 0, 0, 1], port));
        if TcpStream::connect_timeout(&address, Duration::from_millis(100)).is_err() {
            return port;
        }
    }
}
