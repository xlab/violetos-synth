//! The sound thread. It alone has the looper and the engine: it takes `Input`s, renders sound a
//! little ahead of what is heard, and leaves the newest view for the screen.
//!
//! Nothing tells an app what was played, so the length of the queue goes by the clock, which the
//! phone's mixer goes by too. After each rest it starts anew.
use std::fs::File;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::engine::Engine;
use crate::looper::{Looper, Saves};
use crate::store;
use crate::types::{Input, Sounds, View, RATE};

const DEVICE: &str = "/dev/violet/audio";
const O_NONBLOCK: i32 = 0o4000;

/// Frames rendered at once. Writing them costs the phone about as much as a hundred more frames.
const BLOCK: usize = 512;
const BLOCK_TIME: Duration = Duration::from_nanos(BLOCK as u64 * 1_000_000_000 / RATE as u64);
/// So many blocks may be rendered before the next look at the inputs: they fill an empty queue.
const BLOCKS: usize = 5;
/// At least so much sound waits to be played; more after it ran dry, and less again after a rest.
const QUEUE: Duration = Duration::from_millis(40);
const MORE: Duration = Duration::from_millis(10);
const MOST: Duration = Duration::from_millis(120);
/// The sound that the phone has room for.
const FULL: Duration = Duration::from_millis(341);

/// How long the screen waits for the answer to a touch before it draws without it.
const ANSWER: Duration = Duration::from_millis(10);

/// What the screen gets to see.
struct Shown {
    view: View,
    wave: [f32; 2048],
    /// The inputs that it shows.
    taken: usize,
}

type Slot = Arc<(Mutex<Shown>, Condvar)>;

/// The sound thread as the screen thread sees it.
pub struct Player {
    inputs: Sender<Input>,
    sent: usize,
    /// How many of those the last view had seen.
    seen: usize,
    slot: Slot,
    thread: JoinHandle<()>,
}

impl Player {
    /// Plays until `finish`, and saves what changes in `dir`.
    pub fn start(looper: Looper, engine: Engine, dir: PathBuf) -> Player {
        let (inputs, waiting) = mpsc::channel();
        let slot = Arc::new((Mutex::new(Shown { view: looper.view(0.0), wave: [0.0; 2048], taken: 0 }), Condvar::new()));
        let shown = slot.clone();
        let thread = thread::spawn(move || {
            let (saves, changed) = mpsc::channel();
            let saver = thread::spawn(move || save(dir, changed));
            Desk { looper, engine, slot: shown, saves, taken: 0, device: None, end: None, queue: QUEUE }.run(waiting);
            let _ = saver.join();
        });
        Player { inputs, sent: 0, seen: 0, slot, thread }
    }

    pub fn send(&mut self, input: Input) {
        self.sent += 1;
        // It ends only with the app.
        let _ = self.inputs.send(input);
    }

    /// The newest view and the last sound.
    pub fn look(&mut self, view: &mut View, wave: &mut [f32; 2048]) {
        let (shown, answered) = &*self.slot;
        let shown = shown.lock().unwrap();
        let (shown, _) = answered.wait_timeout_while(shown, ANSWER, |shown| shown.taken != self.sent).unwrap();
        view.clone_from(&shown.view);
        *wave = shown.wave;
        self.seen = shown.taken;
    }

    /// The last view did not yet show all inputs.
    pub fn behind(&self) -> bool {
        self.seen != self.sent
    }

    /// Does what was sent, and ends when all is saved.
    pub fn finish(self) {
        drop(self.inputs);
        let _ = self.thread.join();
    }
}

struct Desk {
    looper: Looper,
    engine: Engine,
    slot: Slot,
    saves: Sender<Saves>,
    taken: usize,
    /// Only while it sounds: an app that keeps it open is taken for one that plays.
    device: Option<File>,
    /// When the last rendered frame will have been played. None at rest.
    end: Option<Instant>,
    /// How much shall wait to be played.
    queue: Duration,
}

impl Desk {
    fn run(mut self, inputs: Receiver<Input>) {
        loop {
            // as it is heard, not as it is rendered
            let view = self.looper.view(self.engine.now() - self.waiting().as_secs_f64());
            let input = if view.sounding || !self.engine.idle() {
                (0..BLOCKS).for_each(|_| self.render());
                self.show(view);
                inputs.recv_timeout(self.waiting().saturating_sub(self.queue))
            } else {
                self.rest();
                self.show(view);
                inputs.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            match input {
                Ok(input) => {
                    for input in std::iter::once(input).chain(inputs.try_iter()) {
                        self.looper.input(&mut self.engine, input);
                        self.taken += 1;
                    }
                    let saves = self.looper.take_saves();
                    if saves != Saves::default() {
                        let _ = self.saves.send(saves);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    /// Leaves the view for the screen.
    fn show(&mut self, view: View) {
        let (shown, answered) = &*self.slot;
        // The sound does not wait for the screen: after the next block it is shown as well.
        let shown = if self.end.is_some() { shown.try_lock().ok() } else { shown.lock().ok() };
        if let Some(mut shown) = shown {
            shown.view = view;
            self.engine.scope(&mut shown.wave);
            if std::mem::replace(&mut shown.taken, self.taken) != self.taken {
                answered.notify_one();
            }
        }
    }

    /// How much sound was rendered and not yet played.
    fn waiting(&self) -> Duration {
        self.end.map_or(Duration::ZERO, |end| end.saturating_duration_since(Instant::now()))
    }

    /// Renders and writes a block, if one is due.
    fn render(&mut self) {
        if self.end.is_none() {
            self.device = File::options().write(true).custom_flags(O_NONBLOCK).open(DEVICE).ok();
        }
        let now = Instant::now();
        let end = match self.end {
            Some(end) if end > now + self.queue => return,
            Some(end) if end < now => {
                self.queue = (self.queue + MORE).min(MOST);
                now
            }
            end => end.unwrap_or(now),
        };
        let mut frames = [[0.0; 2]; BLOCK];
        let until = self.engine.now() + BLOCK as f64 / f64::from(RATE);
        self.looper.advance(&mut self.engine, until);
        self.engine.render(&mut frames);
        let bytes: Vec<u8> = frames.iter().flatten().flat_map(|x| sample(*x).to_le_bytes()).collect();
        self.end = Some(match self.device.as_mut().map(|device| device.write(&bytes)) {
            // without a device it goes on, so that the screen does
            None => end + BLOCK_TIME,
            Some(Ok(size)) if size == bytes.len() => end + BLOCK_TIME,
            // There was no room: the phone plays more slowly than its clock goes.
            Some(_) => now + FULL,
        });
    }

    fn rest(&mut self) {
        self.device = None;
        self.end = None;
        self.queue = self.queue.saturating_sub(MORE).max(QUEUE);
    }
}

/// Rounds to 16 bits. Near full scale it bends, so that nothing is cut off.
fn sample(x: f32) -> i16 {
    const KNEE: f32 = 0.95;
    let over = (x.abs() - KNEE).max(0.0);
    let y = x.abs().min(KNEE) + over / (1.0 + over / (1.0 - KNEE));
    (y.copysign(x) * 32767.0).round() as i16
}

/// Writes what changed until the sound thread ends. It may take most of a second.
fn save(dir: PathBuf, changed: Receiver<Saves>) {
    while let Ok(mut saves) = changed.recv() {
        for newer in changed.try_iter() {
            saves = Saves { sound: newer.sound.or(saves.sound), tracks: newer.tracks.or(saves.tracks) };
        }
        if let Err(error) = store::save(&dir, &saves) {
            violet::log(&format!("synth cannot save: {error}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::sample;

    #[test]
    fn only_what_is_too_loud_is_bent() {
        for x in [0.0, 0.25, -0.6, 0.949] {
            assert_eq!(sample(x), (x * 32767.0).round() as i16);
        }
        let loud = [0.95, 1.0, 1.2, 3.0, 100.0].map(sample);
        assert!(loud.is_sorted() && loud[0] < loud[1] && loud[4] > 32700, "{loud:?}");
        assert_eq!(sample(-1.2), -sample(1.2));
    }
}
