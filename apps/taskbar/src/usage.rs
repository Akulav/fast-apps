//! How busy the processor, the graphics card and the memory are, for the small rings, bars or graphs on the right. Nothing is asked
//! while they are turned off or while no bar can be seen.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use fast_common::gpu::Gpus;
use fast_common::{settings, text};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;

/// In percent, and for the memory in bytes too.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Usage {
    pub processor: u32,
    /// None without a real card.
    pub graphics: Option<u32>,
    pub memory: u32,
    /// In tenths of a GB, so that it doesn't change all the time.
    used: u64,
    total: u64,
}

/// One of the three.
pub struct Cell {
    pub name: &'static str,
    pub part: u32,
    /// Its colour in dark and in light, as in Fast Task Manager.
    pub inks: (u32, u32),
}

/// So many looks a graph goes back: about a minute.
pub const PAST: usize = 30;

impl Usage {
    pub fn cells(self) -> Vec<Cell> {
        let cell = |name, part, inks| Cell { name, part, inks };
        let graphics = self.graphics.map(|g| cell("GPU", g, (0xe5609a, 0xbf2f74)));
        let processor = cell("CPU", self.processor, (0x3d8bff, 0x1f6fe0));
        let memory = cell("RAM", self.memory, (0x9a7bff, 0x7a45d6));
        [Some(processor), graphics, Some(memory)].into_iter().flatten().collect()
    }

    pub fn words(self) -> String {
        let graphics = self.graphics.map_or(String::new(), |g| format!(" · Graphics card {g} %"));
        let (used, total) = (text::size(self.used * TENTH), text::size(self.total));
        format!("Processor {} %{graphics} · Memory {used} of {total}", self.processor)
    }
}

const TENTH: u64 = (1 << 30) / 10;
/// Often enough to see something, and no work worth mentioning.
const EVERY: Duration = Duration::from_millis(1900);

struct Sampler {
    /// Idle, and at work with the idle time in it.
    times: (u64, u64),
    cards: Gpus,
}

static SAMPLER: Mutex<Option<Sampler>> = Mutex::new(None);
static ASKED: Mutex<Option<Instant>> = Mutex::new(None);

fn times() -> Option<(u64, u64)> {
    let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
    let whole = |t: FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
    Some((whole(idle), whole(kernel) + whole(user)))
}

/// In percent, between two looks.
fn busy(before: (u64, u64), now: (u64, u64)) -> u32 {
    let (idle, all) = (now.0.saturating_sub(before.0), now.1.saturating_sub(before.1));
    (100 * all.saturating_sub(idle) + all / 2).checked_div(all).unwrap_or(0) as u32
}

impl Sampler {
    fn new() -> Self {
        Sampler { times: times().unwrap_or_default(), cards: Gpus::default() }
    }

    fn measure(&mut self) -> Option<Usage> {
        let now = times()?;
        let before = std::mem::replace(&mut self.times, now);
        let mut memory = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        unsafe { GlobalMemoryStatusEx(&mut memory) }.ok()?;
        Some(Usage {
            processor: busy(before, now),
            graphics: self.cards.busiest().map(|g| g.round() as u32),
            memory: memory.dwMemoryLoad,
            used: memory.ullTotalPhys.saturating_sub(memory.ullAvailPhys) / TENTH,
            total: memory.ullTotalPhys,
        })
    }
}

/// Called by every bar once a second; now and then it measures, for all of them. None: they are turned off.
pub fn look(tell: impl FnOnce(Option<Usage>) + Send + 'static) {
    let on = settings::TASKBAR_USAGE.on();
    let mut asked = ASKED.lock().unwrap();
    if !on && asked.is_none() || on && asked.is_some_and(|a| a.elapsed() < EVERY) {
        return;
    }
    *asked = on.then(Instant::now);
    std::thread::spawn(move || {
        let mut sampler = SAMPLER.lock().unwrap();
        if !on {
            *sampler = None;
            return tell(None);
        }
        let sampler = sampler.get_or_insert_with(|| {
            // it compares with what was before: the first time that is a moment ago, so that the numbers are there at once
            let new = Sampler::new();
            std::thread::sleep(Duration::from_millis(300));
            new
        });
        if let Some(usage) = sampler.measure() {
            tell(Some(usage));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts() {
        assert_eq!(busy((0, 0), (75, 100)), 25);
        assert_eq!(busy((50, 100), (50, 200)), 100);
        assert_eq!((busy((5, 5), (5, 5)), busy((9, 9), (1, 1))), (0, 0));
        // more than fits into 32 bits
        assert_eq!(busy((0, 0), (1 << 40, 1 << 41)), 50);
    }

    #[test]
    fn of_this_pc() {
        let mut sampler = Sampler::new();
        std::thread::sleep(Duration::from_millis(200));
        let begin = Instant::now();
        let usage = sampler.measure().unwrap();
        println!("{usage:?} in {:?}: {}", begin.elapsed(), usage.words());
        assert!(usage.processor <= 100 && usage.graphics.is_none_or(|g| g <= 100) && (1..=100).contains(&usage.memory));
        assert!(usage.words().contains(" of ") && usage.cells().len() >= 2);
    }
}
