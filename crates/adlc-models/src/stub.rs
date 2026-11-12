//! Loopback HTTP/1.1 fixture, available only with the `stub` feature.

use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::io::{self, BufRead, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread::JoinHandle;
use std::time::Duration;

pub struct Response {
    status: u16,
    body: String,
    raw: Option<String>,
    stall: Option<Duration>,
}
impl Response {
    pub fn json(status: u16, body: Value) -> Self {
        Self {
            status,
            body: body.to_string(),
            raw: None,
            stall: None,
        }
    }
    pub fn text(status: u16, body: String) -> Self {
        Self {
            status,
            body,
            raw: None,
            stall: None,
        }
    }
    /// Exact bytes for truncated replies, redirects and other protocol fixtures.
    pub fn raw(wire: String) -> Self {
        Self {
            status: 0,
            body: String::new(),
            raw: Some(wire),
            stall: None,
        }
    }

    /// Hold the connection without sending headers or a body, then close it.
    pub fn stall(duration: Duration) -> Self {
        Self {
            status: 0,
            body: String::new(),
            raw: None,
            stall: Some(duration),
        }
    }
}

#[derive(Clone)]
pub struct Request {
    pub path: String,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

pub struct Stub {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<Request>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Stub {
    pub fn start(replies: Vec<Response>) -> Self {
        let listener =
            TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).expect("bind loopback fixture");
        let addr = listener.local_addr().expect("loopback address");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let saved = requests.clone();
        let stopped = stop.clone();
        let thread = std::thread::spawn(move || {
            let mut replies: VecDeque<_> = replies.into();
            for stream in listener.incoming() {
                if stopped.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(mut stream) = stream else {
                    break;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                if let Ok(request) = read_request(&mut stream) {
                    saved.lock().expect("fixture request lock").push(request);
                    let response = replies.pop_front().unwrap_or_else(|| {
                        Response::text(500, "Add a scripted HTTP reply.".into())
                    });
                    if let Some(duration) = response.stall {
                        std::thread::sleep(duration);
                    } else if let Some(raw) = response.raw {
                        let _ = stream.write_all(raw.as_bytes());
                    } else {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 {} Stub\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            response.status,
                            response.body.len(),
                            response.body
                        );
                    }
                }
            }
        });
        Self {
            addr,
            requests,
            stop,
            thread: Some(thread),
        }
    }

    pub fn url(&self) -> String {
        format!("http://{}/v1", self.addr)
    }
    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().expect("fixture request lock").clone()
    }
}

impl Drop for Stub {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_secs(1));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn read_request(stream: &mut TcpStream) -> io::Result<Request> {
    let mut reader = io::BufReader::new(stream);
    let mut first = String::new();
    reader.read_line(&mut first)?;
    let path = first.split_whitespace().nth(1).unwrap_or("").to_string();
    let mut headers = BTreeMap::new();
    let mut size = first.len();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        size += line.len();
        if size > 64 * 1024 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if line == "\r\n" {
            break;
        }
        if let Some((key, value)) = line.split_once(':') {
            headers.insert(key.to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let length = headers
        .get("content-length")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0);
    if length > 1024 * 1024 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    Ok(Request {
        path,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}
