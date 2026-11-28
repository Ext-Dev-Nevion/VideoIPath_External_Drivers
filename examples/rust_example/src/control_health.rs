//! Driver Hub's unauthenticated, read-only HTTP probe. Never contact either peer here.
use std::{io, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time::timeout,
};

pub async fn serve(
    listener: TcpListener,
    readiness: impl Fn() -> (bool, bool) + Send + Sync + 'static,
) -> io::Result<()> {
    let readiness = Arc::new(readiness);
    let mut clients = JoinSet::new();
    loop {
        tokio::select! {
            Some(_) = clients.join_next() => {}
            result = listener.accept(), if clients.len() < 16 => {
                let (socket, _) = result?;
                let readiness = readiness.clone();
                clients.spawn(async move {
                    let _ = timeout(Duration::from_secs(1), respond(socket, &*readiness)).await;
                });
            }
        }
    }
}

async fn respond(mut socket: TcpStream, readiness: &impl Fn() -> (bool, bool)) -> io::Result<()> {
    let mut buffer = [0; 4096];
    let mut used = 0;
    let status = loop {
        let read = socket.read(&mut buffer[used..]).await?;
        if read == 0 {
            return Ok(());
        }
        used += read;
        let mut headers = [httparse::EMPTY_HEADER; 32];
        let mut request = httparse::Request::new(&mut headers);
        match request.parse(&buffer[..used]) {
            Ok(httparse::Status::Complete(_)) => {
                break match (request.method, request.path) {
                    (Some("GET"), Some("/control")) if readiness() == (true, true) => "200 OK",
                    (Some("GET"), Some("/control")) => "503 Service Unavailable",
                    _ => "404 Not Found",
                };
            }
            Ok(httparse::Status::Partial) if used < buffer.len() => continue,
            _ => break "400 Bad Request",
        }
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nCache-Control: no-store\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    socket.write_all(response.as_bytes()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unhealthy_device_fails_even_with_an_authenticated_session() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (server, _) = listener.accept().await.unwrap();
        client
            .write_all(b"GET /control HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .unwrap();
        respond(server, &|| (false, true)).await.unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).await.unwrap();
        assert!(response.starts_with("HTTP/1.1 503 "));
    }
}
