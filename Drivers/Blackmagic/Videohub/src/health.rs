use futures_util::{StreamExt, stream::FuturesUnordered};
use std::{cell::Cell, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};

#[derive(Default)]
pub struct Health {
    pub device: Cell<Option<bool>>,
    pub backend: Cell<bool>,
}

impl Health {
    fn response(&self, method: &str, path: &str) -> (&'static str, &'static str) {
        let unavailable = "503 Service Unavailable";
        match (method, path) {
            ("GET", "/control") if self.device.get() == Some(true) && self.backend.get() => {
                ("200 OK", "")
            }
            ("GET", "/device") if self.device.get() == Some(true) => ("200 OK", ""),
            ("GET", "/device") if self.device.get() == Some(false) => {
                (unavailable, r#"{"state":"disconnected"}"#)
            }
            ("GET", "/control" | "/device") => (unavailable, ""),
            ("GET", _) => ("404 Not Found", ""),
            _ => ("405 Method Not Allowed", ""),
        }
    }

    async fn handle(&self, mut socket: TcpStream) -> Option<()> {
        let mut header = [0; 8192];
        let mut n = 0;
        loop {
            let count = socket.read(&mut header[n..]).await.ok()?;
            if count == 0 {
                return None;
            }
            let start = n.saturating_sub(3);
            n += count;
            if header[start..n].windows(4).any(|s| s == b"\r\n\r\n") {
                break;
            }
        }
        let mut line = std::str::from_utf8(&header[..n])
            .ok()?
            .lines()
            .next()?
            .split_whitespace();
        let (status, body) = self.response(line.next()?, line.next()?);
        socket.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.ok()
    }

    pub async fn serve(&self, listener: TcpListener) -> Result<(), &'static str> {
        let mut clients = FuturesUnordered::new();
        loop {
            tokio::select! {
                accepted=listener.accept(), if clients.len()<32 => {
                    let (socket,_) = accepted.map_err(|_|"health accept failed")?;
                    clients.push(timeout(Duration::from_millis(1500),self.handle(socket)));
                }
                _=clients.next(), if !clients.is_empty()=>{}
            }
        }
    }
}

pub async fn probe() -> Result<(), &'static str> {
    timeout(Duration::from_secs(1), async {
        let mut socket = TcpStream::connect(("127.0.0.1", 8080)).await.ok()?;
        socket
            .write_all(b"GET /control HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await
            .ok()?;
        let mut status = [0; 12];
        socket.read_exact(&mut status).await.ok()?;
        (&status == b"HTTP/1.1 200").then_some(())
    })
    .await
    .ok()
    .flatten()
    .ok_or("control unavailable")
}
