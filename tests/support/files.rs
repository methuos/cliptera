//! Serves a folder over loopback with byte ranges, one thread per connection.
#![allow(dead_code)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Whether the files are refused, as YouTube sometimes does with links it gave
/// itself. Their pages aren't.
#[derive(Default)]
pub struct Refusal {
    on: AtomicBool,
    until_looked_up: AtomicBool,
}

impl Refusal {
    pub fn set(&self, on: bool) {
        self.until_looked_up.store(false, Ordering::SeqCst);
        self.on.store(on, Ordering::SeqCst);
    }

    /// From now on, until a page is asked for: the links it has are good.
    pub fn until_looked_up_again(&self) {
        self.until_looked_up.store(true, Ordering::SeqCst);
        self.on.store(true, Ordering::SeqCst);
    }

    fn looked_up(&self) {
        if self.until_looked_up.swap(false, Ordering::SeqCst) {
            self.on.store(false, Ordering::SeqCst);
        }
    }
}

pub struct FileServer {
    pub address: String,
    pub refuse: Arc<Refusal>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FileServer {
    /// `slow` limits each connection, in bytes per second.
    pub fn new(dir: &Path, slow: Option<usize>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let (quit, dir) = (stop.clone(), dir.to_path_buf());
        let refuse = Arc::new(Refusal::default());
        let refused = refuse.clone();
        let thread = std::thread::spawn(move || {
            while !quit.load(Ordering::Relaxed) {
                let Ok((stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                // Some systems give a connection the listener's non-blocking
                // mode; a long answer would then stop as soon as the buffer fills.
                if stream.set_nonblocking(false).is_err() {
                    continue;
                }
                let (dir, quit, refused) = (dir.clone(), quit.clone(), refused.clone());
                std::thread::spawn(move || {
                    let _ = serve(stream, &dir, slow, &quit, &refused);
                });
            }
        });
        Self {
            address,
            refuse,
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for FileServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn serve(
    mut stream: TcpStream,
    dir: &Path,
    slow: Option<usize>,
    quit: &AtomicBool,
    refusal: &Refusal,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(60)))?;
    let mut request = Vec::new();
    let mut buffer = [0u8; 4096];
    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut buffer)? {
            0 => return Ok(()),
            n => request.extend_from_slice(&buffer[..n]),
        }
    }
    let request = String::from_utf8_lossy(&request).into_owned();
    let mut words = request.split_whitespace();
    let head = words.next() == Some("HEAD");
    let path = words.next().unwrap_or("/").trim_start_matches('/');
    let path = path.split('?').next().unwrap_or(path);
    // `/watch/<file>` is a page with the file in it.
    if let Some(file) = path.strip_prefix("watch/") {
        refusal.looked_up();
        let page = format!(
            "<html><head><title>Preview fixture</title></head>\
             <body><video src=\"/{file}\" controls></video></body></html>"
        );
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n",
            page.len()
        )?;
        if !head {
            stream.write_all(page.as_bytes())?;
        }
        return Ok(());
    }
    if refusal.on.load(Ordering::SeqCst) {
        return write!(
            stream,
            "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
    }
    let Ok(bytes) = std::fs::read(dir.join(path)) else {
        return write!(
            stream,
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
    };
    let range = request.lines().find_map(|line| {
        let line = line.to_ascii_lowercase();
        let (from, to) = line.strip_prefix("range: bytes=")?.split_once('-')?;
        Some((
            from.trim().parse::<usize>().unwrap_or(0),
            to.trim().parse::<usize>().unwrap_or(bytes.len() - 1),
        ))
    });
    let (from, to) = range.unwrap_or((0, bytes.len() - 1));
    if from >= bytes.len() {
        return write!(
            stream,
            "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
    }
    let to = to.min(bytes.len() - 1).max(from);
    let body = &bytes[from..=to];
    let status = match range {
        Some(_) => "206 Partial Content",
        None => "200 OK",
    };
    let mut headers = format!(
        "HTTP/1.1 {status}\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\n\
         Accept-Ranges: bytes\r\nConnection: close\r\n",
        body.len()
    );
    if range.is_some() {
        headers.push_str(&format!(
            "Content-Range: bytes {from}-{to}/{}\r\n",
            bytes.len()
        ));
    }
    headers.push_str("\r\n");
    stream.write_all(headers.as_bytes())?;
    if head {
        return Ok(());
    }
    match slow {
        None => stream.write_all(body),
        Some(rate) => {
            for piece in body.chunks(rate / 20) {
                if quit.load(Ordering::Relaxed) {
                    break;
                }
                stream.write_all(piece)?;
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(())
        }
    }
}
