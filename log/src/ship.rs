use std::{
    sync::{
        OnceLock,
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};
const LIMIT: usize = 64 * 1024;
type Entry = (Vec<u8>, bool);
pub struct Queue {
    tx: Option<SyncSender<Entry>>,
    worker: Option<thread::JoinHandle<()>>,
}
fn warn() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| eprintln!("log shipping lost a batch"));
}
impl Queue {
    pub fn new(url: String) -> Self {
        let uri = url.parse::<ureq::http::Uri>().expect("invalid LOG_SHIP");
        assert!(
            uri.host().is_some() && matches!(uri.scheme_str(), Some("https" | "http")),
            "invalid LOG_SHIP"
        );
        let (tx, rx) = mpsc::sync_channel(256);
        let token = std::env::var("LOG_SHIP_TOKEN")
            .ok()
            .filter(|v| !v.is_empty());
        Self {
            tx: Some(tx),
            worker: Some(thread::spawn(move || pump(rx, url, token))),
        }
    }
    pub fn send(&self, line: Vec<u8>, root_end: bool) {
        if line.len() > LIMIT
            || self
                .tx
                .as_ref()
                .unwrap()
                .try_send((line, root_end))
                .is_err()
        {
            warn()
        }
    }
}
impl Drop for Queue {
    fn drop(&mut self) {
        drop(self.tx.take());
        if self.worker.take().unwrap().join().is_err() {
            warn()
        }
    }
}
fn pump(rx: Receiver<Entry>, url: String, token: Option<String>) {
    let config = ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(5)))
        .build();
    let agent = ureq::Agent::new_with_config(config);
    let send = |data: &mut Vec<u8>| {
        if data.is_empty() {
            return;
        }
        let mut req = agent
            .post(&url)
            .header("Content-Type", "text/plain;charset=utf-8");
        if let Some(t) = &token {
            req = req.header("Authorization", format!("Bearer {t}"));
        }
        if !req.send(data.as_slice()).is_ok_and(|r| r.status() == 204) {
            warn()
        }
        data.clear();
    };
    let mut batch = Vec::new();
    let mut count = 0;
    let delay = Duration::from_secs(2);
    let mut deadline = Instant::now() + delay;
    loop {
        let wait = if count == 0 {
            delay
        } else {
            deadline.saturating_duration_since(Instant::now())
        };
        match rx.recv_timeout(wait) {
            Ok((line, end)) => {
                if batch.len() + 1 + line.len() > LIMIT || Instant::now() >= deadline {
                    send(&mut batch);
                    count = 0;
                }
                if count == 0 {
                    deadline = Instant::now() + delay
                } else {
                    batch.push(b'\n')
                }
                batch.extend(line);
                count += 1;
                if count == 50 || end {
                    send(&mut batch);
                    count = 0;
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                send(&mut batch);
                count = 0;
            }
            Err(RecvTimeoutError::Disconnected) => {
                send(&mut batch);
                break;
            }
        }
    }
}
