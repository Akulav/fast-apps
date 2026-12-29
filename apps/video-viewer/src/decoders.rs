//! Decoders written in Rust for what Windows can't decode by itself: HEVC pictures, which Microsoft sells as an add-on,
//! and AC-3 sound, which newer Windows versions leave out. The media engine uses them like its own, in this program only.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};
use std::mem::ManuallyDrop;
use std::panic::AssertUnwindSafe;
use std::sync::Mutex;

use rust_h265::{Frame, NalUnit, NalUnitType, PixelData, parse_annex_b, parse_hvcc};
use windows::Win32::Foundation::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows::core::{BOOL, GUID, IUnknown, Interface, PCWSTR, Ref, Result, w};
use windows_core::implement;

/// Pictures decoded at the same time.
const THREADS: usize = 8;

/// A decoded picture or piece of sound.
struct Out {
    data: Vec<u8>,
    time: i64,
    length: i64,
}

trait Decode: Send {
    /// What comes in was decided. Fails if it can't be decoded.
    fn start(&mut self, input: &IMFMediaType) -> Result<()>;
    /// What goes out for it.
    fn output(&self) -> Result<IMFMediaType>;
    fn feed(&mut self, data: &[u8], time: i64, length: i64);
    fn next(&mut self) -> Option<Out>;
    /// Nothing more comes: `next` gives out the rest.
    fn finish(&mut self);
    /// Another place in the file comes next.
    fn restart(&mut self);
}

// ---- pictures ----

#[derive(Default)]
struct Hevc {
    decoder: rust_h265::Decoder,
    width: usize,
    height: usize,
    /// More than 8 bits for each colour.
    deep: bool,
    header: Vec<u8>,
    input: Option<Shared<IMFMediaType>>,
    /// The times of pictures that went in. They come out in order.
    times: BinaryHeap<Reverse<i64>>,
    length: i64,
    ready: VecDeque<Frame>,
    /// Pictures that lean on others from before the place we started at: they never come out.
    first: bool,
    orphans: bool,
}

/// COM objects of the media engine may be used from any thread.
struct Shared<T: Interface>(T);
unsafe impl<T: Interface> Send for Shared<T> {}
unsafe impl<T: Interface> Sync for Shared<T> {}

/// A damaged film may trip a decoder up. That must never reach Windows, which called us: it would end the program.
fn careful<R>(work: impl FnOnce() -> R) -> Result<R> {
    std::panic::catch_unwind(AssertUnwindSafe(work)).map_err(|_| MF_E_INVALID_STREAM_DATA.into())
}

/// The pieces of a picture come with a start code in front of each, or with their length.
fn units(data: &[u8]) -> Vec<NalUnit<'_>> {
    if data.starts_with(&[0, 0, 0, 1]) || data.starts_with(&[0, 0, 1]) && !has_lengths(data) {
        parse_annex_b(data)
    } else {
        parse_hvcc(data, 4)
    }
}

/// A length from 256 to 511 looks like a start code. But only lengths lead from piece to piece to the very end.
fn has_lengths(mut data: &[u8]) -> bool {
    while let Some((length, rest)) = data.split_first_chunk() {
        let Some(rest) = rest.get(u32::from_be_bytes(*length) as usize..) else { return false };
        data = rest;
    }
    data.is_empty()
}

fn hevc() -> rust_h265::Decoder {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(THREADS);
    rust_h265::Decoder::new().with_display_order().with_threads(threads)
}

impl Hevc {
    /// Copies a picture into the layout Windows uses: the brightness, then both colours by turns.
    fn picture(&self, f: &Frame) -> Vec<u8> {
        let bytes = if self.deep { 2 } else { 1 };
        let (w, h) = (self.width, self.height);
        let mut out = vec![0; w * h * 3 / 2 * bytes];
        let (light, colours) = out.split_at_mut(w * h * bytes);
        if self.deep {
            colours.as_chunks_mut().0.iter_mut().for_each(|c| *c = 0x8000u16.to_le_bytes());
        } else {
            colours.fill(128);
        }
        let (fw, fh) = (f.width as usize, f.height as usize);
        // as 16 bits with the value at the top, or as the top 8 bits
        let up = 16 - f.bit_depth as u32;
        let down = f.bit_depth as u32 - 8;
        let put = |plane: &PixelData, at: usize, count: usize, to: &mut [u8], step: usize| match (plane, bytes) {
            (PixelData::U8(p), 1) if step == 1 => to[..count].copy_from_slice(&p[at..at + count]),
            (PixelData::U8(p), 1) => to.iter_mut().step_by(step).zip(&p[at..at + count]).for_each(|(t, v)| *t = *v),
            (PixelData::U16(p), 1) => {
                to.iter_mut().step_by(step).zip(&p[at..at + count]).for_each(|(t, v)| *t = (v >> down) as u8);
            }
            (PixelData::U8(p), _) => {
                let to = to.as_chunks_mut().0.iter_mut().step_by(step);
                to.zip(&p[at..at + count]).for_each(|(t, v)| *t = ((*v as u16) << 8).to_le_bytes());
            }
            (PixelData::U16(p), _) => {
                let to = to.as_chunks_mut().0.iter_mut().step_by(step);
                to.zip(&p[at..at + count]).for_each(|(t, v)| *t = (v << up).to_le_bytes());
            }
        };
        let across = w.min(fw);
        for y in 0..h.min(fh) {
            put(&f.y, y * fw, across, &mut light[y * w * bytes..][..w * bytes], 1);
        }
        // colour is stored for every pixel, for every fourth, or not at all
        let (cw, ch, full) = match f.chroma_format_idc {
            1 => (fw.div_ceil(2), fh.div_ceil(2), false),
            3 => (fw, fh, true),
            _ => return out,
        };
        let mut line = vec![0u8; if full { cw * bytes } else { 0 }];
        for y in 0..(h / 2).min(fh.div_ceil(2)) {
            let row = &mut colours[y * w * bytes..][..w * bytes];
            for (plane, to) in [(&f.u, 0), (&f.v, bytes)] {
                if full {
                    if 2 * y < ch {
                        put(plane, 2 * y * cw, cw, &mut line, 1);
                        for x in 0..(w / 2).min(cw / 2) {
                            row[x * 2 * bytes + to..][..bytes].copy_from_slice(&line[x * 2 * bytes..][..bytes]);
                        }
                    }
                } else {
                    put(plane, y * cw, (w / 2).min(cw), &mut row[to..], 2);
                }
            }
        }
        out
    }

    fn collect(&mut self) {
        while let Some(frame) = self.decoder.next_output() {
            self.ready.push_back(frame);
        }
    }

    fn give(&mut self, data: &[u8]) -> bool {
        let mut shown = false;
        for unit in units(data) {
            let kind = unit.nal_unit_type;
            if kind.is_irap() {
                self.orphans = std::mem::take(&mut self.first) || !(kind.is_idr() || kind.is_cra());
            }
            let orphan = self.orphans && matches!(kind, NalUnitType::RaslN | NalUnitType::RaslR);
            shown |= kind.is_vcl() && !orphan;
            // damaged pictures are shown as far as they go
            let _ = self.decoder.decode_nal(&unit);
        }
        shown
    }
}

impl Decode for Hevc {
    fn start(&mut self, input: &IMFMediaType) -> Result<()> {
        unsafe {
            let size = input.GetUINT64(&MF_MT_FRAME_SIZE)?;
            // both colours together need an even size
            (self.width, self.height) = ((size >> 32) as usize & !1, size as u32 as usize & !1);
            if !(2..=16384).contains(&self.width) || !(2..=16384).contains(&self.height) {
                return Err(MF_E_INVALIDMEDIATYPE.into());
            }
            let size = input.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER).unwrap_or(0) as usize;
            self.header = vec![0; size];
            if size > 0 {
                input.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut self.header, None)?;
            }
        }
        // the fourth byte of the sequence header names the profile: 1 is the one with 8 bits
        let profile = find(&self.header, &[0, 0, 1, 0x42, 1]).and_then(|at| self.header.get(at + 6));
        self.deep = profile.is_some_and(|b| !matches!(b & 0x1f, 1 | 3));
        self.input = Some(Shared(input.clone()));
        self.restart();
        Ok(())
    }

    fn output(&self) -> Result<IMFMediaType> {
        let input = &self.input.as_ref().ok_or(MF_E_TRANSFORM_TYPE_NOT_SET)?.0;
        unsafe {
            let out = MFCreateMediaType()?;
            out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            out.SetGUID(&MF_MT_SUBTYPE, if self.deep { &MFVideoFormat_P010 } else { &MFVideoFormat_NV12 })?;
            out.SetUINT64(&MF_MT_FRAME_SIZE, (self.width as u64) << 32 | self.height as u64)?;
            let stride = self.width * if self.deep { 2 } else { 1 };
            out.SetUINT32(&MF_MT_DEFAULT_STRIDE, stride as u32)?;
            out.SetUINT32(&MF_MT_SAMPLE_SIZE, (stride * self.height * 3 / 2) as u32)?;
            out.SetUINT32(&MF_MT_FIXED_SIZE_SAMPLES, 1)?;
            out.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
            out.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            for key in [&MF_MT_FRAME_RATE, &MF_MT_PIXEL_ASPECT_RATIO] {
                if let Ok(value) = input.GetUINT64(key) {
                    out.SetUINT64(key, value)?;
                }
            }
            // which colours are meant
            for key in [
                &MF_MT_VIDEO_PRIMARIES,
                &MF_MT_TRANSFER_FUNCTION,
                &MF_MT_YUV_MATRIX,
                &MF_MT_VIDEO_NOMINAL_RANGE,
                &MF_MT_VIDEO_ROTATION,
            ] {
                if let Ok(value) = input.GetUINT32(key) {
                    out.SetUINT32(key, value)?;
                }
            }
            Ok(out)
        }
    }

    fn feed(&mut self, data: &[u8], time: i64, length: i64) {
        self.length = length;
        if self.give(data) {
            self.times.push(Reverse(time));
        }
        self.collect();
    }

    fn next(&mut self) -> Option<Out> {
        self.collect();
        let frame = self.ready.pop_front()?;
        let time = self.times.pop().map_or(0, |t| t.0);
        Some(Out { data: self.picture(&frame), time, length: self.length })
    }

    fn finish(&mut self) {
        while let Some(frame) = self.decoder.flush() {
            self.ready.push_back(frame);
        }
    }

    fn restart(&mut self) {
        self.decoder = hevc();
        self.times.clear();
        self.ready.clear();
        (self.first, self.orphans) = (true, false);
        let header = std::mem::take(&mut self.header);
        for unit in units(&header) {
            let _ = self.decoder.decode_nal(&unit);
        }
        self.header = header;
    }
}

fn find(data: &[u8], what: &[u8]) -> Option<usize> {
    data.windows(what.len()).position(|w| w == what)
}

// ---- sound ----

#[derive(Default)]
struct Ac3 {
    decoder: filmcraft_ac3::Decoder,
    channels: usize,
    rate: u32,
    /// The beginning of a frame whose end hasn't come yet.
    rest: Vec<u8>,
    time: i64,
    ready: VecDeque<Out>,
}

impl Ac3 {
    /// Sound for the number of loudspeakers that was agreed on, as 32-bit numbers.
    fn mix(&self, sound: &[Vec<f32>]) -> Vec<u8> {
        let count = sound.first().map_or(0, Vec::len);
        let mut out = Vec::with_capacity(count * self.channels * 4);
        for i in 0..count {
            let at = |c: usize| sound.get(c).map_or(0.0, |s| s[i]);
            for c in 0..self.channels {
                let value = match (sound.len(), self.channels) {
                    (a, b) if a == b => at(c),
                    (1, _) if c < 2 => at(0),
                    // left, right, middle, bass, two behind: the middle and the ones behind go to both sides
                    (6, 2) => (at(c) + 0.707 * at(2) + 0.707 * at(4 + c)) * 0.6,
                    (5, 2) => (at(c) + 0.707 * at(2) + 0.707 * at(3 + c)) * 0.6,
                    _ => at(c),
                };
                out.extend(value.clamp(-1.0, 1.0).to_le_bytes());
            }
        }
        out
    }
}

impl Decode for Ac3 {
    fn start(&mut self, input: &IMFMediaType) -> Result<()> {
        let get = |key: &GUID| unsafe { input.GetUINT32(key) }.unwrap_or(0);
        self.channels = match get(&MF_MT_AUDIO_NUM_CHANNELS) {
            n @ 1..=6 => n as usize,
            _ => 2,
        };
        self.rate = match get(&MF_MT_AUDIO_SAMPLES_PER_SECOND) {
            r @ 8000..=48000 => r,
            _ => 48000,
        };
        Ok(())
    }

    fn output(&self) -> Result<IMFMediaType> {
        if self.channels == 0 {
            return Err(MF_E_TRANSFORM_TYPE_NOT_SET.into());
        }
        let frame = self.channels as u32 * 4;
        // which loudspeakers: the middle, two, two and the middle, four, five, five and bass
        let speakers = [0x4, 0x3, 0x7, 0x33, 0x37, 0x3f][self.channels - 1];
        unsafe {
            let out = MFCreateMediaType()?;
            out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            out.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
            out.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, self.channels as u32)?;
            out.SetUINT32(&MF_MT_AUDIO_CHANNEL_MASK, speakers)?;
            out.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, self.rate)?;
            out.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 32)?;
            out.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, frame)?;
            out.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, frame * self.rate)?;
            out.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
            Ok(out)
        }
    }

    fn feed(&mut self, data: &[u8], time: i64, _: i64) {
        if self.rest.is_empty() {
            self.time = time;
        }
        self.rest.extend_from_slice(data);
        let mut at = 0;
        while let Some(start) = find(&self.rest[at..], &[0x0b, 0x77]) {
            at += start;
            let frame = &self.rest[at..];
            let Ok(header) = filmcraft_ac3::parse_header(frame) else {
                if frame.len() < 8 {
                    break; // the header isn't whole yet
                }
                at += 2;
                continue;
            };
            let size = (header.frame_bytes).max(8);
            if frame.len() < size {
                break;
            }
            let length = header.samples() as i64 * 10_000_000 / header.sample_rate.max(1) as i64;
            if header.is_primary() {
                let data = match self.decoder.decode(&frame[..size]) {
                    Ok(sound) => self.mix(&sound.channels),
                    Err(_) => vec![0; header.samples() * self.channels * 4], // a gap keeps the rest in time
                };
                self.ready.push_back(Out { data, time: self.time, length });
                self.time += length;
            }
            at += size;
        }
        self.rest.drain(..at.min(self.rest.len()));
        if self.rest.len() > 1 << 16 {
            self.rest.clear(); // no AC-3 at all
        }
    }

    fn next(&mut self) -> Option<Out> {
        self.ready.pop_front()
    }

    fn finish(&mut self) {}

    fn restart(&mut self) {
        self.decoder.reset();
        self.rest.clear();
        self.ready.clear();
    }
}

// ---- how Windows talks to a decoder ----

struct State {
    decoder: Box<dyn Decode>,
    input: Option<Shared<IMFMediaType>>,
    output: Option<Shared<IMFMediaType>>,
    /// Decoded, and waiting to be fetched.
    waiting: Option<Out>,
    finishing: bool,
}

#[implement(IMFTransform)]
struct Transform {
    state: Mutex<State>,
    /// The kinds of data it takes.
    kinds: &'static [GUID],
    major: GUID,
    attributes: Shared<IMFAttributes>,
}

fn copy(from: &IMFMediaType) -> Result<IMFMediaType> {
    unsafe {
        let to = MFCreateMediaType()?;
        from.CopyAllItems(&to)?;
        Ok(to)
    }
}

fn only(stream: u32) -> Result<()> {
    if stream == 0 { Ok(()) } else { Err(MF_E_INVALIDSTREAMNUMBER.into()) }
}

/// The data of a sample in one piece.
fn with_data<R>(sample: &IMFSample, read: impl FnOnce(&[u8]) -> R) -> Result<R> {
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer()?;
        let (mut data, mut length) = (std::ptr::null_mut(), 0);
        buffer.Lock(&mut data, None, Some(&mut length))?;
        let result = if data.is_null() || length == 0 {
            read(&[])
        } else {
            read(std::slice::from_raw_parts(data, length as usize))
        };
        buffer.Unlock()?;
        Ok(result)
    }
}

fn sample(out: &Out) -> Result<IMFSample> {
    unsafe {
        let buffer = MFCreateMemoryBuffer(out.data.len() as u32)?;
        let mut to = std::ptr::null_mut();
        buffer.Lock(&mut to, None, None)?;
        std::ptr::copy_nonoverlapping(out.data.as_ptr(), to, out.data.len());
        buffer.Unlock()?;
        buffer.SetCurrentLength(out.data.len() as u32)?;
        let sample = MFCreateSample()?;
        sample.AddBuffer(&buffer)?;
        sample.SetSampleTime(out.time)?;
        if out.length > 0 {
            sample.SetSampleDuration(out.length)?;
        }
        Ok(sample)
    }
}

impl Transform_Impl {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[allow(non_snake_case)]
impl IMFTransform_Impl for Transform_Impl {
    fn GetStreamLimits(&self, a: *mut u32, b: *mut u32, c: *mut u32, d: *mut u32) -> Result<()> {
        unsafe { (*a, *b, *c, *d) = (1, 1, 1, 1) };
        Ok(())
    }
    fn GetStreamCount(&self, inputs: *mut u32, outputs: *mut u32) -> Result<()> {
        unsafe { (*inputs, *outputs) = (1, 1) };
        Ok(())
    }
    fn GetStreamIDs(&self, _: u32, _: *mut u32, _: u32, _: *mut u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetInputStreamInfo(&self, stream: u32, info: *mut MFT_INPUT_STREAM_INFO) -> Result<()> {
        only(stream)?;
        unsafe { *info = Default::default() };
        Ok(())
    }
    fn GetOutputStreamInfo(&self, stream: u32) -> Result<MFT_OUTPUT_STREAM_INFO> {
        only(stream)?;
        let flags = MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_WHOLE_SAMPLES.0;
        Ok(MFT_OUTPUT_STREAM_INFO { dwFlags: flags as u32, ..Default::default() })
    }
    fn GetAttributes(&self) -> Result<IMFAttributes> {
        Ok(self.attributes.0.clone())
    }
    fn GetInputStreamAttributes(&self, _: u32) -> Result<IMFAttributes> {
        Err(E_NOTIMPL.into())
    }
    fn GetOutputStreamAttributes(&self, _: u32) -> Result<IMFAttributes> {
        Err(E_NOTIMPL.into())
    }
    fn DeleteInputStream(&self, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn AddInputStreams(&self, _: u32, _: *const u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetInputAvailableType(&self, stream: u32, index: u32) -> Result<IMFMediaType> {
        only(stream)?;
        let kind = self.kinds.get(index as usize).ok_or(MF_E_NO_MORE_TYPES)?;
        unsafe {
            let input = MFCreateMediaType()?;
            input.SetGUID(&MF_MT_MAJOR_TYPE, &self.major)?;
            input.SetGUID(&MF_MT_SUBTYPE, kind)?;
            Ok(input)
        }
    }
    fn GetOutputAvailableType(&self, stream: u32, index: u32) -> Result<IMFMediaType> {
        only(stream)?;
        if index > 0 {
            return Err(MF_E_NO_MORE_TYPES.into());
        }
        self.state().decoder.output()
    }
    fn SetInputType(&self, stream: u32, input: Ref<'_, IMFMediaType>, flags: u32) -> Result<()> {
        only(stream)?;
        let mut state = self.state();
        let Some(input) = input.as_ref() else {
            state.input = None;
            return Ok(());
        };
        unsafe {
            if input.GetMajorType()? != self.major || !self.kinds.contains(&input.GetGUID(&MF_MT_SUBTYPE)?) {
                return Err(MF_E_INVALIDMEDIATYPE.into());
            }
        }
        if flags & MFT_SET_TYPE_TEST_ONLY.0 as u32 == 0 {
            let input = copy(input)?;
            careful(|| state.decoder.start(&input))??;
            state.input = Some(Shared(input));
            state.output = None;
        }
        Ok(())
    }
    fn SetOutputType(&self, stream: u32, output: Ref<'_, IMFMediaType>, flags: u32) -> Result<()> {
        only(stream)?;
        let mut state = self.state();
        let Some(output) = output.as_ref() else {
            state.output = None;
            return Ok(());
        };
        let ours = state.decoder.output()?;
        unsafe {
            if output.GetGUID(&MF_MT_SUBTYPE)? != ours.GetGUID(&MF_MT_SUBTYPE)? {
                return Err(MF_E_INVALIDMEDIATYPE.into());
            }
        }
        if flags & MFT_SET_TYPE_TEST_ONLY.0 as u32 == 0 {
            state.output = Some(Shared(copy(output)?));
        }
        Ok(())
    }
    fn GetInputCurrentType(&self, stream: u32) -> Result<IMFMediaType> {
        only(stream)?;
        copy(&self.state().input.as_ref().ok_or(MF_E_TRANSFORM_TYPE_NOT_SET)?.0)
    }
    fn GetOutputCurrentType(&self, stream: u32) -> Result<IMFMediaType> {
        only(stream)?;
        copy(&self.state().output.as_ref().ok_or(MF_E_TRANSFORM_TYPE_NOT_SET)?.0)
    }
    fn GetInputStatus(&self, stream: u32) -> Result<u32> {
        only(stream)?;
        Ok(if self.state().waiting.is_none() { MFT_INPUT_STATUS_ACCEPT_DATA.0 as u32 } else { 0 })
    }
    fn GetOutputStatus(&self) -> Result<u32> {
        Err(E_NOTIMPL.into())
    }
    fn SetOutputBounds(&self, _: i64, _: i64) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn ProcessEvent(&self, _: u32, _: Ref<'_, IMFMediaEvent>) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn ProcessMessage(&self, message: MFT_MESSAGE_TYPE, _: usize) -> Result<()> {
        let mut state = self.state();
        match message {
            MFT_MESSAGE_COMMAND_FLUSH => {
                careful(|| state.decoder.restart())?;
                (state.waiting, state.finishing) = (None, false);
            }
            MFT_MESSAGE_COMMAND_DRAIN => {
                careful(|| state.decoder.finish())?;
                state.finishing = true;
            }
            _ => {}
        }
        Ok(())
    }
    fn ProcessInput(&self, stream: u32, input: Ref<'_, IMFSample>, _: u32) -> Result<()> {
        only(stream)?;
        let mut state = self.state();
        if state.input.is_none() || state.output.is_none() {
            return Err(MF_E_TRANSFORM_TYPE_NOT_SET.into());
        }
        if state.waiting.is_some() {
            return Err(MF_E_NOTACCEPTING.into());
        }
        if std::mem::take(&mut state.finishing) {
            careful(|| state.decoder.restart())?; // after the end something starts anew
        }
        let input = input.ok()?;
        let (time, length) = unsafe { (input.GetSampleTime().unwrap_or(0), input.GetSampleDuration().unwrap_or(0)) };
        with_data(input, |data| careful(|| state.decoder.feed(data, time, length)))??;
        state.waiting = careful(|| state.decoder.next())?;
        Ok(())
    }
    fn ProcessOutput(&self, _: u32, count: u32, out: *mut MFT_OUTPUT_DATA_BUFFER, status: *mut u32) -> Result<()> {
        if count == 0 || out.is_null() {
            return Err(E_INVALIDARG.into());
        }
        let mut state = self.state();
        let ready = match state.waiting.take() {
            Some(ready) => Some(ready),
            None => careful(|| state.decoder.next())?,
        };
        let ready = ready.ok_or(MF_E_TRANSFORM_NEED_MORE_INPUT)?;
        state.waiting = careful(|| state.decoder.next())?;
        let made = sample(&ready)?;
        unsafe {
            (*out).pSample = ManuallyDrop::new(Some(made));
            (*out).dwStatus = 0;
            if !status.is_null() {
                *status = 0;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Hevc,
    Ac3,
}

const PICTURES: &[GUID] = &[MFVideoFormat_HEVC, MFVideoFormat_HEVC_ES];
const SOUNDS: &[GUID] = &[MFAudioFormat_Dolby_AC3, MFAudioFormat_Dolby_DDPlus];

#[implement(IClassFactory)]
struct Factory(Kind);

#[allow(non_snake_case)]
impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<'_, IUnknown>,
        id: *const GUID,
        object: *mut *mut std::ffi::c_void,
    ) -> Result<()> {
        if outer.is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let decoder: Box<dyn Decode> = match self.0 {
            Kind::Hevc => Box::new(Hevc::default()),
            Kind::Ac3 => Box::new(Ac3::default()),
        };
        let (kinds, major) = match self.0 {
            Kind::Hevc => (PICTURES, MFMediaType_Video),
            Kind::Ac3 => (SOUNDS, MFMediaType_Audio),
        };
        let mut attributes = None;
        unsafe { MFCreateAttributes(&mut attributes, 1)? };
        let state = State { decoder, input: None, output: None, waiting: None, finishing: false };
        let transform: IMFTransform =
            Transform { state: Mutex::new(state), kinds, major, attributes: Shared(attributes.unwrap()) }.into();
        unsafe { transform.query(id, object).ok() }
    }
    fn LockServer(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
}

/// Is there a decoder on this PC already?
fn known(major: GUID, kind: GUID) -> bool {
    let what = MFT_REGISTER_TYPE_INFO { guidMajorType: major, guidSubtype: kind };
    let (mut found, mut count) = (std::ptr::null_mut(), 0);
    unsafe {
        let _ = MFTEnumEx(MFT_CATEGORY_VIDEO_DECODER, MFT_ENUM_FLAG_ALL, Some(&what), None, &mut found, &mut count);
        for i in 0..count as usize {
            drop((*found.add(i)).take());
        }
        windows::Win32::System::Com::CoTaskMemFree(Some(found as _));
    }
    count > 0
}

/// Offers the decoders to the media engine of this program.
pub fn register() -> Result<()> {
    let offer = |kind: Kind, major: GUID, category: &GUID, name: PCWSTR, inputs: &[GUID], outputs: &[GUID]| {
        let list = |kinds: &[GUID]| -> Vec<MFT_REGISTER_TYPE_INFO> {
            kinds.iter().map(|k| MFT_REGISTER_TYPE_INFO { guidMajorType: major, guidSubtype: *k }).collect()
        };
        let (inputs, outputs) = (list(inputs), list(outputs));
        let factory: IClassFactory = Factory(kind).into();
        let flags = MFT_ENUM_FLAG_SYNCMFT.0 as u32;
        unsafe { MFTRegisterLocal(&factory, category, name, flags, Some(&inputs), Some(&outputs)) }
    };
    // the graphics card is better at it, where Windows has the add-on
    if !known(MFMediaType_Video, MFVideoFormat_HEVC) {
        let outputs = [MFVideoFormat_NV12, MFVideoFormat_P010];
        offer(Kind::Hevc, MFMediaType_Video, &MFT_CATEGORY_VIDEO_DECODER, w!("HEVC in Rust"), PICTURES, &outputs)?;
    }
    let outputs = [MFAudioFormat_Float];
    offer(Kind::Ac3, MFMediaType_Audio, &MFT_CATEGORY_AUDIO_DECODER, w!("AC-3 in Rust"), SOUNDS, &outputs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_and_start_codes() {
        let piece = [&[0x26, 0x01][..], &[7; 300]].concat();
        let long = [&(piece.len() as u32).to_be_bytes()[..], &piece].concat();
        assert!(long.starts_with(&[0, 0, 1]) && has_lengths(&long));
        assert!(has_lengths(&[&long[..], &[0, 0, 0, 2, 0x26, 1]].concat()));
        let coded = [&[0, 0, 1][..], &piece].concat();
        assert!(!has_lengths(&coded));
        assert_eq!((units(&long).len(), units(&coded).len()), (1, 1));
    }
}
