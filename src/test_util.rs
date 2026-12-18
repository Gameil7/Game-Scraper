//! Helpers shared by tests: a temporary directory and a local HTTP server.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::Url;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::downloader::image_samples as samples;

/// A directory under the system temp dir, removed when dropped.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!("scrapped-test-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // Cleanup of a test directory; nothing useful to do if it fails.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A tiny HTTP/1.1 server on 127.0.0.1 with fixed routes for image tests.
///
/// | path             | response                                              |
/// |------------------|-------------------------------------------------------|
/// | /a.png /b.jpg /c.gif /d.webp | valid image with matching content type    |
/// | /octet.png       | valid PNG sent as application/octet-stream            |
/// | /page.html       | HTML page, 200, text/html                             |
/// | /fake.png        | HTML body claiming `image/png`                        |
/// | /empty.png       | empty body, image/png                                 |
/// | /missing         | 404                                                   |
/// | /big.png         | 5000 byte body, image/png                             |
/// | /truncated.png   | promises 1000 bytes, sends 20 and closes              |
/// | /cut.png         | complete response with a PNG missing its end          |
/// | /slow.png        | never answers                                         |
/// | /redirect        | 302 to /a.png on the same host                        |
/// | /redirect-away   | 302 to the same server through another host name      |
pub struct TestServer {
    port: u16,
    hits: Arc<Mutex<Vec<String>>>,
}

enum Reply {
    Body {
        status: &'static str,
        content_type: Option<&'static str>,
        body: Vec<u8>,
    },
    Truncated,
    Hang,
    Redirect(String),
}

fn reply_for(path: &str, port: u16) -> Reply {
    let image = |content_type, body| Reply::Body {
        status: "200 OK",
        content_type: Some(content_type),
        body,
    };
    match path {
        "/a.png" => image("image/png", samples::png()),
        "/b.jpg" => image("image/jpeg", samples::jpeg()),
        "/c.gif" => image("image/gif", samples::gif()),
        "/e.avif" => image("image/avif", samples::avif()),
        "/v.mp4" => image("video/mp4", samples::mp4()),
        "/d.webp" => image("image/webp", samples::webp()),
        "/octet.png" => image("application/octet-stream", samples::png()),
        "/program.bin" => image("application/octet-stream", {
            let mut bytes = if cfg!(windows) {
                b"MZ".to_vec()
            } else {
                b"\x7FELF".to_vec()
            };
            bytes.extend_from_slice(b" new program");
            bytes
        }),
        "/latest.json" => image(
            "application/json",
            br#"{"tag_name":"v99.0.0","name":"Game Scraper 99"}"#.to_vec(),
        ),
        "/page.html" => image(
            "text/html; charset=utf-8",
            b"<html><body>hello</body></html>".to_vec(),
        ),
        "/fake.png" => image(
            "image/png",
            b"<html><body>not really an image</body></html>".to_vec(),
        ),
        "/empty.png" => image("image/png", Vec::new()),
        "/big.png" => image("image/png", vec![0x89; 5000]),
        "/cut.png" => {
            let mut png = samples::png();
            png.truncate(png.len() - 8);
            image("image/png", png)
        }
        "/truncated.png" => Reply::Truncated,
        "/slow.png" => Reply::Hang,
        "/redirect" => Reply::Redirect("/a.png".into()),
        "/redirect-away" => Reply::Redirect(format!("http://localhost:{port}/a.png")),
        _ => Reply::Body {
            status: "404 Not Found",
            content_type: Some("text/plain"),
            body: b"nope".to_vec(),
        },
    }
}

async fn serve(mut stream: TcpStream, port: u16, hits: Arc<Mutex<Vec<String>>>) {
    let mut request = Vec::new();
    let mut buf = [0u8; 1024];
    while !request.windows(4).any(|w| w == b"\r\n\r\n") && request.len() < 8192 {
        match stream.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => request.extend_from_slice(&buf[..n]),
        }
    }
    let text = String::from_utf8_lossy(&request);
    let path = text
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .split('?')
        .next()
        .unwrap_or("/")
        .to_owned();
    hits.lock().expect("hits lock").push(path.clone());

    let response = match reply_for(&path, port) {
        Reply::Hang => {
            tokio::time::sleep(Duration::from_secs(30)).await;
            return;
        }
        Reply::Truncated => {
            let mut r = b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 1000\r\nConnection: close\r\n\r\n".to_vec();
            r.extend_from_slice(&samples::png()[..20]);
            r
        }
        Reply::Redirect(location) => {
            format!("HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").into_bytes()
        }
        Reply::Body { status, content_type, body } => {
            let mut head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
            if let Some(ct) = content_type {
                head.push_str(&format!("Content-Type: {ct}\r\n"));
            }
            head.push_str("\r\n");
            let mut r = head.into_bytes();
            r.extend_from_slice(&body);
            r
        }
    };
    // The client may already have given up (timeouts), so write errors are expected.
    let _ = stream.write_all(&response).await;
    let _ = stream.shutdown().await;
}

impl TestServer {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let port = listener.local_addr().expect("local addr").port();
        let hits = Arc::new(Mutex::new(Vec::new()));
        let served = Arc::clone(&hits);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(stream, port, Arc::clone(&served)));
            }
        });
        Self { port, hits }
    }

    pub fn url(&self, path: &str) -> Url {
        Url::parse(&format!("http://127.0.0.1:{}{path}", self.port)).expect("test URL")
    }

    /// How many requests the server received for `path`.
    pub fn hits(&self, path: &str) -> usize {
        self.hits
            .lock()
            .expect("hits lock")
            .iter()
            .filter(|p| *p == path)
            .count()
    }
}
