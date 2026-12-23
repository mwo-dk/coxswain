//! Pictures read and decoded off the draw (#1466), by at most [`DECODERS`] threads for the whole
//! app: scrolling through many pictures, or a session sending revision after revision, queues
//! jobs, never threads. The newest job goes first; a job whose picture is no longer wanted (its
//! block's state replaced or dropped: [`Decoding`]'s drop) is skipped, and a job under way looks
//! at its flag before it reads, decodes and resizes.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

/// The most threads decoding pictures at once, in the whole app.
pub const DECODERS: usize = 2;

/// What makes a picture's pixels, told whether it is still wanted.
pub type Job = Box<dyn FnOnce(&AtomicBool) -> Option<image::RgbaImage> + Send>;

struct Queued {
    job: Job,
    stop: Arc<AtomicBool>,
    done: SyncSender<Option<image::RgbaImage>>,
}

static QUEUE: Mutex<Vec<Queued>> = Mutex::new(Vec::new());
static READY: Condvar = Condvar::new();
static STARTED: OnceLock<()> = OnceLock::new();
/// Decoder threads started.
pub static THREADS: AtomicUsize = AtomicUsize::new(0);
/// A test's gate, taken by a decoder before each job: held, no job is run.
#[cfg(test)]
pub static GATE: Mutex<()> = Mutex::new(());

/// A picture asked for: its pixels come here, and dropping it says it is no longer wanted.
pub struct Decoding {
    done: Receiver<Option<image::RgbaImage>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Decoding {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Decoding {
    /// The pixels when they come within `wait` (none: no picture); `Err(true)` when they never
    /// will (skipped), `Err(false)` while still to come.
    pub fn wait(&self, wait: Duration) -> Result<Option<image::RgbaImage>, bool> {
        self.done.recv_timeout(wait).map_err(|e| e == RecvTimeoutError::Disconnected)
    }

}

/// Queues `job`, newest first.
pub fn decode(job: Job) -> Decoding {
    STARTED.get_or_init(|| {
        for _ in 0..DECODERS {
            if std::thread::Builder::new().name("pictures".into()).spawn(run).is_ok() {
                THREADS.fetch_add(1, Ordering::Relaxed);
            }
        }
    });
    let (done, rx) = std::sync::mpsc::sync_channel(1);
    let stop = Arc::new(AtomicBool::new(false));
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    // Jobs no longer wanted go now, with what they hold, not when a decoder is free.
    queue.retain(|q| !q.stop.load(Ordering::Relaxed));
    queue.push(Queued { job, stop: stop.clone(), done });
    drop(queue);
    READY.notify_one();
    Decoding { done: rx, stop }
}

fn run() {
    loop {
        let q = {
            let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                // Jobs no longer wanted go without a look.
                queue.retain(|q| !q.stop.load(Ordering::Relaxed));
                if let Some(q) = queue.pop() {
                    break q;
                }
                queue = READY.wait(queue).unwrap_or_else(|e| e.into_inner());
            }
        };
        #[cfg(test)]
        drop(GATE.lock().unwrap_or_else(|e| e.into_inner()));
        if q.stop.load(Ordering::Relaxed) {
            continue;
        }
        let Queued { job, stop, done } = q;
        // The crates' decoders are other people's code, and the bytes a user's file: a panic is
        // no picture.
        let image = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let image = job(&stop);
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            // Kept no larger than a terminal shows.
            image.map(|i| if i.width() > super::KEEP || i.height() > super::KEEP { super::fit_pixels(&i, super::KEEP, super::KEEP, false) } else { i })
        }))
        .ok()
        .flatten();
        if stop.load(Ordering::Relaxed) {
            continue;
        }
        let _ = done.send(image);
    }
}

#[cfg(test)]
#[test]
fn quick_revisions_decode_only_the_newest_on_a_few_threads() {
    let ran = Arc::new(AtomicUsize::new(0));
    let job = |n: u32| -> Job {
        let ran = ran.clone();
        Box::new(move |_| {
            ran.fetch_add(1, Ordering::Relaxed);
            Some(image::RgbaImage::new(n, 1))
        })
    };
    // Twenty revisions while the decoders are held: each new one replaces the one before.
    let gate = GATE.lock().unwrap_or_else(|e| e.into_inner());
    let mut last = decode(job(1));
    for n in 2..=20 {
        last = decode(job(n));
    }
    drop(gate);
    let got = last.wait(coxswain_core::test_limit(Duration::from_secs(30))).expect("the newest is decoded");
    assert_eq!(got.map(|i| i.width()), Some(20));
    assert_eq!(ran.load(Ordering::Relaxed), 1, "the nineteen replaced were never run");
    assert!(THREADS.load(Ordering::Relaxed) <= DECODERS);
}
