//! The list of processes as it is shown: its columns, its rows and their order.

use std::cmp::Ordering;
use std::collections::HashSet;

use fast_common::text;

use crate::processes::{Group, Id, Kind, Process};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Column {
    Name,
    Pid,
    User,
    Cpu,
    Memory,
    Disk,
    Network,
    Gpu,
    GpuMemory,
    Threads,
    Handles,
    Time,
    Commit,
    Status,
}

/// All but the name, which is always there: what the column is called, how wide it is, and what it is kept as.
pub const COLUMNS: [(Column, &str, f32); 13] = [
    (Column::Status, "Status", 104.0),
    (Column::Pid, "PID", 64.0),
    (Column::User, "User", 100.0),
    (Column::Cpu, "Processor", 80.0),
    (Column::Memory, "Memory", 84.0),
    (Column::Disk, "Read and write", 100.0),
    (Column::Network, "Network", 84.0),
    (Column::Gpu, "Graphics", 76.0),
    (Column::GpuMemory, "Graphics memory", 112.0),
    (Column::Threads, "Threads", 68.0),
    (Column::Handles, "Handles", 72.0),
    (Column::Time, "Processor time", 100.0),
    (Column::Commit, "Reserved", 84.0),
];

pub const USUAL: [Column; 7] =
    [Column::Status, Column::Pid, Column::Cpu, Column::Memory, Column::Disk, Column::Network, Column::Gpu];

/// One process, or a group of them added up.
#[derive(Clone, Debug, Default)]
pub struct Sum {
    pub cpu: f32,
    pub memory: u64,
    pub commit: u64,
    pub disk: f64,
    pub network: Option<f64>,
    pub gpu: Option<f32>,
    pub gpu_memory: u64,
    pub threads: u32,
    pub handles: u32,
    pub time: u64,
}

impl Sum {
    fn add(&mut self, p: &Process) {
        self.cpu += p.cpu;
        self.memory += p.memory;
        self.commit += p.commit;
        self.disk += p.read + p.written;
        self.network = p.network.map_or(self.network, |n| Some(self.network.unwrap_or(0.0) + n));
        self.gpu = p.gpu.map_or(self.gpu, |g| Some((self.gpu.unwrap_or(0.0) + g).min(100.0)));
        self.gpu_memory += p.gpu_memory;
        self.threads += p.threads;
        self.handles += p.handles;
        self.time += p.time;
    }

    /// For sorting.
    fn number(&self, column: Column) -> f64 {
        match column {
            Column::Cpu => self.cpu as f64,
            Column::Memory => self.memory as f64,
            Column::Commit => self.commit as f64,
            Column::Disk => self.disk,
            Column::Network => self.network.unwrap_or(-1.0),
            Column::Gpu => self.gpu.unwrap_or(-1.0) as f64,
            Column::GpuMemory => self.gpu_memory as f64,
            Column::Threads => self.threads as f64,
            Column::Handles => self.handles as f64,
            Column::Time => self.time as f64,
            _ => 0.0,
        }
    }

    pub fn text(&self, column: Column) -> String {
        match column {
            Column::Cpu => percent(self.cpu),
            Column::Memory => text::size(self.memory),
            Column::Commit => text::size(self.commit),
            Column::Disk => rate(self.disk),
            Column::Network => self.network.map_or("–".into(), rate),
            Column::Gpu => self.gpu.map_or(String::new(), percent),
            Column::GpuMemory if self.gpu_memory == 0 => String::new(),
            Column::GpuMemory => text::size(self.gpu_memory),
            Column::Threads => text::count(self.threads as u64),
            Column::Handles => text::count(self.handles as u64),
            Column::Time => duration(self.time / 10_000_000),
            _ => String::new(),
        }
    }

    /// How strongly a cell is coloured, between 0 and 1.
    pub fn heat(&self, column: Column, memory: u64) -> f32 {
        let part = match column {
            Column::Cpu => self.cpu / 60.0,
            Column::Memory => self.memory as f32 / memory.max(1) as f32 * 3.0,
            Column::Disk => (self.disk / 80e6) as f32,
            Column::Network => (self.network.unwrap_or(0.0) / 12e6) as f32,
            Column::Gpu => self.gpu.unwrap_or(0.0) / 80.0,
            _ => return 0.0,
        };
        // small ones can be seen too
        if part < 0.002 { 0.0 } else { part.clamp(0.0, 1.0).sqrt() }
    }
}

pub fn percent(p: f32) -> String {
    match p {
        p if p < 0.05 => "0 %".into(),
        p if p < 99.95 => format!("{p:.1} %"),
        _ => "100 %".into(),
    }
}

pub fn rate(bytes: f64) -> String {
    if bytes < 0.5 { "0".into() } else { format!("{}/s", text::size(bytes as u64)) }
}

/// "2:03:04", or with days.
pub fn duration(seconds: u64) -> String {
    let (days, hours, minutes, seconds) = (seconds / 86400, seconds / 3600 % 24, seconds / 60 % 60, seconds % 60);
    if days > 0 {
        format!("{days} d {hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{hours}:{minutes:02}:{seconds:02}")
    }
}

/// Which row is meant, also when the list was measured again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pick {
    Head(Kind),
    /// An app with all its processes, named by the first.
    Group(Id),
    One(Id),
}

#[derive(Clone, Debug)]
pub struct Row {
    pub pick: Pick,
    /// The place of the process in the list, or how many rows are below a heading.
    pub at: usize,
    /// How many processes a group has.
    pub count: usize,
    /// One of the processes below its open group.
    pub inside: bool,
    pub sum: Sum,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::App, Kind::Background, Kind::Windows];
    pub fn name(self) -> &'static str {
        match self {
            Kind::App => "Apps",
            Kind::Background => "In the background",
            Kind::Windows => "Windows",
        }
    }
}

/// How the list is looked at.
pub struct View<'a> {
    pub sort: (Column, bool),
    pub grouped: bool,
    pub filter: &'a str,
    /// The groups that are open, and the headings that are closed.
    pub open: &'a HashSet<Pick>,
    pub closed: &'a HashSet<Kind>,
}

fn status(p: &Process) -> &'static str {
    match () {
        _ if p.hung => "Not responding",
        _ if p.suspended => "Suspended",
        _ if p.efficient => "Efficiency",
        _ => "",
    }
}

pub fn status_of(list: &[Process], row: &Row, groups: &[Group]) -> &'static str {
    match row.pick {
        Pick::Group(_) => {
            let members = groups.iter().find(|g| g.members[0] == row.at).map_or(&[][..], |g| &g.members);
            let hung = members.iter().any(|m| list[*m].hung);
            let first = status(&list[row.at]);
            // one page that rests doesn't make the whole browser rest
            if hung { "Not responding" } else { first }
        }
        _ => status(&list[row.at]),
    }
}

fn order(list: &[Process], a: &Row, b: &Row, (column, down): (Column, bool)) -> Ordering {
    let (p, q) = (&list[a.at], &list[b.at]);
    let name = || cmp_names(p.title(), q.title());
    let order = match column {
        Column::Name => name(),
        Column::Pid => p.id.0.cmp(&q.id.0),
        Column::User => {
            let user = |p: &Process| p.facts.as_ref().map(|f| f.user.to_lowercase());
            user(p).cmp(&user(q))
        }
        Column::Status => status(p).cmp(status(q)),
        _ => a.sum.number(column).total_cmp(&b.sum.number(column)),
    };
    let order = if down { order.reverse() } else { order };
    // the same order every time, or rows with equal numbers would jump
    order.then_with(name).then(p.id.cmp(&q.id))
}

fn cmp_names(a: &str, b: &str) -> Ordering {
    a.chars().flat_map(char::to_lowercase).cmp(b.chars().flat_map(char::to_lowercase))
}

/// All words must be in the name, the program, the title of the window, the services or the number.
fn found(p: &Process, words: &[String]) -> bool {
    if words.is_empty() {
        return true;
    }
    let number = p.id.0.to_string();
    let places = [p.title(), &p.name, p.window.as_deref().unwrap_or(""), &p.services, &number, p.path()];
    let places = places.map(str::to_lowercase);
    words.iter().all(|w| places.iter().any(|t| t.contains(w)))
}

pub fn rows(list: &[Process], groups: &[Group], view: &View) -> Vec<Row> {
    let words: Vec<String> = view.filter.split_whitespace().map(str::to_lowercase).collect();
    let one = |at: usize| {
        let mut sum = Sum::default();
        sum.add(&list[at]);
        Row { pick: Pick::One(list[at].id), at, count: 1, inside: view.grouped, sum }
    };
    let mut out = Vec::new();
    if !view.grouped {
        for g in groups {
            out.extend(g.members.iter().filter(|m| found(&list[**m], &words)).map(|m| one(*m)));
        }
        out.sort_by(|a, b| order(list, a, b, view.sort));
        return out;
    }
    for kind in Kind::ALL {
        let mut tops = Vec::new();
        for g in groups.iter().filter(|g| g.kind == kind) {
            if !g.members.iter().any(|m| found(&list[*m], &words)) {
                continue;
            }
            let mut sum = Sum::default();
            g.members.iter().for_each(|m| sum.add(&list[*m]));
            let (at, count) = (g.members[0], g.members.len());
            let pick = if count > 1 { Pick::Group(list[at].id) } else { Pick::One(list[at].id) };
            tops.push((Row { pick, at, count, inside: false, sum }, g));
        }
        if tops.is_empty() {
            continue;
        }
        tops.sort_by(|a, b| order(list, &a.0, &b.0, view.sort));
        let pick = Pick::Head(kind);
        out.push(Row { pick, at: tops.len(), count: 0, inside: false, sum: Sum::default() });
        if view.closed.contains(&kind) && words.is_empty() {
            continue;
        }
        for (row, g) in tops {
            let open = row.count > 1 && view.open.contains(&row.pick);
            out.push(row);
            if open {
                let mut inner: Vec<Row> = g.members.iter().map(|m| one(*m)).collect();
                inner.sort_by(|a, b| order(list, a, b, view.sort));
                out.extend(inner);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(id: u32, name: &str, cpu: f32) -> Process {
        Process { id: (id, 1), name: name.into(), cpu, ..Default::default() }
    }

    #[test]
    fn sorted_and_filtered() {
        let list =
            [process(4, "b.exe", 1.0), process(8, "a.exe", 2.0), process(12, "a.exe", 3.0), process(16, "C.exe", 1.0)];
        let groups = [
            Group { kind: Kind::App, members: vec![0] },
            Group { kind: Kind::Background, members: vec![1, 2] },
            Group { kind: Kind::Background, members: vec![3] },
        ];
        let (mut open, mut closed) = (HashSet::new(), HashSet::new());
        let show = |open: &HashSet<Pick>, closed: &HashSet<Kind>, filter: &str, grouped, sort| {
            let view = View { sort, grouped, filter, open, closed };
            rows(&list, &groups, &view).iter().map(|r| r.pick).collect::<Vec<_>>()
        };
        let by_cpu = (Column::Cpu, true);
        let (apps, back) = (Pick::Head(Kind::App), Pick::Head(Kind::Background));
        let (one, group) = (|n| Pick::One((n, 1)), Pick::Group((8, 1)));
        assert_eq!(show(&open, &closed, "", true, by_cpu), [apps, one(4), back, group, one(16)]);
        open.insert(group);
        assert_eq!(show(&open, &closed, "", true, by_cpu), [apps, one(4), back, group, one(12), one(8), one(16)]);
        closed.insert(Kind::Background);
        assert_eq!(show(&open, &closed, "", true, by_cpu), [apps, one(4), back]);
        // what is searched for is shown wherever it is
        assert_eq!(show(&HashSet::new(), &closed, "A", true, by_cpu), [back, group]);
        // equal numbers: by name, not by chance
        assert_eq!(show(&open, &closed, "", false, by_cpu), [one(12), one(8), one(4), one(16)]);
        assert_eq!(show(&open, &closed, "16", false, by_cpu), [one(16)]);
    }

    #[test]
    fn words() {
        assert_eq!(duration(3 * 86400 + 3661), "3 d 1:01:01");
        assert_eq!(
            (percent(0.01).as_str(), percent(9.87).as_str(), percent(99.99).as_str()),
            ("0 %", "9.9 %", "100 %")
        );
        assert_eq!(rate(1536.0), "1.5 KB/s");
    }
}
