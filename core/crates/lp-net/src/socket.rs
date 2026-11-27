//! Socket options applied to every connection.

use socket2::{SockRef, TcpKeepalive};
use std::time::Duration;
use tokio::net::TcpStream;

/// Options applied to accepted and dialed connections.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SocketOptions {
    /// Disable Nagle's algorithm (sync messages are small and latency-sensitive).
    pub nodelay: bool,
    /// Idle time before the OS starts sending keepalive probes; `None` disables keepalive.
    pub keepalive_idle: Option<Duration>,
    /// Interval between keepalive probes.
    pub keepalive_interval: Duration,
    /// Number of unanswered probes before the OS drops the connection.
    pub keepalive_retries: u32,
    /// Initial idle timeout for the frame receiver (`None` = wait forever).
    pub read_idle_timeout: Option<Duration>,
    /// Initial write timeout for the frame sender (`None` = no limit).
    pub write_timeout: Option<Duration>,
}

impl Default for SocketOptions {
    fn default() -> Self {
        Self {
            nodelay: true,
            keepalive_idle: Some(Duration::from_secs(15)),
            keepalive_interval: Duration::from_secs(5),
            keepalive_retries: 3,
            read_idle_timeout: None,
            write_timeout: Some(Duration::from_secs(30)),
        }
    }
}

impl SocketOptions {
    /// Applies nodelay and keepalive to a connected stream.
    pub(crate) fn apply(&self, stream: &TcpStream) -> std::io::Result<()> {
        stream.set_nodelay(self.nodelay)?;
        let sock = SockRef::from(stream);
        match self.keepalive_idle {
            Some(idle) => {
                let ka = TcpKeepalive::new()
                    .with_time(idle)
                    .with_interval(self.keepalive_interval);
                // socket2 has no retry count on Windows (the system default of 10 applies there).
                #[cfg(not(windows))]
                let ka = ka.with_retries(self.keepalive_retries);
                sock.set_tcp_keepalive(&ka)?;
            }
            None => sock.set_keepalive(false)?,
        }
        Ok(())
    }
}
