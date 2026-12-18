//! A live stream on this machine: a sliding HLS playlist over loopback, and a
//! stand-in for yt-dlp that answers for it. Other links go to the real yt-dlp.
#![allow(dead_code)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct LiveServer {
    pub address: String,
    stop: Arc<AtomicBool>,
    /// While set, the playlist stops growing, as when a stream hangs.
    pub frozen: Arc<AtomicBool>,
    /// While set, every request is refused, as when the network drops.
    pub down: Arc<AtomicBool>,
    /// Ends the stream.
    pub ended: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl LiveServer {
    /// Streams `seconds` of generated video, starting with the first 15 s
    /// already sent.
    pub fn new(dir: &Path, rate: u32, seconds: u32) -> Self {
        let hls = dir.join("hls");
        std::fs::create_dir_all(&hls).unwrap();
        // A picture-in-picture "webcam" with hard edges in the top left.
        let picture = format!(
            "testsrc2=s=1280x720:r={rate},\
             drawbox=x=40:y=40:w=320:h=240:color=0x203040:t=fill,\
             drawbox=x=140:y=90:w=120:h=150:color=0xe0b090:t=fill,format=yuv420p"
        );
        let result = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", &picture])
            .args(["-f", "lavfi", "-i", "sine=440:sample_rate=48000"])
            .args(["-t", &seconds.to_string()])
            .args(["-c:v", "libx264", "-preset", "ultrafast"])
            .args(["-g", &rate.to_string(), "-keyint_min", &rate.to_string()])
            .args(["-sc_threshold", "0", "-c:a", "aac", "-f", "hls"])
            .args(["-hls_time", "1", "-hls_list_size", "0"])
            .arg("-hls_segment_filename")
            .arg(hls.join("seg%03d.ts"))
            .arg(hls.join("all.m3u8"))
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let frozen = Arc::new(AtomicBool::new(false));
        let down = Arc::new(AtomicBool::new(false));
        let ended = Arc::new(AtomicBool::new(false));
        let (quit, hold) = (stop.clone(), frozen.clone());
        let (refuse, over) = (down.clone(), ended.clone());
        let thread = std::thread::spawn(move || {
            let start = Instant::now();
            let mut held = Duration::ZERO;
            let mut last = Instant::now();
            while !quit.load(Ordering::Relaxed) {
                if hold.load(Ordering::Relaxed) {
                    held += last.elapsed();
                }
                last = Instant::now();
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                // The stream's clock, read when the request comes in.
                let elapsed = start.elapsed() - held;
                let (refuse, over, hls) = (refuse.clone(), over.clone(), hls.clone());
                // Each answer on its own: a player fetches the playlist while
                // a segment is still on its way to it.
                std::thread::spawn(move || {
                    // Some systems give a connection the listener's
                    // non-blocking mode; a long answer would then stop as soon
                    // as the buffer fills.
                    if stream.set_nonblocking(false).is_err() {
                        return;
                    }
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut request = Vec::new();
                    let mut buffer = [0u8; 2048];
                    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                        match stream.read(&mut buffer) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => request.extend_from_slice(&buffer[..n]),
                        }
                    }
                    let request = String::from_utf8_lossy(&request).into_owned();
                    let path = request.split_whitespace().nth(1).unwrap_or("/");
                    let sent = 15 + elapsed.as_secs();
                    let end = sent.min(u64::from(seconds) - 1);
                    let body = if refuse.load(Ordering::Relaxed) {
                        None
                    } else if path.starts_with("/whole.m3u8") {
                        // Every piece since the start, as Twitch keeps them.
                        let mut list = "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:2\n\
                             #EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:EVENT\n"
                            .to_owned();
                        // It comes some seconds after the live one.
                        for n in 0..end - 3 {
                            list.push_str(&format!("#EXTINF:1.0,\nseg{n:03}.ts\n"));
                        }
                        Some(("application/vnd.apple.mpegurl", list.into_bytes()))
                    } else if path.starts_with("/live.m3u8") {
                        let first = end.saturating_sub(10);
                        let mut list = format!(
                            "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:2\n\
                             #EXT-X-MEDIA-SEQUENCE:{first}\n"
                        );
                        for n in first..end {
                            list.push_str(&format!("#EXTINF:1.0,\nseg{n:03}.ts\n"));
                        }
                        if over.load(Ordering::Relaxed) {
                            list.push_str("#EXT-X-ENDLIST\n");
                        }
                        Some(("application/vnd.apple.mpegurl", list.into_bytes()))
                    } else {
                        std::fs::read(hls.join(path.trim_start_matches('/')))
                            .ok()
                            .map(|bytes| ("video/mp2t", bytes))
                    };
                    let _ = match body {
                        Some((kind, bytes)) => write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
                             Connection: close\r\n\r\n",
                            bytes.len()
                        )
                        .and_then(|()| stream.write_all(&bytes)),
                        None => write!(
                            stream,
                            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        ),
                    };
                });
            }
        });
        Self {
            address,
            stop,
            frozen,
            down,
            ended,
            thread: Some(thread),
        }
    }

    /// Writes the stand-in and returns its folder.
    pub fn yt_dlp(&self, dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let real = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .map(|d| d.join("yt-dlp"))
            .find(|p| p.is_file())
            .expect("yt-dlp");
        let script = format!(
            r#"#!/bin/sh
live=live
for a in "$@"; do last="$a"; [ "$a" = "--live-from-start" ] && live=whole; [ "$a" = "--version" ] && {{ echo 2026.01.01; exit 0; }}; done
case "$last" in
*twitch.tv/offline*) echo "ERROR: [twitch:stream] offline: The channel is not currently live" >&2; exit 1;;
*twitch.tv/gone*) echo "ERROR: [generic] Unable to download webpage: HTTP Error 404: Not Found (caused by <HTTPError 404: Not Found>)" >&2; exit 1;;
*twitch.tv/*) sleep 0.3
case "$last" in *whole*) ;; *) live=live;; esac
cat <<JSON
{{"_type":"video","id":"4242","title":"Ranked all night | !discord","extractor_key":"TwitchStream","live_status":"is_live","is_live":true,"channel":"TestStreamer","webpage_url":"https://www.twitch.tv/teststreamer","width":1280,"height":720,"fps":60,"url":"{address}/$live.m3u8","vcodec":"h264","acodec":"aac","http_headers":{{}},"formats":[{{"format_id":"best"}}]}}
JSON
;;
*) exec "{real}" "$@";;
esac
"#,
            address = self.address,
            real = real.display()
        );
        let path = bin.join("yt-dlp");
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        bin
    }
}

impl Drop for LiveServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
