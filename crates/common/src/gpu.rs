//! Graphics cards: how busy, how warm, how much memory. Asked of Windows' graphics kernel, so it is the same for every
//! maker's card, needs no library of theirs and no administrator.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use windows::Wdk::Graphics::Direct3D::*;
use windows::Win32::Foundation::{HANDLE, LUID};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gpu {
    pub name: String,
    /// The busiest engine, in percent: what Windows calls the card's use.
    pub load: f32,
    /// What each kind of engine does: "3D", "Video decode", …
    pub engines: Vec<(String, f32)>,
    pub memory: u64,
    pub memory_total: u64,
    pub shared: u64,
    pub shared_total: u64,
    /// In °C, if the driver tells.
    pub temperature: Option<f32>,
    pub fan: Option<u32>,
    /// In percent of what the card may take.
    pub power: Option<f32>,
}

struct Node {
    kind: usize,
    running: i64,
}

struct Adapter {
    handle: u32,
    luid: LUID,
    nodes: Vec<Node>,
    kinds: Vec<String>,
    /// For each part of the memory, if it is the PC's own.
    segments: Vec<bool>,
    gpu: Gpu,
}

/// What a process did on the cards until now.
#[derive(Clone, Copy, Default)]
pub struct Use {
    pub running: i64,
    pub memory: u64,
}

pub struct Gpus {
    adapters: Vec<Adapter>,
    asked: Instant,
    listed: Instant,
}

fn info<T: Default>(adapter: u32, kind: KMTQUERYADAPTERINFOTYPE, mut data: T) -> Option<T> {
    let mut ask = D3DKMT_QUERYADAPTERINFO {
        hAdapter: adapter,
        Type: kind,
        pPrivateDriverData: (&raw mut data).cast(),
        PrivateDriverDataSize: size_of::<T>() as u32,
    };
    unsafe { D3DKMTQueryAdapterInfo(&mut ask) }.is_ok().then_some(data)
}

fn statistics(
    luid: LUID,
    process: HANDLE,
    kind: D3DKMT_QUERYSTATISTICS_TYPE,
    number: u32,
) -> Option<D3DKMT_QUERYSTATISTICS_RESULT> {
    let mut ask = D3DKMT_QUERYSTATISTICS { Type: kind, AdapterLuid: luid, hProcess: process, ..Default::default() };
    // the number of a node or of a segment: both are the first field
    ask.Anonymous.QueryNode = D3DKMT_QUERYSTATISTICS_QUERY_NODE { NodeId: number };
    // Windows writes the answer into the question
    unsafe { D3DKMTQueryStatistics(&raw mut ask) }.is_ok().then_some(ask.QueryResult)
}

/// How long an engine was at work until now, in 100 ns.
fn running(luid: LUID, node: u32) -> Option<i64> {
    let answer = statistics(luid, HANDLE::default(), D3DKMT_QUERYSTATISTICS_NODE, node)?;
    Some(unsafe { answer.NodeInformation.GlobalInformation.RunningTime })
}

fn text(units: &[u16]) -> String {
    let end = units.iter().position(|c| *c == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end]).trim().to_string()
}

fn engine_name(node: &DXGK_NODEMETADATA) -> String {
    match node.EngineType {
        DXGK_ENGINE_TYPE_3D => "3D".into(),
        DXGK_ENGINE_TYPE_VIDEO_DECODE => "Video decode".into(),
        DXGK_ENGINE_TYPE_VIDEO_ENCODE => "Video encode".into(),
        DXGK_ENGINE_TYPE_VIDEO_PROCESSING => "Video processing".into(),
        DXGK_ENGINE_TYPE_COPY => "Copy".into(),
        _ => Some(text(&{ node.FriendlyName })).filter(|n| !n.is_empty()).unwrap_or("Other".into()),
    }
}

fn adapters() -> Vec<Adapter> {
    let mut list = D3DKMT_ENUMADAPTERS2::default();
    let mut found = Vec::new();
    unsafe {
        if D3DKMTEnumAdapters2(&mut list).is_err() {
            return Vec::new();
        }
        let mut infos = vec![D3DKMT_ADAPTERINFO::default(); list.NumAdapters as usize];
        list.pAdapters = infos.as_mut_ptr();
        if D3DKMTEnumAdapters2(&mut list).is_err() {
            return Vec::new();
        }
        infos.truncate(list.NumAdapters as usize);
        for i in infos {
            let (handle, luid) = (i.hAdapter, i.AdapterLuid);
            let kind = info(handle, KMTQAITYPE_ADAPTERTYPE, D3DKMT_ADAPTERTYPE::default());
            // bit 0: it can draw, bit 2: only software
            let real = kind.is_some_and(|k| k.Anonymous.Value & 1 == 1 && k.Anonymous.Value & 4 == 0);
            let counts = statistics(luid, HANDLE::default(), D3DKMT_QUERYSTATISTICS_ADAPTER, 0);
            let (Some(counts), true) = (counts, real) else {
                let _ = D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: handle });
                continue;
            };
            let counts = counts.AdapterInformation;
            let (mut nodes, mut kinds) = (Vec::new(), Vec::<String>::new());
            for number in 0..counts.NodeCount.min(256) {
                let ask = D3DKMT_NODEMETADATA { NodeOrdinalAndAdapterIndex: number, ..Default::default() };
                let name =
                    info(handle, KMTQAITYPE_NODEMETADATA, ask).map_or("Other".into(), |n| engine_name(&n.NodeData));
                let kind = kinds.iter().position(|k| *k == name).unwrap_or_else(|| {
                    kinds.push(name);
                    kinds.len() - 1
                });
                nodes.push(Node { kind, running: running(luid, number).unwrap_or(0) });
            }
            let mut gpu = Gpu::default();
            if let Some(names) = info(handle, KMTQAITYPE_ADAPTERREGISTRYINFO, D3DKMT_ADAPTERREGISTRYINFO::default()) {
                gpu.name = text(&names.AdapterString);
            }
            let segments = (0..counts.NbSegments.min(64)).map(|s| {
                let segment =
                    statistics(luid, HANDLE::default(), D3DKMT_QUERYSTATISTICS_SEGMENT, s)?.SegmentInformation;
                let shared = segment.Aperture != 0;
                let total = if shared { &mut gpu.shared_total } else { &mut gpu.memory_total };
                *total = total.saturating_add(segment.CommitLimit); // some say "without a limit"
                Some(shared)
            });
            let segments = segments.map(|s| s.unwrap_or(true)).collect();
            found.push(Adapter { handle, luid, nodes, kinds, segments, gpu });
        }
    }
    found
}

impl Default for Gpus {
    fn default() -> Self {
        Gpus { adapters: adapters(), asked: Instant::now(), listed: Instant::now() }
    }
}

impl Gpus {
    /// How busy the busiest card was since the last time, in percent, and nothing else: that is asked again and again.
    pub fn busiest(&mut self) -> Option<f32> {
        self.look(false);
        self.adapters.iter().map(|a| a.gpu.load).reduce(f32::max)
    }

    /// How the cards are now, and what they did since the last time.
    pub fn measure(&mut self) -> Vec<Gpu> {
        self.look(true);
        self.adapters.iter().map(|a| a.gpu.clone()).collect()
    }

    fn look(&mut self, all: bool) {
        let time = self.asked.elapsed().as_nanos() as f32 / 100.0;
        self.asked = Instant::now();
        let mut gone = false;
        for a in &mut self.adapters {
            let mut answers = 0;
            let mut kinds = vec![0f32; a.kinds.len()];
            for (number, node) in a.nodes.iter_mut().enumerate() {
                let Some(running) = running(a.luid, number as u32) else { continue };
                answers += 1;
                let load = running.saturating_sub(node.running) as f32 / time * 100.0;
                node.running = running;
                // several engines of a kind: the busiest one counts
                kinds[node.kind] = kinds[node.kind].max(load.clamp(0.0, 100.0));
            }
            gone |= answers == 0 && !a.nodes.is_empty();
            a.gpu.load = kinds.iter().copied().fold(0.0, f32::max);
            if !all {
                continue;
            }
            a.gpu.engines = a.kinds.iter().cloned().zip(kinds).collect();
            (a.gpu.memory, a.gpu.shared) = (0, 0);
            for (number, shared) in a.segments.iter().enumerate() {
                let answer = statistics(a.luid, HANDLE::default(), D3DKMT_QUERYSTATISTICS_SEGMENT, number as u32);
                let bytes = answer.map_or(0, |s| unsafe { s.SegmentInformation.BytesResident });
                *(if *shared { &mut a.gpu.shared } else { &mut a.gpu.memory }) += bytes;
            }
            let state = info(a.handle, KMTQAITYPE_ADAPTERPERFDATA, D3DKMT_ADAPTER_PERFDATA::default());
            a.gpu.temperature = state.map(|s| s.Temperature as f32 / 10.0).filter(|t| (1.0..150.0).contains(t));
            a.gpu.fan = state.map(|s| s.FanRPM).filter(|f| (1..20_000).contains(f));
            a.gpu.power = state.map(|s| s.Power as f32 / 10.0).filter(|p| (0.1..1000.0).contains(p));
        }
        // a new driver gives the cards new numbers, and some cards can be pulled out
        if gone && self.listed.elapsed() > Duration::from_secs(5) {
            *self = Gpus::default();
        }
    }

    /// What a process does on all cards. None if it does nothing there, or Windows doesn't let us ask.
    pub fn of_process(&self, process: HANDLE) -> Option<Use> {
        let (mut found, mut any) = (Use::default(), false);
        for a in &self.adapters {
            if statistics(a.luid, process, D3DKMT_QUERYSTATISTICS_PROCESS_ADAPTER, 0).is_none() {
                continue;
            }
            for number in 0..a.nodes.len() as u32 {
                if let Some(node) = statistics(a.luid, process, D3DKMT_QUERYSTATISTICS_PROCESS_NODE, number) {
                    found.running += unsafe { node.ProcessNodeInformation.RunningTime };
                    any = true;
                }
            }
            for (number, shared) in a.segments.iter().enumerate() {
                let answer = statistics(a.luid, process, D3DKMT_QUERYSTATISTICS_PROCESS_SEGMENT, number as u32);
                if let (Some(segment), false) = (answer, *shared) {
                    found.memory += unsafe { segment.ProcessSegmentInformation.BytesCommitted };
                }
            }
        }
        (any && (found.running > 0 || found.memory > 0)).then_some(found)
    }
}

impl Drop for Gpus {
    fn drop(&mut self) {
        for a in &self.adapters {
            let _ = unsafe { D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: a.handle }) };
        }
    }
}

/// The part of the time between two looks that each process was at work on a card.
pub fn loads(
    before: &HashMap<(u32, i64), Use>,
    now: &HashMap<(u32, i64), Use>,
    seconds: f32,
) -> HashMap<u32, (f32, u64)> {
    let part = |key: &(u32, i64), u: &Use| {
        let ran = before.get(key).map_or(0, |b| u.running - b.running).max(0);
        (key.0, ((ran as f32 / 10_000_000.0 / seconds.max(0.001) * 100.0).min(100.0), u.memory))
    };
    now.iter().map(|(key, u)| part(key, u)).collect()
}
