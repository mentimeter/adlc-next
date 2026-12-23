//! A loopback host whose pull request can appear during a run.
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};
pub struct Server {
    pub url: String,
    pub requests: Arc<Mutex<Vec<String>>>,
    #[allow(dead_code)]
    pub bodies: Arc<Mutex<Vec<Value>>>,
    pulls: Arc<Mutex<Value>>,
    routes: Arc<Mutex<Routes>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}
type Routes = BTreeMap<String, (u16, Value)>;

impl Default for Server {
    fn default() -> Self {
        Self::new()
    }
}

impl Server {
    pub fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let bodies = Arc::new(Mutex::new(Vec::new()));
        let posted = bodies.clone();
        let pulls = Arc::new(Mutex::new(json!([])));
        let stop = Arc::new(AtomicBool::new(false));
        let routes = Arc::new(Mutex::new(BTreeMap::<String, (u16, Value)>::new()));
        let scripted = routes.clone();
        let (recorded, response, stopped) = (requests.clone(), pulls.clone(), stop.clone());
        let thread = thread::spawn(move || {
            for stream in listener.incoming() {
                if stopped.load(Ordering::Relaxed) {
                    break;
                }
                let mut stream = stream.unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut first = String::new();
                reader.read_line(&mut first).unwrap();
                recorded.lock().unwrap().push(first.trim().into());
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':')
                        && name.eq_ignore_ascii_case("content-length")
                    {
                        length = value.trim().parse().unwrap();
                    }
                }
                let mut bytes = vec![0; length];
                reader.read_exact(&mut bytes).unwrap();
                if length > 0 {
                    posted
                        .lock()
                        .unwrap()
                        .push(serde_json::from_slice(&bytes).unwrap());
                }
                let path = first.split_whitespace().nth(1).unwrap_or("");
                let routes = scripted.lock().unwrap();
                let operation = first
                    .split_whitespace()
                    .take(2)
                    .collect::<Vec<_>>()
                    .join(" ");
                let (status, body) = routes
                    .get(&operation)
                    .or_else(|| routes.get(path))
                    .cloned()
                    .unwrap_or_else(|| (200, response.lock().unwrap().clone()));
                let body = body.to_string();
                write!(stream, "HTTP/1.1 {status} Response\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        Self {
            url: format!("http://{address}"),
            requests,
            bodies,
            pulls,
            routes,
            stop,
            thread: Some(thread),
        }
    }
    /// An open pull request for `sha` whose description links the spec of `run` at `sha`.
    #[allow(dead_code)]
    pub fn open(&self, sha: &str, run: &str) {
        self.open_with(sha, run, "");
    }
    /// Like `open`, with `extra` at the end of the description.
    #[allow(dead_code)]
    pub fn open_with(&self, sha: &str, run: &str, extra: &str) {
        let run_folder = adlc_base::run_folder::name(run, None);
        let body = format!(
            "Synthetic fixture change.\n\n- See [spec](https://github.com/example/project/blob/{sha}/.adlc/changes/{run_folder}/spec.md).\n{extra}"
        );
        self.respond(json!([{"number":7,"html_url":"https://github.com/example/project/pull/7","head":{"ref":"change","sha":sha,"repo":{"full_name":"example/project"}},"state":"open","merged_at":null,"title":"Synthetic change","body":body}]));
    }
    /// One open pull request at `sha` with this exact description.
    #[allow(dead_code)]
    pub fn open_body(&self, sha: &str, body: &str) {
        self.respond(json!([{"number":7,"html_url":"https://github.com/example/project/pull/7","head":{"ref":"change","sha":sha,"repo":{"full_name":"example/project"}},"state":"open","merged_at":null,"title":"Synthetic change","body":body}]));
    }
    pub fn respond(&self, pulls: Value) {
        *self.pulls.lock().unwrap() = pulls;
    }
    #[allow(dead_code)]
    pub fn respond_path(&self, path: &str, status: u16, value: Value) {
        self.routes
            .lock()
            .unwrap()
            .insert(path.into(), (status, value));
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(self.url.trim_start_matches("http://"));
        let result = self.thread.take().unwrap().join();
        if !thread::panicking() {
            result.unwrap();
        }
    }
}
