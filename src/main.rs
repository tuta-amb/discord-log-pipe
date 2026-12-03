use discord_log_pipe::ansi::Sanitizer;
use discord_log_pipe::batch::{units_content_only, units_with_embeds, Batcher};
use discord_log_pipe::sender::Sender;
use std::io::{BufRead, Write};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

const USAGE: &str = "usage: <cmd> 2>&1 | discord-log-pipe [--url WEBHOOK_URL] [--interval SECS] [--embeds] [--tee]

  --url URL        webhook URL (or set DISCORD_WEBHOOK_URL; the env var keeps it out of `ps`)
  --interval SECS  max time a log line waits before being sent (default 2)
  --embeds         also use two embeds per message: 8000 chars/request instead of 2000
  --tee            echo stdin to stdout as well";

fn main() {
    let mut url = std::env::var("DISCORD_WEBHOOK_URL").ok();
    let mut interval = 2.0f64;
    let mut embeds = false;
    let mut tee = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--url" => url = args.next(),
            "--interval" => {
                interval = args.next().and_then(|v| v.parse().ok()).unwrap_or_else(|| die("bad --interval"))
            }
            "--embeds" => embeds = true,
            "--tee" => tee = true,
            "-h" | "--help" => {
                println!("{USAGE}");
                return;
            }
            _ => die(&format!("unknown argument {a}\n{USAGE}")),
        }
    }
    let url = url.unwrap_or_else(|| die(&format!("no webhook url\n{USAGE}")));
    if !(interval.is_finite() && interval > 0.0) {
        die("--interval must be > 0");
    }
    let interval = Duration::from_secs_f64(interval);

    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        let mut r = stdin.lock();
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match r.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if tx.send(String::from_utf8_lossy(&buf).into_owned()).is_err() {
                        break;
                    }
                }
            }
        }
    });

    let sender = Sender::new(&url);
    let mut san = Sanitizer::new();
    let mut batcher = Batcher::new(if embeds { units_with_embeds() } else { units_content_only() });
    let mut first_at: Option<Instant> = None;

    let send_all = |reqs: Vec<Vec<String>>| {
        for r in reqs {
            if let Err(e) = sender.send(&r) {
                eprintln!("discord-log-pipe: {e}");
            }
        }
    };

    loop {
        let msg = match first_at {
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(t) => rx.recv_timeout(interval.saturating_sub(t.elapsed())),
        };
        match msg {
            Ok(line) => {
                if tee {
                    let _ = std::io::stdout().write_all(line.as_bytes());
                    let _ = std::io::stdout().flush();
                }
                batcher.push_items(&san.feed_line(&line));
                if first_at.is_none() && !batcher.is_empty() {
                    first_at = Some(Instant::now());
                }
                send_all(batcher.take_ready());
                if batcher.is_empty() {
                    first_at = None;
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                send_all(batcher.flush());
                first_at = None;
            }
            Err(RecvTimeoutError::Disconnected) => {
                send_all(batcher.flush());
                break;
            }
        }
    }
}

fn die(msg: &str) -> ! {
    eprintln!("discord-log-pipe: {msg}");
    std::process::exit(2);
}
