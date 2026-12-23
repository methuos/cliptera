use std::{path::Path, time::Duration};

/// Serve the media over loopback, including the HTTP byte ranges FFmpeg uses.
pub struct FixtureServer {
    pub url: String,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl FixtureServer {
    pub fn new(path: &Path) -> Self {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            sync::{
                atomic::{AtomicBool, Ordering},
                Arc,
            },
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let kind = match path.extension() {
            Some(extension) if extension == "webm" => "webm",
            _ => "mp4",
        };
        let url = format!("http://{}/video.{kind}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let bytes = std::fs::read(path).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let quit = stop.clone();
        let thread = std::thread::spawn(move || {
            while !quit.load(Ordering::Relaxed) {
                let (mut stream, _) = match listener.accept() {
                    Ok(s) => s,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                        continue;
                    }
                    Err(e) => panic!("{e}"),
                };
                // Some systems give a connection the listener's non-blocking
                // mode; a long answer would then stop as soon as the buffer fills.
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut request = Vec::new();
                let mut buf = [0u8; 1024];
                while !request.windows(4).any(|s| s == b"\r\n\r\n") && request.len() < 16384 {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => request.extend_from_slice(&buf[..n]),
                    }
                }
                let request = String::from_utf8_lossy(&request);
                if request.starts_with("GET /watch ") || request.starts_with("HEAD /watch ") {
                    let html = b"<html><head><title>Preview fixture</title></head><body><video src=\"/video.mp4\" controls></video></body></html>";
                    let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", html.len());
                    if !request.starts_with("HEAD ") {
                        let _ = stream.write_all(html);
                    }
                    continue;
                }
                let range = request.lines().find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("range: bytes=")
                        .map(str::to_owned)
                });
                let (start, end) = range
                    .as_deref()
                    .and_then(|r| r.split_once('-'))
                    .map(|(a, b)| {
                        (
                            a.parse::<usize>().unwrap_or(0),
                            b.parse::<usize>().unwrap_or(bytes.len() - 1),
                        )
                    })
                    .unwrap_or((0, bytes.len() - 1));
                if start >= bytes.len() {
                    let _=write!(stream,"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    continue;
                }
                let end = end.min(bytes.len() - 1).max(start);
                let body = &bytes[start..=end];
                let status = if range.is_some() {
                    "206 Partial Content"
                } else {
                    "200 OK"
                };
                let mut headers=format!("HTTP/1.1 {status}\r\nContent-Type: video/{kind}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n",body.len());
                if range.is_some() {
                    headers.push_str(&format!(
                        "Content-Range: bytes {start}-{end}/{}\r\n",
                        bytes.len()
                    ));
                }
                headers.push_str("\r\n");
                let _ = stream.write_all(headers.as_bytes());
                if !request.starts_with("HEAD ") {
                    let _ = stream.write_all(body);
                }
            }
        });
        Self {
            url,
            stop,
            thread: Some(thread),
        }
    }
}
impl Drop for FixtureServer {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }
}
