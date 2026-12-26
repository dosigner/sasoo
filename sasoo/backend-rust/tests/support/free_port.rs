use std::{
    net::{SocketAddr, TcpStream},
    sync::atomic::{AtomicU16, Ordering},
    time::Duration,
};

static NEXT: AtomicU16 = AtomicU16::new(0);

/// Picks a port for a server process, below the Linux/macOS/Windows ephemeral
/// ranges (Linux starts at 32768), from a block of 64 per PID.
/// Never bind to probe: on macOS a child spawned by a parallel test can inherit
/// that socket and keep the port in use.
pub fn free_port() -> u16 {
    const BASE: u16 = 20_000;
    const SPAN: u16 = 12_700; // 20_000..32_700, strictly below Linux's 32_768 ephemeral start
    let start = (std::process::id() % 198) as u16 * 64;
    loop {
        let offset =
            (u32::from(start) + u32::from(NEXT.fetch_add(1, Ordering::Relaxed))) % u32::from(SPAN);
        let port = BASE + offset as u16;
        let address = SocketAddr::from(([127, 0, 0, 1], port));
        if TcpStream::connect_timeout(&address, Duration::from_millis(100)).is_err() {
            return port;
        }
    }
}
