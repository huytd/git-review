//! One background worker builds file diffs so the UI never blocks on git or highlighting.
//! The latest explicit request always wins; idle time is spent prefetching neighbours.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

use crate::diff::{self, FileDiff};
use crate::git::FileEntry;
use crate::highlight::Highlighter;

pub struct Req {
    pub generation: u64,
    pub idx: usize,
    pub entry: FileEntry,
    pub top: PathBuf,
    pub mb: String,
}

pub struct Loaded {
    pub generation: u64,
    pub idx: usize,
    pub path: String,
    pub fd: Arc<FileDiff>,
}

#[derive(Default)]
struct Queue {
    urgent: Option<Req>,
    prefetch: VecDeque<Req>,
}

pub struct Loader {
    shared: Arc<(Mutex<Queue>, Condvar)>,
    pub rx: Receiver<Loaded>,
}

impl Loader {
    pub fn new(hl: Arc<Highlighter>) -> Self {
        let shared = Arc::new((Mutex::new(Queue::default()), Condvar::new()));
        let (tx, rx): (Sender<Loaded>, Receiver<Loaded>) = channel();
        let s = shared.clone();
        thread::spawn(move || {
            // Warm the (large) syntax set while the user is still looking at the first screen.
            hl.highlight("warm.rs", &["fn main() {}"]);
            loop {
                let req = {
                    let (lock, cv) = &*s;
                    let mut q = lock.lock().unwrap();
                    loop {
                        if let Some(r) = q.urgent.take() {
                            break r;
                        }
                        if let Some(r) = q.prefetch.pop_front() {
                            break r;
                        }
                        q = cv.wait(q).unwrap();
                    }
                };
                let fd = diff::load(&req.top, &req.mb, &req.entry, &hl);
                let msg = Loaded { generation: req.generation, idx: req.idx, path: req.entry.path, fd: Arc::new(fd) };
                if tx.send(msg).is_err() {
                    return;
                }
            }
        });
        Loader { shared, rx }
    }

    pub fn request(&self, r: Req) {
        let (lock, cv) = &*self.shared;
        lock.lock().unwrap().urgent = Some(r);
        cv.notify_one();
    }

    pub fn prefetch(&self, reqs: Vec<Req>) {
        let (lock, cv) = &*self.shared;
        let mut q = lock.lock().unwrap();
        q.prefetch.clear();
        q.prefetch.extend(reqs);
        cv.notify_one();
    }
}
