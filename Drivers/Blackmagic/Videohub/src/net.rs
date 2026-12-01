use futures_util::{StreamExt, stream::FuturesUnordered};
use std::{collections::VecDeque, io, time::Duration};
use tokio::{
    net::{TcpStream, lookup_host},
    time::{sleep, timeout},
};
use uuid::Uuid;

/// Back off repeated short-lived sessions as well as failed handshakes. Jitter keeps
/// reconnecting allocations from retrying in lockstep after an outage or replacement.
#[derive(Default)]
pub struct Retry(u32);

impl Retry {
    pub fn next(&mut self) -> (u32, Duration) {
        self.0 = self.0.saturating_add(1);
        let ceiling = (750u64 << (self.0 - 1).min(6)).min(30_000);
        let uuid = Uuid::new_v4();
        let random = u64::from(u16::from_le_bytes([uuid.as_bytes()[0], uuid.as_bytes()[1]]));
        let delay = ceiling / 2 + random % (ceiling / 2 + 1);
        (self.0, Duration::from_millis(delay))
    }
}

/// Stagger address attempts so a broken IPv6 path can't stall an IPv4 device or backend.
pub async fn connect(host: &str, port: u16) -> io::Result<TcpStream> {
    timeout(Duration::from_secs(5), async {
        let mut addresses: VecDeque<_> = lookup_host((host, port)).await?.collect();
        let first = addresses.pop_front().ok_or(io::ErrorKind::NotFound)?;
        if let Some(index) = addresses
            .iter()
            .position(|a| a.is_ipv6() != first.is_ipv6())
        {
            let other = addresses.remove(index).unwrap();
            addresses.push_front(other);
        }
        let mut pending = FuturesUnordered::new();
        pending.push(TcpStream::connect(first));
        loop {
            tokio::select! {
                Some(result) = pending.next() => match result {
                    Ok(socket) => {socket.set_nodelay(true)?; return Ok(socket);}
                    Err(error) if pending.is_empty() && addresses.is_empty() => return Err(error),
                    Err(_) => {}
                },
                _ = sleep(Duration::from_millis(250)), if !addresses.is_empty() => {}
            }
            if let Some(next) = addresses.pop_front() {
                pending.push(TcpStream::connect(next));
            }
        }
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconnect_delay_grows_and_stays_bounded() {
        let mut retry = Retry::default();
        for (index, ceiling) in [750, 1500, 3000, 6000, 12000, 24000, 30000, 30000]
            .into_iter()
            .enumerate()
        {
            let (attempt, delay) = retry.next();
            assert_eq!(attempt as usize, index + 1);
            assert!((ceiling / 2..=ceiling).contains(&delay.as_millis()));
        }
    }
}
