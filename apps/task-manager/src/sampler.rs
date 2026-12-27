//! The thread that measures. It sends everything it knows to the window, again and again, and does nothing else.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use fast_common::window::Poster;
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

impl Sampler {
    pub fn start<M: Send + 'static>(pause: u32, poster: Poster<M>, wrap: fn(Snapshot) -> M) -> Self {
        PAUSE.store(pause, Relaxed);
        let (wake, asleep) = channel();
        std::thread::spawn(move || {
            run(&asleep, |s| poster.post(wrap(s)), || unsafe { IsIconic(poster.hwnd()) }.as_bool())
        });
        Sampler { wake, pause: &PAUSE }
    }

    pub fn set_pause(&self, milliseconds: u32) {
        self.pause.store(milliseconds, Relaxed);
        self.look_now();
    }

    /// Something was changed, such as a process ended: shows it at once.
    pub fn look_now(&self) {
        let _ = self.wake.send(());
    }
}

fn run(asleep: &Receiver<()>, send: impl Fn(Snapshot) -> bool, minimized: impl Fn() -> bool) {
    let folder = std::env::var("SystemRoot").unwrap_or("C:\\Windows".into());
    let (mut gpus, mut machine) = (Gpus::new(), Machine::new());
    let (mut processes, mut disks) = (Processes::new(), Disks::new());
    let mut looks = 0u32;
    let mut looked = Instant::now();
    loop {
        let seconds = looked.elapsed().as_secs_f64();
        looked = Instant::now();
        let hidden = minimized();
        let mut list = if hidden { Vec::new() } else { processes.measure(&gpus) };
        // what is on top of the list gets its name first
        list.sort_by_key(|p| p.facts.is_none() && p.window.is_none());
        processes.learn(&mut list, looked + Duration::from_millis(if looks == 0 { 15 } else { 60 }));
        let (cpu, memory) = (machine.cpu(), machine.memory());
        let mut now = Snapshot {
            groups: group(&list, &folder),
            cpu,
            memory,
            networks: machine.networks(seconds),
            gpus: gpus.measure(),
            disks: disks.measure(),
            sensors: sensors::read(),
            processes: list,
            same: false,
            first: looks == 0,
        };
        // names are read in small steps, so that the numbers don't wait for them
        let mut names = now.processes.clone();
        let mut unknown = names.iter().any(|p| p.facts.is_none());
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
