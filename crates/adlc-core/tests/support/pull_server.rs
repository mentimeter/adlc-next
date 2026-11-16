//! A read-only loopback host whose pull request can appear during a run.
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Write},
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
    pulls: Arc<Mutex<Value>>,
    routes: Arc<Mutex<BTreeMap<String, (u16, Value)>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}
impl Server {
    pub fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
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
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                }
                let path = first.split_whitespace().nth(1).unwrap_or("");
                let (status, body) = scripted
                    .lock()
                    .unwrap()
                    .get(path)
                    .cloned()
                    .unwrap_or_else(|| (200, response.lock().unwrap().clone()));
                let body = body.to_string();
                write!(stream, "HTTP/1.1 {status} Response\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        Self {
            url: format!("http://{address}"),
            requests,
            pulls,
            routes,
            stop,
            thread: Some(thread),
        }
    }
    pub fn open(&self, sha: &str) {
        self.respond(json!([{"number":7,"html_url":"https://github.com/example/project/pull/7","head":{"ref":"change","sha":sha,"repo":{"full_name":"example/project"}},"state":"open","merged_at":null,"body":"Synthetic fixture change"}]));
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
