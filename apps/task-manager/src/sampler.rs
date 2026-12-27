//! The thread that measures. It sends everything it knows to the window, again and again, and does nothing else.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use fast_common::window::Poster;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::IsIconic;

use crate::disk::{Disk, Disks};
use crate::gpu::{Gpu, Gpus};
use crate::processes::{Group, Process, Processes, group};
use crate::sensors::{self, Sensors};
use crate::system::{Cpu, Machine, Memory, Network};

#[derive(Default)]
pub struct Snapshot {
    /// Empty while the window is minimized.
    pub processes: Vec<Process>,
    pub groups: Vec<Group>,
    pub cpu: Cpu,
    pub memory: Memory,
    pub networks: Vec<Network>,
    pub gpus: Vec<Gpu>,
    pub disks: Vec<Disk>,
    pub sensors: Sensors,
    /// Only the names were added to the last one: nothing for the graphs.
    pub same: bool,
    /// There is nothing to compare with yet, so all the rates are zero.
    pub first: bool,
}

pub struct Sampler {
    wake: Sender<()>,
    /// Milliseconds between two looks.
    pause: &'static AtomicU32,
}

static PAUSE: AtomicU32 = AtomicU32::new(1000);

/// The window, as the thread sees it.
struct Window {
    asleep: Receiver<()>,
    /// False if it is gone.
    send: Box<dyn Fn(Snapshot) -> bool + Send>,
    minimized: Box<dyn Fn() -> bool + Send>,
}

/// It measures already, while the window is still being made.
pub struct Early(Sender<Window>);

impl Early {
    pub fn start() -> Self {
        let (window, opened) = channel();
        std::thread::spawn(move || run(&opened));
        Early(window)
    }

    pub fn show<M: Send + 'static>(self, pause: u32, poster: Poster<M>, wrap: fn(Snapshot) -> M) -> Sampler {
        PAUSE.store(pause, Relaxed);
        let (wake, asleep) = channel();
        let hwnd = poster.hwnd().0 as isize;
        let _ = self.0.send(Window {
            asleep,
            send: Box::new(move |s| poster.post(wrap(s))),
            minimized: Box::new(move || unsafe { IsIconic(HWND(hwnd as _)) }.as_bool()),
        });
        Sampler { wake, pause: &PAUSE }
    }
}

/// The disks have a thread of their own: one that sleeps or is about to fail can take seconds to answer, and nothing
/// else should wait for it.
struct AllDisks {
    ask: Sender<()>,
    told: Receiver<Vec<Disk>>,
    last: Vec<Disk>,
    waiting: bool,
}

impl AllDisks {
    fn new() -> Self {
        let mut disks = None;
        Self::with(move || disks.get_or_insert_with(Disks::new).measure())
    }

    fn with(mut measure: impl FnMut() -> Vec<Disk> + Send + 'static) -> Self {
        let ((ask, asked), (tell, told)) = (channel(), channel());
        std::thread::spawn(move || while asked.recv().is_ok() && tell.send(measure()).is_ok() {});
        let _ = ask.send(());
        AllDisks { ask, told, last: Vec::new(), waiting: true }
    }

    /// How the disks are now, or were when they last answered.
    fn measure(&mut self, patience: Duration) -> Vec<Disk> {
        if self.waiting
            && let Ok(late) = self.told.try_recv()
        {
            (self.last, self.waiting) = (late, false);
        }
        if !self.waiting {
            self.waiting = self.ask.send(()).is_ok();
        }
        if let Ok(now) = self.told.recv_timeout(patience) {
            (self.last, self.waiting) = (now, false);
        }
        self.last.clone()
    }
}

impl Sampler {
    pub fn set_pause(&self, milliseconds: u32) {
        self.pause.store(milliseconds, Relaxed);
        self.look_now();
    }

    /// Something was changed, such as a process ended: shows it at once.
    pub fn look_now(&self) {
        let _ = self.wake.send(());
    }
}

fn run(opened: &Receiver<Window>) {
    let mut disks = AllDisks::new();
    let folder = std::env::var("SystemRoot").unwrap_or("C:\\Windows".into());
    let (mut gpus, mut machine) = (Gpus::new(), Machine::new());
    let mut processes = Processes::new();
    let mut window: Option<Window> = None;
    let mut looks = 0u32;
    let mut looked = Instant::now();
    loop {
        let seconds = looked.elapsed().as_secs_f64();
        looked = Instant::now();
        let hidden = window.as_ref().is_some_and(|w| (w.minimized)());
        let mut list = if hidden { Vec::new() } else { processes.measure(&gpus) };
        // what is on top of the list gets its name first
        list.sort_by_key(|p| p.facts.is_none() && p.window.is_none());
        processes.learn(&mut list, looked + Duration::from_millis(if looks == 0 { 30 } else { 60 }));
        let (cpu, memory) = (machine.cpu(), machine.memory());
        let mut now = Snapshot {
            groups: group(&list, &folder),
            cpu,
            memory,
            networks: machine.networks(seconds),
            gpus: gpus.measure(),
            disks: disks.measure(Duration::from_millis(if looks == 0 { 10 } else { 100 })),
            sensors: sensors::read(),
            processes: list,
            same: false,
            first: looks == 0,
        };
        // names are read in small steps, so that the numbers don't wait for them
        let mut names = now.processes.clone();
        let mut unknown = names.iter().any(|p| p.facts.is_none());
        if window.is_none() {
            window = opened.recv().ok();
        }
        let Some(Window { asleep, send, .. }) = &window else { return };
        if !send(std::mem::take(&mut now)) {
            return;
        }
        if looks == 1 {
            machine.watch_speed(); // slow to open, so only once everything is on the screen
        }
        looks = looks.wrapping_add(1);
        // two looks make the first rates: the second one comes soon
        let pause = if looks == 1 { 200 } else { PAUSE.load(Relaxed).max(if hidden { 2000 } else { 100 }) };
        let end = looked + Duration::from_millis(pause as u64);
        while unknown && Instant::now() < end {
            unknown = processes.learn(&mut names, (Instant::now() + Duration::from_millis(100)).min(end));
            let groups = group(&names, &folder);
            if !send(Snapshot { processes: names.clone(), groups, same: true, ..Default::default() }) {
                return;
            }
            unknown &= names.iter().any(|p| p.facts.is_none());
        }
        match asleep.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Err(RecvTimeoutError::Disconnected) => return,
            Ok(()) => {
                // an ended process takes a moment to go; several wishes at once are one
                std::thread::sleep(Duration::from_millis(60));
                while asleep.try_recv().is_ok() {}
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_disk_that_does_not_answer_holds_up_nothing() {
        let (go, gate) = channel::<()>();
        let mut number = 0;
        let mut disks = AllDisks::with(move || {
            let _ = gate.recv();
            number += 1;
            vec![Disk { number, ..Default::default() }]
        });
        let numbers = |d: &[Disk]| d.iter().map(|d| d.number).collect::<Vec<_>>();
        assert!(disks.measure(Duration::from_millis(1)).is_empty());
        go.send(()).unwrap();
        assert_eq!(numbers(&disks.measure(Duration::from_secs(5))), [1]);
        // it hangs: what was known stays
        assert_eq!(numbers(&disks.measure(Duration::from_millis(1))), [1]);
        assert_eq!(numbers(&disks.measure(Duration::from_millis(1))), [1]);
        go.send(()).unwrap();
        assert_eq!(numbers(&disks.measure(Duration::from_secs(5))), [2]);
    }
}
