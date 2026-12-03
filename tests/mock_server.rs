//! End-to-end tests against a local mock webhook (plain HTTP).
use discord_log_pipe::sender::Sender;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Serves `responses` one per connection; returns the URL and a receiver of request bodies.
fn mock(responses: Vec<String>) -> (String, mpsc::Receiver<String>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/api/webhooks/1/tok", l.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for resp in responses {
            let (mut s, _) = l.accept().unwrap();
            let mut data = Vec::new();
            let mut chunk = [0u8; 4096];
            let (head_end, len) = loop {
                let n = s.read(&mut chunk).unwrap();
                data.extend_from_slice(&chunk[..n]);
                if let Some(p) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&data[..p]).to_lowercase();
                    let len = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .map(|v| v.trim().parse::<usize>().unwrap())
                        .unwrap_or(0);
                    break (p + 4, len);
                }
            };
            while data.len() < head_end + len {
                let n = s.read(&mut chunk).unwrap();
                data.extend_from_slice(&chunk[..n]);
            }
            tx.send(String::from_utf8_lossy(&data[head_end..head_end + len]).into_owned()).unwrap();
            s.write_all(resp.as_bytes()).unwrap();
        }
    });
    (url, rx)
}

fn ok(extra: &str) -> String {
    format!("HTTP/1.1 204 No Content\r\n{extra}Connection: close\r\nContent-Length: 0\r\n\r\n")
}

#[test]
fn sends_json_body() {
    let (url, rx) = mock(vec![ok("")]);
    Sender::new(&url).send(&["```ansi\nhi\n```".to_string()]).unwrap();
    let body: serde_json::Value = serde_json::from_str(&rx.recv().unwrap()).unwrap();
    assert_eq!(body["content"], "```ansi\nhi\n```");
}

#[test]
fn retries_after_429_using_retry_after() {
    let b = r#"{"message":"You are being rate limited.","retry_after":0.3,"global":false}"#;
    let limited = format!(
        "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
        b.len(),
        b
    );
    let (url, rx) = mock(vec![limited, ok("")]);
    let t = Instant::now();
    Sender::new(&url).send(&["x".to_string()]).unwrap();
    assert!(t.elapsed() >= Duration::from_millis(290), "{:?}", t.elapsed());
    assert_eq!(rx.try_iter().count(), 2);
}

#[test]
fn sleeps_when_bucket_exhausted() {
    let (url, _rx) = mock(vec![ok("X-RateLimit-Remaining: 0\r\nX-RateLimit-Reset-After: 0.4\r\n")]);
    let t = Instant::now();
    Sender::new(&url).send(&["x".to_string()]).unwrap();
    assert!(t.elapsed() >= Duration::from_millis(390), "{:?}", t.elapsed());
}

#[test]
fn no_sleep_when_remaining() {
    let (url, _rx) = mock(vec![ok("X-RateLimit-Remaining: 4\r\nX-RateLimit-Reset-After: 5\r\n")]);
    let t = Instant::now();
    Sender::new(&url).send(&["x".to_string()]).unwrap();
    assert!(t.elapsed() < Duration::from_secs(2));
}

#[test]
fn client_error_is_reported_and_url_not_leaked() {
    let r = "HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 9\r\n\r\nnot found".to_string();
    let (url, _rx) = mock(vec![r]);
    let e = Sender::new(&url).send(&["x".to_string()]).unwrap_err();
    assert!(e.contains("404"));
    assert!(!e.contains("tok"));
}

#[test]
fn retries_on_500() {
    let r500 = "HTTP/1.1 500 Internal Server Error\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_string();
    let (url, rx) = mock(vec![r500, ok("")]);
    let mut s = Sender::new(&url);
    s.backoff_base = Duration::from_millis(10);
    s.send(&["x".to_string()]).unwrap();
    assert_eq!(rx.try_iter().count(), 2);
}
