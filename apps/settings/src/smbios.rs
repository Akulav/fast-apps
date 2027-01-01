//! The table in which the firmware describes the PC: the board, the BIOS, the processor and each stick of memory. It comes
//! from the maker, so nothing in it is trusted to be there or to be right.
#![forbid(unsafe_code)]

use fast_common::text;

use crate::facts::{Fact, Section, group};

/// One entry of the table.
struct Entry<'a> {
    kind: u8,
    data: &'a [u8],
    strings: Vec<String>,
}

impl Entry<'_> {
    fn byte(&self, at: usize) -> Option<u8> {
        self.data.get(at).copied()
    }

    fn word(&self, at: usize) -> Option<u16> {
        Some(u16::from_le_bytes(self.data.get(at..at + 2)?.try_into().ok()?))
    }

    fn long(&self, at: usize) -> Option<u32> {
        Some(u32::from_le_bytes(self.data.get(at..at + 4)?.try_into().ok()?))
    }

    /// The string whose number is at this place. Empty if the maker didn't fill it in.
    fn text(&self, at: usize) -> String {
        let number = self.byte(at).unwrap_or(0) as usize;
        let text = number.checked_sub(1).and_then(|n| self.strings.get(n)).cloned().unwrap_or_default();
        if is_filler(&text) { String::new() } else { text }
    }
}

/// Words that makers forget in there.
fn is_filler(text: &str) -> bool {
    const FILLERS: [&str; 16] = [
        "to be filled by o.e.m.",
        "to be filled by oem",
        "default string",
        "default",
        "system serial number",
        "system product name",
        "system manufacturer",
        "system version",
        "not specified",
        "not applicable",
        "none",
        "n/a",
        "unknown",
        "o.e.m.",
        "oem",
        "sku",
    ];
    let small = text.trim().to_lowercase();
    FILLERS.contains(&&*small)
        || small.starts_with("default string")
        || small.chars().all(|c| matches!(c, '0' | 'x' | ' ' | '.' | '-' | '*'))
}

fn entries(mut table: &[u8]) -> Vec<Entry<'_>> {
    let mut all = Vec::new();
    while let [kind, length, ..] = *table {
        let length = length as usize;
        // the end mark, or something damaged
        if length < 4 || length > table.len() || kind == 127 {
            break;
        }
        let (data, mut rest) = table.split_at(length);
        let mut strings = Vec::new();
        while let Some(end) = rest.iter().position(|b| *b == 0) {
            let (text, after) = (&rest[..end], &rest[end + 1..]);
            rest = after;
            if text.is_empty() {
                break;
            }
            strings.push(String::from_utf8_lossy(text).trim().to_string());
        }
        // without strings there are two zeros all the same
        if strings.is_empty() && rest.first() == Some(&0) {
            rest = &rest[1..];
        }
        all.push(Entry { kind, data, strings });
        table = rest;
    }
    all
}

/// `raw` is what Windows gives: a head of 8 bytes, then the table.
pub fn read(raw: &[u8]) -> Vec<Fact> {
    let mut all = Vec::new();
    let Some(table) = raw.get(8..) else { return all };
    let entries = entries(table);
    let of = |kind: u8| entries.iter().filter(move |e| e.kind == kind);
    if let Some(e) = of(1).next() {
        let name = format!("{} {}", e.text(4), e.text(5));
        group(&mut all, Section::Board, "This PC")
            .top("PC", "Model", name)
            .also("Model", "laptop notebook computer system name")
            .add("Version", e.text(6))
            .add("Family", e.text(0x1A))
            .add("SKU", e.text(0x19))
            .private("Serial number", e.text(7))
            .also("Serial number", "sn service tag pc laptop")
            .private("UUID", uuid(e));
    }
    if let Some(e) = of(2).next() {
        let name = format!("{} {}", e.text(4), e.text(5));
        group(&mut all, Section::Board, "Board")
            .top("Board", "Model", name)
            .also("Model", "motherboard mainboard mobo name")
            .add("Maker", e.text(4))
            .also("Maker", "manufacturer brand vendor")
            .add("Version", e.text(6))
            .also("Version", "revision")
            .private("Serial number", e.text(7))
            .also("Serial number", "sn motherboard");
    }
    if let Some(e) = of(0).next() {
        let own = match (e.byte(0x14), e.byte(0x15)) {
            (Some(major), Some(minor)) if major != 255 => format!("{major}.{minor}"),
            _ => String::new(),
        };
        let size = match e.byte(9) {
            Some(255) => e.word(0x18).map(|w| (w & 0x3FFF) as u64 * if w >> 14 == 1 { 1 << 30 } else { 1 << 20 }),
            size => size.map(|s| (s as u64 + 1) << 16),
        };
        group(&mut all, Section::Board, "BIOS")
            .top("BIOS version", "Version", e.text(5))
            .also("Version", "bios uefi firmware release")
            .top("BIOS date", "Date", bios_date(&e.text(8)))
            .also("Date", "bios uefi release")
            .add("Maker", e.text(4))
            .also("Maker", "manufacturer vendor bios")
            .add("Revision", own)
            .add("Size", size.map(text::size).unwrap_or_default());
    }
    if let Some(e) = of(3).next() {
        let kind = e.byte(5).map_or("", |k| chassis(k & 0x7F));
        group(&mut all, Section::Board, "Case")
            .add("Kind", kind)
            .also("Kind", "chassis type form factor")
            .add("Maker", e.text(4))
            .private("Serial number", e.text(7))
            .private("Asset tag", e.text(8));
    }
    slots(&mut all, of(9));
    processors(&mut all, of(4), of(7));
    memory(&mut all, of(16), of(17));
    all
}

/// Makers write 01/02/2024, with the month first.
fn bios_date(text: &str) -> String {
    match text.split('/').collect::<Vec<_>>()[..] {
        [month, day, year] if year.len() == 4 => format!("{year}-{month}-{day}"),
        _ => text.into(),
    }
}

fn uuid(e: &Entry) -> String {
    let Some(b) = e.data.get(8..24).filter(|b| b.iter().any(|b| *b != 0 && *b != 255)) else { return String::new() };
    let hex = |at: &[usize]| at.iter().map(|i| format!("{:02X}", b[*i])).collect::<String>();
    let parts = [hex(&[3, 2, 1, 0]), hex(&[5, 4]), hex(&[7, 6]), hex(&[8, 9]), hex(&[10, 11, 12, 13, 14, 15])];
    parts.join("-")
}

fn chassis(kind: u8) -> &'static str {
    match kind {
        3 => "Desktop",
        4 => "Low desktop",
        5..=7 => "Tower",
        8 | 9 | 14 => "Laptop",
        10 => "Notebook",
        11 => "Hand-held",
        13 => "All-in-one",
        15 | 16 | 35 => "Mini PC",
        17 | 23 | 28 | 29 => "Server",
        30 => "Tablet",
        31 => "Convertible",
        32 => "Detachable",
        36 => "Stick PC",
        _ => "",
    }
}

fn slots<'a>(all: &mut Vec<Fact>, slots: impl Iterator<Item = &'a Entry<'a>>) {
    let mut to = group(all, Section::Board, "Slots on the board");
    for e in slots {
        let state = match e.byte(7) {
            Some(3) => "Free",
            Some(4) => "In use",
            _ => "",
        };
        to.add(&e.text(4), state).also(&e.text(4), "pcie pci m2 slot expansion");
    }
}

fn processors<'a>(
    all: &mut Vec<Fact>,
    processors: impl Iterator<Item = &'a Entry<'a>>,
    caches: impl Iterator<Item = &'a Entry<'a>>,
) {
    // the last bit of the state says that there is one in the socket
    for e in processors.filter(|e| e.byte(0x18).is_some_and(|s| s & 0x40 != 0)) {
        let number = |short: usize, long: usize| match e.byte(short) {
            Some(255) => e.word(long).unwrap_or(255),
            small => small.unwrap_or(0).into(),
        };
        let some = |n: u16, unit: &str| if n == 0 { String::new() } else { format!("{n}{unit}") };
        group(all, Section::Processor, "Processor")
            .top("Cores", "Cores", some(number(0x23, 0x2A), ""))
            .also("Cores", "cpu core count number")
            .add("Threads", some(number(0x25, 0x2E), ""))
            .also("Threads", "cpu thread count logical")
            .add("Socket", e.text(4))
            .add("Speed now", some(e.word(0x16).unwrap_or(0), " MHz"))
            .also("Speed now", "clock frequency ghz")
            .add("Most the board allows", some(e.word(0x14).unwrap_or(0), " MHz"))
            .add("Base clock", some(e.word(0x12).unwrap_or(0), " MHz"))
            .also("Base clock", "bclk external");
    }
    let mut to = group(all, Section::Processor, "Cache");
    for e in caches {
        // bit 15: counted in 64 KB
        let size = match e.word(9) {
            Some(0xFFFF) => e.long(0x17).map(|s| (s & 0x7FFF_FFFF) as u64 * if s >> 31 == 1 { 65536 } else { 1024 }),
            size => size.map(|s| (s & 0x7FFF) as u64 * if s >> 15 == 1 { 65536 } else { 1024 }),
        };
        let level = e.word(5).unwrap_or(0) & 7;
        if let Some(size) = size.filter(|s| *s > 0) {
            to.add(&format!("Level {}", level + 1), text::size(size))
                .also(&format!("Level {}", level + 1), &format!("cache l{}", level + 1));
        }
    }
}

fn memory_kind(kind: u8) -> &'static str {
    match kind {
        0x12 => "DDR",
        0x13 => "DDR2",
        0x18 => "DDR3",
        0x1A => "DDR4",
        0x1B => "LPDDR",
        0x1C => "LPDDR2",
        0x1D => "LPDDR3",
        0x1E => "LPDDR4",
        0x20 => "HBM",
        0x21 => "HBM2",
        0x22 => "DDR5",
        0x23 => "LPDDR5",
        _ => "",
    }
}

fn memory<'a>(
    all: &mut Vec<Fact>,
    boards: impl Iterator<Item = &'a Entry<'a>>,
    sticks: impl Iterator<Item = &'a Entry<'a>>,
) {
    // only the main memory, not that of the BIOS
    let board = boards.filter(|e| e.byte(5) == Some(3)).last();
    let sticks: Vec<_> = sticks.collect();
    let size_of = |e: &Entry| match e.word(0x0C) {
        None | Some(0 | 0xFFFF) => 0,
        Some(0x7FFF) => (e.long(0x1C).unwrap_or(0) as u64) << 20,
        Some(s) if s >> 15 == 1 => ((s & 0x7FFF) as u64) << 10,
        Some(s) => (s as u64) << 20,
    };
    let filled: Vec<_> = sticks.iter().filter(|e| size_of(e) > 0).collect();
    if filled.is_empty() {
        return;
    }
    let speed =
        |e: &Entry, at| e.word(at).filter(|s| *s > 0 && *s < 0xFFFF).map_or(String::new(), |s| format!("{s} MT/s"));
    let total: u64 = filled.iter().map(|e| size_of(e)).sum();
    let first = filled[0];
    let kind = memory_kind(first.byte(0x12).unwrap_or(0));
    let same = filled.iter().all(|e| size_of(e) == size_of(first));
    let how = if same && filled.len() > 1 {
        format!(" ({} × {})", filled.len(), text::size(size_of(first)))
    } else {
        String::new()
    };
    let most = board.and_then(|e| match e.long(7) {
        Some(0x8000_0000) => Some(u64::from_le_bytes(e.data.get(0x0F..0x17)?.try_into().ok()?)),
        kilobytes => kilobytes.map(|k| (k as u64) << 10),
    });
    let ecc = match board.and_then(|e| e.byte(6)) {
        Some(3) => "None",
        Some(4..=6) => "ECC",
        _ => "",
    };
    group(all, Section::Memory, "All memory")
        .top("Memory", "Installed", format!("{} {kind}{how}", text::size(total)))
        .also("Installed", "ram size amount total capacity gb")
        .top("Memory speed", "Speed", speed(first, 0x20))
        .also("Speed", "ram frequency mhz clock xmp expo")
        .add("Slots", format!("{} of {} in use", filled.len(), sticks.len()))
        .also("Slots", "ram dimm sockets free")
        .add("Most the board takes", most.filter(|m| *m >= total).map(text::size).unwrap_or_default())
        .also("Most the board takes", "maximum max capacity upgrade")
        .add("Error correction", ecc);
    for (i, e) in sticks.iter().enumerate() {
        let place = match e.text(0x10) {
            place if place.is_empty() => format!("Slot {}", i + 1),
            place => place,
        };
        let bank = e.text(0x11);
        // boards call all of them the same now and then
        let twice = sticks.iter().filter(|o| o.text(0x10) == e.text(0x10)).count() > 1;
        let place = if twice && !bank.is_empty() { format!("{place}, {bank}") } else { place };
        let size = size_of(e);
        let mut to = group(all, Section::Memory, place);
        if size == 0 {
            to.add("Size", "Empty");
            continue;
        }
        let volts = e.word(0x26).filter(|v| *v > 0).map_or(String::new(), |v| format!("{:.2} V", v as f32 / 1000.0));
        to.add("Size", text::size(size))
            .add("Kind", memory_kind(e.byte(0x12).unwrap_or(0)))
            .also("Kind", "type")
            .add("Maker", e.text(0x17))
            .also("Maker", "manufacturer brand")
            .add("Model", e.text(0x1A))
            .also("Model", "part number")
            .add("Runs at", speed(e, 0x20))
            .also("Runs at", "speed frequency")
            .add("Made for", speed(e, 0x15))
            .also("Made for", "speed frequency rated")
            .add("Voltage", volts)
            .private("Serial number", e.text(0x18));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An entry with these bytes after the head, and these strings.
    fn entry(kind: u8, body: &[u8], strings: &[&str]) -> Vec<u8> {
        let mut all = vec![kind, body.len() as u8 + 4, 0, 0];
        all.extend(body);
        strings.iter().for_each(|s| all.extend(s.bytes().chain([0])));
        all.extend(if strings.is_empty() { &[0, 0][..] } else { &[0][..] });
        all
    }

    fn table() -> Vec<u8> {
        let mut all = vec![0, 3, 4, 0, 0, 0, 0, 0];
        let mut bios = vec![0u8; 0x16];
        (bios[0], bios[1], bios[4], bios[5]) = (1, 2, 3, 255);
        (bios[0x14], bios[0x10], bios[0x11]) = (32, 5, 17);
        all.extend(entry(0, &bios, &["Megatrends", "F31", "01/02/2024"]));
        all.extend(entry(126, &[], &[]));
        all.extend(entry(2, &[1, 2, 3, 4, 0], &["Gigabyte", "B650", "x.x", "Default string"]));
        let mut stick = vec![0u8; 0x24];
        (stick[9], stick[0x0C], stick[0x13], stick[0x0E]) = (0x40, 1, 2, 0x22);
        (stick[0x1C], stick[0x1D]) = (0x70, 0x17);
        all.extend(entry(17, &stick, &["DIMM 0", "Kingston"]));
        stick[9] = 0;
        all.extend(entry(17, &stick, &["DIMM 1"]));
        all.extend(entry(127, &[], &[]));
        all
    }

    #[test]
    fn a_table() {
        let all = read(&table());
        let value = |group: &str, name: &str| {
            all.iter().find(|f| f.group == group && f.name == name).map(|f| f.value.as_str()).unwrap_or_default()
        };
        assert_eq!((value("BIOS", "Version"), value("BIOS", "Date")), ("F31", "2024-01-02"));
        assert_eq!((value("BIOS", "Size"), value("Board", "Model")), ("32 MB", "Gigabyte B650"));
        assert_eq!((value("Board", "Serial number"), value("DIMM 0", "Maker")), ("", "Kingston"));
        assert_eq!((value("DIMM 0", "Size"), value("DIMM 1", "Size")), ("16 GB", "Empty"));
        assert_eq!((value("DIMM 0", "Runs at"), value("All memory", "Slots")), ("6000 MT/s", "1 of 2 in use"));
        assert_eq!(value("All memory", "Installed"), "16 GB DDR5");
    }

    #[test]
    fn damaged_ones() {
        let whole = table();
        for end in 0..whole.len() {
            read(&whole[..end]);
        }
        for at in 8..whole.len() {
            for with in [0, 1, 4, 127, 255] {
                let mut bad = whole.clone();
                bad[at] = with;
                read(&bad);
            }
        }
    }
}
