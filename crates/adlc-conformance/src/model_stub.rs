//! A loopback HTTP/1.1 model endpoint for tests. It records each request, so a test can
//! prove that a run sends no request to a model endpoint.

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

#[derive(Clone)]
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

    /// Hold the connection without sending headers or a body, then close it. Dropping the stub
    /// ends the stall early.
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
    pub method: String,
    pub path: String,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

pub struct Stub {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<Request>>>,
    catalogue_requests: Arc<Mutex<Vec<Request>>>,
    replies: Arc<Mutex<VecDeque<Response>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Stub {
    pub fn start(replies: Vec<Response>) -> Self {
        Self::with_catalogue(
            replies,
            Response::text(404, "No catalogue configured.".into()),
        )
    }

    pub fn with_catalogue(replies: Vec<Response>, catalogue: Response) -> Self {
        let listener =
            TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).expect("bind loopback fixture");
        let addr = listener.local_addr().expect("loopback address");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let catalogue_requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let saved = requests.clone();
        let catalogues = catalogue_requests.clone();
        let stopped = stop.clone();
        let replies: Arc<Mutex<VecDeque<Response>>> = Arc::new(Mutex::new(replies.into()));
        let scripted = replies.clone();
        let thread = std::thread::spawn(move || {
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
                    let response = if request.method == "GET" && request.path.ends_with("/models") {
                        catalogues
                            .lock()
                            .expect("fixture catalogue request lock")
                            .push(request);
                        catalogue.clone()
                    } else {
                        saved.lock().expect("fixture request lock").push(request);
                        scripted
                            .lock()
                            .expect("fixture reply lock")
                            .pop_front()
                            .unwrap_or_else(|| {
                                Response::text(500, "Add a scripted HTTP reply.".into())
                            })
                    };
                    if let Some(duration) = response.stall {
                        // Stall in short slices, so dropping the stub ends a long stall at once.
                        let until = adlc_base::clock::now() + duration;
                        while !stopped.load(Ordering::Relaxed) && adlc_base::clock::now() < until {
                            let remaining =
                                until.saturating_duration_since(adlc_base::clock::now());
                            let pause = adlc_base::clock::poll_slice(
                                Duration::from_millis(20).min(remaining),
                            );
                            std::thread::sleep(pause);
                        }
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
            catalogue_requests,
            replies,
            stop,
            thread: Some(thread),
        }
    }

    /// Add a scripted reply after the ones that wait. Use it for a reply that depends on
    /// an earlier answer.
    pub fn push(&self, reply: Response) {
        self.replies
            .lock()
            .expect("fixture reply lock")
            .push_back(reply);
    }

    pub fn url(&self) -> String {
        format!("http://{}/v1", self.addr)
    }
    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().expect("fixture request lock").clone()
    }
    pub fn catalogue_requests(&self) -> Vec<Request> {
        self.catalogue_requests
            .lock()
            .expect("fixture catalogue request lock")
            .clone()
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
    let method = first.split_whitespace().next().unwrap_or("").to_string();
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
        method,
        path,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

/// Takes the next scripted reply of the stub at `url`, as a model call would, and returns the
/// JSON answer in its message content. The stub records the request, with `packet` as its
/// body. A test uses it to answer a harness dispatch with the stub's scripted replies.
pub fn next_answer(url: &str, packet: &str) -> Result<Value, String> {
    let addr = url
        .strip_prefix("http://")
        .and_then(|rest| rest.split('/').next())
        .ok_or_else(|| format!("{url} is not the URL of a stub"))?;
    let mut stream = TcpStream::connect(addr).map_err(|error| error.to_string())?;
    write!(
        stream,
        "POST /v1/chat/completions HTTP/1.1\r\nHost: {addr}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{packet}",
        packet.len()
    )
    .map_err(|error| error.to_string())?;
    let mut reply = String::new();
    stream
        .read_to_string(&mut reply)
        .map_err(|error| error.to_string())?;
    let (head, body) = reply
        .split_once("\r\n\r\n")
        .ok_or_else(|| format!("the stub reply has no body: {reply}"))?;
    if !head.starts_with("HTTP/1.1 200 ") {
        return Err(format!("the stub replied {head}: {body}"));
    }
    let completion: Value = serde_json::from_str(body).map_err(|error| error.to_string())?;
    let content = completion["choices"][0]["message"]["content"]
        .as_str()
        .ok_or_else(|| format!("the stub reply has no message content: {body}"))?;
    serde_json::from_str(content).map_err(|error| error.to_string())
}
