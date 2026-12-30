// SPDX-License-Identifier: MIT OR Apache-2.0
//! FLAC, written from the format's specification (IETF RFC 9639): a decoder for every
//! subframe type and an encoder using fixed predictors, partitioned Rice coding and stereo
//! decorrelation.

use crate::pcm::Dither;
use crate::{AudioData, AudioInfo, FileFormat, MediaError, SampleFormat, check_size};

fn crc8(data: &[u8]) -> u8 {
    data.iter().fold(0u8, |mut crc, &b| {
        crc ^= b;
        for _ in 0..8 {
            crc = (crc << 1) ^ if crc & 0x80 != 0 { 0x07 } else { 0 };
        }
        crc
    })
}

fn crc16(data: &[u8]) -> u16 {
    data.iter().fold(0u16, |mut crc, &b| {
        crc ^= u16::from(b) << 8;
        for _ in 0..8 {
            crc = (crc << 1) ^ if crc & 0x8000 != 0 { 0x8005 } else { 0 };
        }
        crc
    })
}

struct Bits<'a> {
    data: &'a [u8],
    /// Position in bits.
    at: usize,
}

fn ended() -> MediaError {
    MediaError::format("the FLAC stream ends too soon")
}

fn corrupt(what: &str) -> MediaError {
    MediaError::format(format!("FLAC: {what}"))
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    fn remaining(&self) -> usize {
        (self.data.len() * 8).saturating_sub(self.at)
    }

    fn bit(&mut self) -> Result<u32, MediaError> {
        let byte = self.data.get(self.at / 8).ok_or_else(ended)?;
        let bit = (byte >> (7 - (self.at % 8))) & 1;
        self.at += 1;
        Ok(u32::from(bit))
    }

    /// Up to 64 bits, most significant first.
    fn read(&mut self, n: u32) -> Result<u64, MediaError> {
        if n as usize > self.remaining() || n > 64 {
            return Err(ended());
        }
        let mut value = 0u64;
        let mut left = n;
        while left > 0 {
            let byte = u64::from(self.data.get(self.at / 8).copied().ok_or_else(ended)?);
            let free = 8 - (self.at % 8) as u32;
            let take = free.min(left);
            let part = (byte >> (free - take)) & ((1 << take) - 1);
            value = (value << take) | part;
            self.at += take as usize;
            left -= take;
        }
        Ok(value)
    }

    fn signed(&mut self, n: u32) -> Result<i64, MediaError> {
        if n == 0 {
            return Ok(0);
        }
        let v = self.read(n)?;
        Ok(((v << (64 - n)) as i64) >> (64 - n))
    }

    /// The number of zero bits before the next one bit.
    fn unary(&mut self) -> Result<u32, MediaError> {
        let mut zeros = 0u32;
        loop {
            let byte = *self.data.get(self.at / 8).ok_or_else(ended)?;
            let shifted = byte << (self.at % 8);
            if shifted == 0 {
                let skipped = 8 - (self.at % 8);
                zeros = zeros.saturating_add(skipped as u32);
                self.at += skipped;
            } else {
                let lead = shifted.leading_zeros();
                self.at += lead as usize + 1;
                return Ok(zeros.saturating_add(lead));
            }
        }
    }

    fn align(&mut self) {
        self.at = self.at.div_ceil(8) * 8;
    }

    fn byte_position(&self) -> usize {
        self.at / 8
    }
}

struct StreamInfo {
    max_block: usize,
    rate: u32,
    channels: usize,
    bits: u32,
    total: u64,
}

fn residual(
    bits: &mut Bits,
    block: usize,
    order: usize,
    out: &mut Vec<i64>,
) -> Result<(), MediaError> {
    let method = bits.read(2)?;
    let (param_bits, escape) = match method {
        0 => (4, 15),
        1 => (5, 31),
        _ => return Err(corrupt("unknown residual coding")),
    };
    let partition_order = bits.read(4)?;
    let partitions = 1usize << partition_order;
    let size = block >> partition_order;
    if size << partition_order != block || size < order {
        return Err(corrupt("bad partition order"));
    }
    for partition in 0..partitions {
        let count = if partition == 0 { size - order } else { size };
        let param = bits.read(param_bits)? as u32;
        if param == escape {
            let width = bits.read(5)? as u32;
            for _ in 0..count {
                out.push(bits.signed(width)?);
            }
        } else {
            for _ in 0..count {
                let quotient = u64::from(bits.unary()?);
                let low = bits.read(param)?;
                if quotient > (u64::from(u32::MAX) >> param) {
                    return Err(corrupt("a residual out of range"));
                }
                let folded = (quotient << param) | low;
                out.push((folded >> 1) as i64 ^ -((folded & 1) as i64));
            }
        }
    }
    Ok(())
}

fn subframe(bits: &mut Bits, block: usize, depth: u32) -> Result<Vec<i64>, MediaError> {
    if bits.bit()? != 0 {
        return Err(corrupt("subframe padding"));
    }
    let kind = bits.read(6)? as usize;
    let wasted = if bits.bit()? == 1 {
        bits.unary()?.saturating_add(1)
    } else {
        0
    };
    if wasted >= depth {
        return Err(corrupt("too many wasted bits"));
    }
    let depth = depth - wasted;
    let limit = 1i64 << (depth - 1);
    let mut out = Vec::with_capacity(block);
    match kind {
        0 => {
            let value = bits.signed(depth)?;
            out.resize(block, value);
        }
        1 => {
            for _ in 0..block {
                out.push(bits.signed(depth)?);
            }
        }
        8..=12 | 32..=63 => {
            let order = if kind < 32 { kind - 8 } else { kind - 31 };
            if order > block {
                return Err(corrupt("predictor order above the block size"));
            }
            for _ in 0..order {
                out.push(bits.signed(depth)?);
            }
            let (coefficients, shift) = if kind < 32 {
                let fixed: &[i64] = match order {
                    0 => &[],
                    1 => &[1],
                    2 => &[2, -1],
                    3 => &[3, -3, 1],
                    _ => &[4, -6, 4, -1],
                };
                (fixed.to_vec(), 0)
            } else {
                let precision = bits.read(4)? as u32 + 1;
                if precision == 16 {
                    return Err(corrupt("invalid coefficient precision"));
                }
                let shift = bits.signed(5)?;
                if shift < 0 {
                    return Err(corrupt("negative prediction shift"));
                }
                let mut list = Vec::with_capacity(order);
                for _ in 0..order {
                    list.push(bits.signed(precision)?);
                }
                (list, shift)
            };
            residual(bits, block, order, &mut out)?;
            for i in order..block {
                let mut sum = 0i64;
                for (j, &c) in coefficients.iter().enumerate() {
                    let past = out.get(i - 1 - j).copied().unwrap_or(0);
                    sum = sum.wrapping_add(c.wrapping_mul(past));
                }
                let Some(slot) = out.get_mut(i) else {
                    return Err(corrupt("missing residual"));
                };
                let value = slot.wrapping_add(sum >> shift);
                if value < -limit || value >= limit {
                    return Err(corrupt("a sample out of range"));
                }
                *slot = value;
            }
        }
        _ => return Err(corrupt("reserved subframe type")),
    }
    if wasted > 0 {
        for v in &mut out {
            *v <<= wasted;
        }
    }
    Ok(out)
}

/// Read the next frame and append it to `out`.
fn frame(data: &[u8], info: &StreamInfo, out: &mut [Vec<f32>]) -> Result<usize, MediaError> {
    let mut bits = Bits::new(data);
    if bits.read(15)? != 0x7FFC {
        return Err(corrupt("lost frame synchronisation"));
    }
    let _variable = bits.bit()?;
    let block_code = bits.read(4)?;
    let rate_code = bits.read(4)?;
    let assignment = bits.read(4)? as usize;
    let size_code = bits.read(3)?;
    let _reserved = bits.bit()?;
    // The frame or sample number, coded like UTF-8; only its length matters here.
    let first = bits.read(8)? as u8;
    let extra = first.leading_ones();
    if extra == 1 || extra > 7 {
        return Err(corrupt("bad frame number"));
    }
    for _ in 1..extra {
        bits.read(8)?;
    }
    let block = match block_code {
        0 => return Err(corrupt("reserved block size")),
        1 => 192,
        2..=5 => 576 << (block_code - 2),
        6 => bits.read(8)? as usize + 1,
        7 => bits.read(16)? as usize + 1,
        _ => 256 << (block_code - 8),
    };
    match rate_code {
        12 => {
            bits.read(8)?;
        }
        13 | 14 => {
            bits.read(16)?;
        }
        15 => return Err(corrupt("invalid sample rate")),
        _ => {}
    }
    let header_end = bits.byte_position();
    let header = data.get(..header_end).ok_or_else(ended)?;
    if u64::from(crc8(header)) != bits.read(8)? {
        return Err(corrupt("frame header checksum"));
    }
    let depth = match size_code {
        0 => info.bits,
        1 => 8,
        2 => 12,
        4 => 16,
        5 => 20,
        6 => 24,
        7 => 32,
        _ => return Err(corrupt("reserved sample size")),
    };
    let channels = match assignment {
        0..=7 => assignment + 1,
        8..=10 => 2,
        _ => return Err(corrupt("reserved channel assignment")),
    };
    if channels != info.channels || depth != info.bits {
        return Err(corrupt("a frame that disagrees with the stream"));
    }
    if block > info.max_block.max(16) {
        return Err(corrupt("a block larger than the stream allows"));
    }
    let mut decoded = Vec::with_capacity(channels);
    for channel in 0..channels {
        // The difference channel needs one extra bit.
        let side = matches!((assignment, channel), (8, 1) | (9, 0) | (10, 1));
        decoded.push(subframe(&mut bits, block, depth + u32::from(side))?);
    }
    bits.align();
    let end = bits.byte_position();
    let body = data.get(..end).ok_or_else(ended)?;
    if u64::from(crc16(body)) != bits.read(16)? {
        return Err(corrupt("frame checksum"));
    }

    if assignment >= 8 {
        let (a, b) = decoded.split_at_mut(1);
        if let (Some(a), Some(b)) = (a.first_mut(), b.first_mut()) {
            for (x, y) in a.iter_mut().zip(b.iter_mut()) {
                match assignment {
                    8 => *y = x.wrapping_sub(*y),
                    9 => *x = x.wrapping_add(*y),
                    _ => {
                        let side = *y;
                        let mid = (*x << 1) | (side & 1);
                        *x = (mid + side) >> 1;
                        *y = (mid - side) >> 1;
                    }
                }
            }
        }
    }
    check_size(
        channels,
        out.first().map_or(0, Vec::len) as u64 + block as u64,
    )?;
    let scale = 1.0 / (1u64 << (depth - 1)) as f64;
    for (channel, samples) in out.iter_mut().zip(&decoded) {
        channel.extend(samples.iter().map(|&v| (v as f64 * scale) as f32));
    }
    Ok(end + 2)
}

pub fn decode(data: &[u8]) -> Result<(AudioData, AudioInfo), MediaError> {
    let mut at = 0;
    // Skip an ID3v2 tag some programs put in front.
    if let Some(header) = data.get(..10)
        && header.starts_with(b"ID3")
    {
        let size = header
            .get(6..)
            .unwrap_or(&[])
            .iter()
            .fold(0usize, |n, &b| (n << 7) | usize::from(b & 0x7F));
        at = size + 10;
    }
    if data.get(at..at + 4) != Some(b"fLaC") {
        return Err(corrupt("no fLaC marker"));
    }
    at += 4;
    let mut info = None;
    loop {
        let header = data.get(at..at + 4).ok_or_else(ended)?;
        let [flags, a, b, c] = [header[0], header[1], header[2], header[3]];
        let size = usize::from(a) << 16 | usize::from(b) << 8 | usize::from(c);
        at += 4;
        let body = data.get(at..at + size).ok_or_else(ended)?;
        at += size;
        if flags & 0x7F == 0 {
            let mut bits = Bits::new(body);
            let _min_block = bits.read(16)?;
            let max_block = bits.read(16)? as usize;
            let _min_frame = bits.read(24)?;
            let _max_frame = bits.read(24)?;
            let rate = bits.read(20)? as u32;
            let channels = bits.read(3)? as usize + 1;
            let depth = bits.read(5)? as u32 + 1;
            let total = bits.read(36)?;
            if rate == 0 || !(4..=32).contains(&depth) || max_block < 16 {
                return Err(corrupt("impossible stream parameters"));
            }
            info = Some(StreamInfo {
                max_block,
                rate,
                channels,
                bits: depth,
                total,
            });
        }
        if flags & 0x80 != 0 {
            break;
        }
    }
    let info = info.ok_or_else(|| corrupt("no stream information"))?;
    check_size(info.channels, info.total)?;
    let mut channels: Vec<Vec<f32>> = (0..info.channels).map(|_| Vec::new()).collect();
    let mut truncated = false;
    while let Some(rest) = data.get(at..).filter(|r| r.len() > 2) {
        if info.total > 0 && channels.first().map_or(0, Vec::len) as u64 >= info.total {
            break;
        }
        match frame(rest, &info, &mut channels) {
            Ok(used) => at += used,
            // A tag after the last frame is common; anything else is damage.
            Err(_) if rest.starts_with(b"TAG") => break,
            Err(e) => return Err(e),
        }
    }
    if info.total > 0 && (channels.first().map_or(0, Vec::len) as u64) < info.total {
        truncated = true;
    }
    Ok((
        AudioData {
            sample_rate: info.rate,
            channels,
        },
        AudioInfo {
            format: FileFormat::Flac,
            bits: info.bits as u16,
            float: false,
            truncated,
        },
    ))
}

#[derive(Default)]
struct Writer {
    out: Vec<u8>,
    pending: u64,
    count: u32,
}

impl Writer {
    fn put(&mut self, value: u64, n: u32) {
        let mut left = n.min(64);
        while left > 0 {
            let take = left.min(8 - self.count);
            let part = (value >> (left - take)) & ((1 << take) - 1);
            self.pending = (self.pending << take) | part;
            self.count += take;
            left -= take;
            if self.count == 8 {
                self.out.push(self.pending as u8);
                self.pending = 0;
                self.count = 0;
            }
        }
    }

    fn signed(&mut self, value: i64, n: u32) {
        self.put(value as u64 & (u64::MAX >> (64 - n.clamp(1, 64))), n);
    }

    fn unary(&mut self, zeros: u64) {
        let mut left = zeros;
        while left > 32 {
            self.put(0, 32);
            left -= 32;
        }
        self.put(1, left as u32 + 1);
    }

    fn align(&mut self) {
        if self.count > 0 {
            self.put(0, 8 - self.count);
        }
    }
}

fn fold(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

fn fixed_residual(samples: &[i64], order: usize) -> Vec<i64> {
    (order..samples.len())
        .map(|i| {
            let s = |k: usize| samples.get(i - k).copied().unwrap_or(0);
            match order {
                0 => s(0),
                1 => s(0) - s(1),
                2 => s(0) - 2 * s(1) + s(2),
                3 => s(0) - 3 * s(1) + 3 * s(2) - s(3),
                _ => s(0) - 4 * s(1) + 6 * s(2) - 4 * s(3) + s(4),
            }
        })
        .collect()
}

/// Bits of a partition with its best Rice parameter.
fn rice_cost(part: &[i64]) -> (u32, u64) {
    let sum: u64 = part.iter().map(|&v| fold(v)).sum();
    let mean = sum / (part.len().max(1) as u64);
    let guess = 64 - mean.leading_zeros();
    (guess.saturating_sub(2)..=(guess + 1).min(30))
        .map(|k| {
            let bits: u64 = part
                .iter()
                .map(|&v| (fold(v) >> k) + 1 + u64::from(k))
                .sum();
            (k, bits)
        })
        .min_by_key(|&(_, bits)| bits)
        .unwrap_or((0, u64::MAX))
}

struct Plan {
    order: usize,
    partition_order: u32,
    params: Vec<u32>,
    bits: u64,
}

enum Coding {
    Constant,
    Verbatim,
    Fixed(Plan, Vec<i64>),
}

/// Choose how to code one channel of a block, and how many bits it takes.
fn choose(samples: &[i64], depth: u32) -> (Coding, u64) {
    if samples.windows(2).all(|w| w[0] == w[1]) {
        return (Coding::Constant, 8 + u64::from(depth));
    }
    let verbatim = 8 + u64::from(depth) * samples.len() as u64;
    let block = samples.len();
    let mut best: Option<(Plan, Vec<i64>)> = None;
    for order in 0..=4usize.min(block) {
        let residual = fixed_residual(samples, order);
        if residual.iter().any(|&v| fold(v) > u64::from(u32::MAX)) {
            continue;
        }
        for partition_order in 0..=6u32 {
            let size = block >> partition_order;
            if size << partition_order != block || size <= order {
                break;
            }
            let mut bits = 8 + u64::from(depth) * order as u64 + 6;
            let mut params = Vec::new();
            let mut at = 0;
            for partition in 0..1usize << partition_order {
                let count = if partition == 0 { size - order } else { size };
                let (k, cost) = rice_cost(residual.get(at..at + count).unwrap_or(&[]));
                at += count;
                params.push(k);
                bits += cost + 5;
            }
            if best.as_ref().is_none_or(|(p, _)| bits < p.bits) {
                best = Some((
                    Plan {
                        order,
                        partition_order,
                        params,
                        bits,
                    },
                    residual.clone(),
                ));
            }
        }
    }
    match best {
        Some((plan, residual)) if plan.bits < verbatim => {
            let bits = plan.bits;
            (Coding::Fixed(plan, residual), bits)
        }
        _ => (Coding::Verbatim, verbatim),
    }
}

fn write_subframe(w: &mut Writer, samples: &[i64], depth: u32, coding: &Coding) {
    match coding {
        Coding::Constant => {
            w.put(0, 8);
            w.signed(samples.first().copied().unwrap_or(0), depth);
        }
        Coding::Verbatim => {
            w.put(0b0000_0010, 8);
            for &s in samples {
                w.signed(s, depth);
            }
        }
        Coding::Fixed(plan, residual) => {
            w.put(0, 1);
            w.put(8 + plan.order as u64, 6);
            w.put(0, 1);
            for &s in samples.iter().take(plan.order) {
                w.signed(s, depth);
            }
            // Five-bit parameters cover every value chosen above.
            w.put(1, 2);
            w.put(u64::from(plan.partition_order), 4);
            let size = samples.len() >> plan.partition_order;
            let mut at = 0;
            for (partition, &k) in plan.params.iter().enumerate() {
                let count = if partition == 0 {
                    size - plan.order
                } else {
                    size
                };
                w.put(u64::from(k), 5);
                for &v in residual.iter().skip(at).take(count) {
                    let folded = fold(v);
                    w.unary(folded >> k);
                    w.put(folded, k);
                }
                at += count;
            }
        }
    }
}

const BLOCK: usize = 4096;

pub fn encode(audio: &AudioData, sample: SampleFormat) -> Result<Vec<u8>, MediaError> {
    let depth: u32 = match sample {
        SampleFormat::Int16 => 16,
        SampleFormat::Int24 => 24,
        _ => {
            return Err(MediaError::unsupported(
                "FLAC holds 16 or 24-bit integers here",
            ));
        }
    };
    let channels = audio.channels.len();
    if channels > 8 {
        return Err(MediaError::unsupported("FLAC holds at most 8 channels"));
    }
    if audio.sample_rate >= 1 << 20 {
        return Err(MediaError::unsupported("a sample rate FLAC cannot store"));
    }
    let frames = audio.frames();
    let mut dither = Dither::default();
    let mut pcm: Vec<Vec<i64>> = vec![Vec::with_capacity(frames); channels];
    for i in 0..frames {
        for (to, from) in pcm.iter_mut().zip(&audio.channels) {
            to.push(i64::from(
                dither.quantise(from.get(i).copied().unwrap_or(0.0), depth as u16),
            ));
        }
    }

    let mut w = Writer::default();
    w.out.extend_from_slice(b"fLaC");
    w.put(0x80, 8);
    w.put(34, 24);
    w.put(BLOCK as u64, 16);
    w.put(BLOCK as u64, 16);
    w.put(0, 24);
    w.put(0, 24);
    w.put(u64::from(audio.sample_rate), 20);
    w.put(channels as u64 - 1, 3);
    w.put(u64::from(depth) - 1, 5);
    w.put(frames as u64, 36);
    // No MD5 signature: zero means "not computed".
    w.put(0, 64);
    w.put(0, 64);

    let mut at = 0;
    let mut number = 0u32;
    while at < frames {
        let block = BLOCK.min(frames - at);
        let parts: Vec<&[i64]> = pcm
            .iter()
            .map(|c| c.get(at..at + block).unwrap_or(&[]))
            .collect();
        let mut chosen: Vec<(Vec<i64>, u32, Coding)> = Vec::with_capacity(channels);
        let mut assignment = channels as u64 - 1;
        if let [left, right] = parts.as_slice() {
            let side: Vec<i64> = left.iter().zip(right.iter()).map(|(l, r)| l - r).collect();
            let mid: Vec<i64> = left
                .iter()
                .zip(right.iter())
                .map(|(l, r)| (l + r) >> 1)
                .collect();
            let (cl, bl) = choose(left, depth);
            let (cr, br) = choose(right, depth);
            let (cs, bs) = choose(&side, depth + 1);
            let (cm, bm) = choose(&mid, depth);
            let options = [(1, bl + br), (8, bl + bs), (9, bs + br), (10, bm + bs)];
            assignment = options.iter().min_by_key(|o| o.1).map_or(1, |o| o.0);
            let side_part = (side, depth + 1, cs);
            chosen = match assignment {
                8 => vec![(left.to_vec(), depth, cl), side_part],
                9 => vec![side_part, (right.to_vec(), depth, cr)],
                10 => vec![(mid, depth, cm), side_part],
                _ => vec![(left.to_vec(), depth, cl), (right.to_vec(), depth, cr)],
            };
        } else {
            for part in &parts {
                let (coding, _) = choose(part, depth);
                chosen.push((part.to_vec(), depth, coding));
            }
        }

        let start = w.out.len();
        w.put(0x7FFC, 15);
        w.put(0, 1);
        w.put(7, 4);
        w.put(0, 4);
        w.put(assignment, 4);
        w.put(if depth == 16 { 4 } else { 6 }, 3);
        w.put(0, 1);
        put_number(&mut w, number);
        w.put(block as u64 - 1, 16);
        let header = crc8(w.out.get(start..).unwrap_or(&[]));
        w.put(u64::from(header), 8);
        for (samples, bits, coding) in &chosen {
            write_subframe(&mut w, samples, *bits, coding);
        }
        w.align();
        let footer = crc16(w.out.get(start..).unwrap_or(&[]));
        w.put(u64::from(footer), 16);
        at += block;
        number += 1;
    }
    Ok(w.out)
}

/// The frame number, coded the way UTF-8 codes a character.
fn put_number(w: &mut Writer, n: u32) {
    if n < 0x80 {
        w.put(u64::from(n), 8);
        return;
    }
    let mut continuation = 1u32;
    while continuation < 5 && n >> (6 * continuation + 6 - continuation) != 0 {
        continuation += 1;
    }
    let prefix = (0xFFu32 << (7 - continuation)) & 0xFF;
    w.put(u64::from(prefix | (n >> (6 * continuation))), 8);
    for i in (0..continuation).rev() {
        w.put(u64::from(0x80 | ((n >> (6 * i)) & 0x3F)), 8);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn music(frames: usize, channels: usize) -> AudioData {
        let mut seed = 7u32;
        let channels = (0..channels)
            .map(|c| {
                (0..frames)
                    .map(|i| {
                        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                        let noise = (seed >> 16) as f32 / 65_536.0 - 0.5;
                        let tone = (i as f32 * 0.03 * (c + 1) as f32).sin() * 0.6;
                        // Loud noise, a quiet stretch and digital silence.
                        match i * 4 / frames {
                            0 => tone + noise * 0.3,
                            1 => tone,
                            2 => noise * 1.9,
                            _ => 0.0,
                        }
                    })
                    .collect()
            })
            .collect();
        AudioData {
            sample_rate: 44_100,
            channels,
        }
    }

    #[test]
    fn what_is_encoded_decodes_bit_for_bit() {
        for channels in [1, 2, 3] {
            for sample in [SampleFormat::Int16, SampleFormat::Int24] {
                let audio = music(20_000, channels);
                let bytes = encode(&audio, sample).unwrap();
                let (out, info) = decode(&bytes).unwrap();
                assert_eq!(info.bits, sample.bits());
                assert!(!info.truncated);
                assert_eq!(out.channels.len(), channels);
                let mut dither = Dither::default();
                let scale = (1u32 << (sample.bits() - 1)) as f32;
                for i in 0..audio.frames() {
                    for c in 0..channels {
                        let want = dither.quantise(audio.channels[c][i], sample.bits());
                        assert_eq!(out.channels[c][i], want as f32 / scale);
                    }
                }
            }
        }
    }

    #[test]
    fn a_long_stream_numbers_its_frames() {
        let audio = AudioData {
            sample_rate: 48_000,
            channels: vec![vec![0.25; BLOCK * 200]],
        };
        let bytes = encode(&audio, SampleFormat::Int16).unwrap();
        let (out, _) = decode(&bytes).unwrap();
        assert_eq!(out.frames(), BLOCK * 200);
    }

    #[test]
    fn damage_is_reported_and_never_panics() {
        let good = encode(&music(10_000, 2), SampleFormat::Int16).unwrap();
        for cut in (0..good.len()).step_by(97) {
            let _ = decode(&good[..cut]);
        }
        let mut seed = 1u64;
        for _ in 0..2_000 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let mut bad = good.clone();
            let at = (seed as usize) % bad.len();
            bad[at] ^= 1 << (seed % 8);
            // Flips in audio frames are caught by the checksums.
            if at >= 42 {
                assert!(decode(&bad).is_err(), "undetected flip at {at}");
            } else {
                let _ = decode(&bad);
            }
        }
    }
}
