use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// HTTP request captured by a test server.
#[derive(Clone, Debug)]
pub struct RecordedRequest {
    pub method: String,
    pub path: String,
    pub body: String,
}

impl RecordedRequest {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body)
            .unwrap_or_else(|error| panic!("request body is not JSON ({error}): {}", self.body))
    }
}

/// Scripted HTTP response.
#[derive(Clone, Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

impl HttpResponse {
    pub fn json(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            body: body.into(),
        }
    }
}

type Handler = Arc<dyn Fn(&RecordedRequest) -> HttpResponse + Send + Sync>;

/// Small HTTP/1.1 server for offline end-to-end tests.
pub struct TestServer {
    addr: SocketAddr,
    shutdown: Arc<AtomicBool>,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    handle: Option<JoinHandle<()>>,
}

impl TestServer {
    pub fn start(handler: Handler) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
        listener
            .set_nonblocking(true)
            .expect("set listener nonblocking");
        let addr = listener.local_addr().expect("test server address");
        let shutdown = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let shutdown_thread = Arc::clone(&shutdown);
        let requests_thread = Arc::clone(&requests);
        let handle = thread::spawn(move || {
            while !shutdown_thread.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let handler = Arc::clone(&handler);
                        let requests = Arc::clone(&requests_thread);
                        thread::spawn(move || handle_connection(stream, handler, requests));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            addr,
            shutdown,
            requests,
            handle: Some(handle),
        }
    }

    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.requests.lock().expect("lock request log").clone()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn handle_connection(
    mut stream: TcpStream,
    handler: Handler,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut buffer: Vec<u8> = Vec::new();
    let mut chunk = [0_u8; 4096];
    let header_end = loop {
        if let Some(position) = find_subsequence(&buffer, b"\r\n\r\n") {
            break position;
        }
        match stream.read(&mut chunk) {
            Ok(0) => return,
            Ok(count) => buffer.extend_from_slice(&chunk[..count]),
            Err(_) => return,
        }
    };
    let header_text = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
    let mut lines = header_text.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let path = parts.next().unwrap_or_default().to_owned();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("content-length") {
                content_length = value.trim().parse().unwrap_or(0);
            }
        }
    }
    let body_start = header_end + 4;
    let mut body_bytes = buffer.get(body_start..).unwrap_or_default().to_vec();
    while body_bytes.len() < content_length {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => body_bytes.extend_from_slice(&chunk[..count]),
            Err(_) => break,
        }
    }
    body_bytes.truncate(content_length);
    let request = RecordedRequest {
        method,
        path,
        body: String::from_utf8_lossy(&body_bytes).into_owned(),
    };
    requests
        .lock()
        .expect("lock request log")
        .push(request.clone());
    let response = handler(&request);
    let reason = match response.status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        429 => "Too Many Requests",
        _ => "Error",
    };
    let header = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        response.status,
        reason,
        response.body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(response.body.as_bytes());
    let _ = stream.flush();
}

pub const ADMIN_ID: i64 = 12345;

/// Fake Telegram Bot API with a queue of scripted updates.
pub struct FakeTelegram {
    pub server: TestServer,
    updates: Arc<Mutex<VecDeque<Value>>>,
}

impl FakeTelegram {
    pub fn start() -> Self {
        let updates: Arc<Mutex<VecDeque<Value>>> = Arc::new(Mutex::new(VecDeque::new()));
        let queue = Arc::clone(&updates);
        let server = TestServer::start(Arc::new(move |request| {
            let path = request.path.split('?').next().unwrap_or_default();
            let method = path.rsplit('/').next().unwrap_or_default();
            match (request.method.as_str(), method) {
                ("POST", "getUpdates") => {
                    let mut guard = queue.lock().expect("lock updates");
                    let pending: Vec<Value> = guard.drain(..).collect();
                    drop(guard);
                    if pending.is_empty() {
                        thread::sleep(Duration::from_millis(80));
                        HttpResponse::json(200, r#"{"ok":true,"result":[]}"#)
                    } else {
                        HttpResponse::json(200, json!({"ok": true, "result": pending}).to_string())
                    }
                }
                ("POST", "getMe") => HttpResponse::json(
                    200,
                    json!({
                        "ok": true,
                        "result": {
                            "id": 1,
                            "is_bot": true,
                            "first_name": "E2E",
                            "username": "e2e_bot",
                            "can_join_groups": true,
                            "can_read_all_group_messages": false,
                            "supports_guest_queries": false,
                            "supports_inline_queries": false,
                            "needs_inline_query_location": false,
                            "can_connect_to_business": false,
                            "has_main_web_app": false,
                            "has_topics_enabled": false,
                            "allows_users_to_create_topics": false,
                            "has_topic_sidebar": false,
                            "can_manage_bots": false,
                            "supports_join_request_queries": false
                        }
                    })
                    .to_string(),
                ),
                ("POST", "sendMessage") | ("POST", "sendRichMessage") => HttpResponse::json(
                    200,
                    json!({
                        "ok": true,
                        "result": {
                            "message_id": 1,
                            "date": 1_700_000_000_u64,
                            "chat": {"id": ADMIN_ID, "type": "private"}
                        }
                    })
                    .to_string(),
                ),
                ("POST", "editMessageText") => HttpResponse::json(
                    200,
                    json!({
                        "ok": true,
                        "result": {
                            "message_id": 10,
                            "date": 1_700_000_000_u64,
                            "chat": {"id": ADMIN_ID, "type": "private"}
                        }
                    })
                    .to_string(),
                ),
                ("POST", "answerCallbackQuery")
                | ("POST", "setMyCommands")
                | ("POST", "deleteWebhook") => {
                    HttpResponse::json(200, r#"{"ok":true,"result":true}"#)
                }
                _ => HttpResponse::json(
                    404,
                    r#"{"ok":false,"error_code":404,"description":"unknown method"}"#,
                ),
            }
        }));
        Self { server, updates }
    }

    pub fn push_update(&self, update: Value) {
        self.updates.lock().expect("lock updates").push_back(update);
    }

    pub fn base_url(&self) -> String {
        self.server.base_url()
    }

    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.server.requests()
    }

    pub fn sends(&self) -> Vec<Value> {
        self.requests()
            .into_iter()
            .filter(|request| {
                request.path.ends_with("/sendMessage") || request.path.ends_with("/sendRichMessage")
            })
            .map(|request| request.json())
            .collect()
    }

    pub fn sent_texts(&self) -> Vec<String> {
        self.sends()
            .into_iter()
            .filter_map(|body| {
                body.get("text")
                    .and_then(Value::as_str)
                    .or_else(|| {
                        body.get("rich_message")
                            .and_then(|rm| rm.get("html"))
                            .and_then(Value::as_str)
                    })
                    .map(str::to_owned)
            })
            .collect()
    }
}

pub fn message_update(update_id: u32, from_id: i64, chat_id: i64, text: &str) -> Value {
    json!({
        "update_id": update_id,
        "message": {
            "message_id": i64::from(update_id),
            "date": 1_700_000_000_u64,
            "chat": {"id": chat_id, "type": "private"},
            "from": {
                "id": from_id,
                "is_bot": false,
                "first_name": "Tester",
                "username": "tester"
            },
            "text": text
        }
    })
}

pub fn callback_update(update_id: u32, from_id: i64, chat_id: i64, data: &str) -> Value {
    json!({
        "update_id": update_id,
        "callback_query": {
            "id": format!("cb-{update_id}"),
            "from": {
                "id": from_id,
                "is_bot": false,
                "first_name": "Tester",
                "username": "tester"
            },
            "message": {
                "message_id": 10,
                "date": 1_700_000_000_u64,
                "chat": {"id": chat_id, "type": "private"}
            },
            "chat_instance": "e2e-chat",
            "data": data
        }
    })
}

pub fn write_env_file(
    dir: &Path,
    tg_base_url: &str,
    lolz_base_url: &str,
    db_path: &Path,
) -> PathBuf {
    let path = dir.join("bot.env");
    let content = format!(
        "ADMIN_ID={ADMIN_ID}\n\
         TG_BOT_TOKEN=TESTTOKEN\n\
         LOLZ_API_TOKEN=test-token\n\
         DB_PATH={}\n\
         LOLZ_API_BASE_URL={lolz_base_url}\n\
         TG_API_BASE_URL={tg_base_url}\n\
         LOG_LEVEL=info\n",
        db_path.display()
    );
    std::fs::write(&path, content).expect("write env file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .expect("chmod env file");
    }
    path
}

pub fn spawn_bot(dir: &Path, env_path: &Path, command: &str) -> (Child, PathBuf) {
    let log_path = dir.join(format!("bot-{command}.log"));
    let log = File::create(&log_path).expect("create bot log");
    let log_err = log.try_clone().expect("clone bot log");
    let child = Command::new(env!("CARGO_BIN_EXE_lolz-bot"))
        .arg(command)
        .arg("--env-file")
        .arg(env_path)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err))
        .spawn()
        .expect("spawn lolz-bot");
    (child, log_path)
}

pub fn read_log(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|error| format!("<no log: {error}>"))
}

pub fn wait_exit(mut child: Child, log_path: &Path, timeout: Duration) -> ExitStatus {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait().expect("try_wait") {
            Some(status) => return status,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("bot did not exit in time; log:\n{}", read_log(log_path));
            }
            None => thread::sleep(Duration::from_millis(20)),
        }
    }
}

pub fn stop_bot(child: Child, log_path: &Path) -> ExitStatus {
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .arg("-TERM")
            .arg(child.id().to_string())
            .status();
    }
    wait_exit(child, log_path, Duration::from_secs(10))
}

pub fn wait_until<F>(timeout: Duration, mut condition: F) -> bool
where
    F: FnMut() -> bool,
{
    let deadline = Instant::now() + timeout;
    loop {
        if condition() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(25));
    }
}
