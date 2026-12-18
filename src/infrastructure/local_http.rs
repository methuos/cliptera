//! A small web server on 127.0.0.1, for the players and FFmpeg that read
//! what Cliptera hands them as if a site did.

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::time::Duration;

/// What is sent back: its type and bytes, or `None` for "not found".
pub type Reply = Option<(&'static str, Vec<u8>)>;

pub const PLAYLIST: &str = "application/vnd.apple.mpegurl";
pub const PIECE: &str = "application/octet-stream";

/// Answers requests by their path, each on a thread of its own, as long as
/// Cliptera runs.
pub fn serve(
    name: &'static str,
    answer: impl Fn(&str) -> Reply + Send + Sync + 'static,
) -> Result<SocketAddr, String> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
    let address = listener.local_addr().map_err(|e| e.to_string())?;
    let answer = std::sync::Arc::new(answer);
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            for connection in listener.incoming().flatten() {
                let answer = answer.clone();
                let _ = std::thread::Builder::new()
                    .name(format!("{name}-answer"))
                    .spawn(move || {
                        if let Err(error) = reply(connection, answer.as_ref()) {
                            tracing::debug!("{name}: {error}");
                        }
                    });
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(address)
}

fn reply(mut connection: TcpStream, answer: &dyn Fn(&str) -> Reply) -> std::io::Result<()> {
    connection.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut reader = BufReader::new(connection.try_clone()?);
    let mut request = String::new();
    reader.read_line(&mut request)?;
    // Nothing else in the request matters.
    let mut line = String::new();
    while reader.read_line(&mut line)? > 2 {
        line.clear();
    }
    let path = request.split_whitespace().nth(1).unwrap_or_default();
    let (status, kind, body) = match answer(path) {
        Some((kind, body)) => ("200 OK", kind, body),
        None => ("404 Not Found", "text/plain", Vec::new()),
    };
    write!(
        connection,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
         Cache-Control: no-cache\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    connection.write_all(&body)?;
    connection.flush()
}
