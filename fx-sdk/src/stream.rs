//! Opt-in DAWFX002. One request at a time, one effect instance per stream.
//! The host flushes latency and tail with zeros, then closes its input.
use super::{invalid, read_frames, write_frames, FRAME, HEADER, MAX_FRAMES, SAMPLE_RATE};
use std::io::{self, Read, Result, Write};

const MAGIC: &[u8; 8] = b"DAWFX002";
pub const MAX_BLOCK: usize = 8192;

/// Report processing latency separately from intentional echoes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    pub latency: u32,
    pub tail: u32,
}

impl Timing {
    fn checked(self) -> Result<Self> {
        if self.latency > SAMPLE_RATE || self.tail > MAX_FRAMES as u32 {
            return Err(invalid(
                "FX latency exceeds 44100 or tail exceeds 441000 frames",
            ));
        }
        Ok(self)
    }
}

pub fn validate_block(n: usize) -> Result<()> {
    if !(1..=MAX_BLOCK).contains(&n) {
        return Err(invalid("FX block must contain 1..8192 frames"));
    }
    Ok(())
}

fn send(output: &mut impl Write, a: u32, b: u32) -> Result<()> {
    output.write_all(MAGIC)?;
    output.write_all(&a.to_le_bytes())?;
    output.write_all(&b.to_le_bytes())?;
    output.flush()
}

fn receive(input: &mut impl Read) -> Result<(u32, u32)> {
    let mut h = [0; HEADER];
    input.read_exact(&mut h)?;
    if &h[..8] != MAGIC {
        return Err(invalid("unknown FX protocol: expected DAWFX002"));
    }
    Ok((
        u32::from_le_bytes(h[8..12].try_into().unwrap()),
        u32::from_le_bytes(h[12..].try_into().unwrap()),
    ))
}

/// Bound the existing DAWFX001 decoder to one packet instead of the full pipe.
fn packet(input: &mut impl Read, limit: usize, exact: bool) -> Result<Option<Vec<[f32; 2]>>> {
    let mut h = [0; HEADER];
    if input.read(&mut h[..1])? == 0 {
        return Ok(None);
    }
    input.read_exact(&mut h[1..])?;
    let n = u32::from_le_bytes(h[12..].try_into().unwrap()) as usize;
    if n == 0 || n > limit || (exact && n != limit) {
        return Err(invalid("worker changed frame count"));
    }
    read_frames(h.as_slice().chain(input.take((n * FRAME) as u64))).map(Some)
}

/// Run a stateful worker. The closure retains its state across all blocks.
pub fn run(timing: Timing, mut effect: impl FnMut(&mut [[f32; 2]]) -> Result<()>) -> Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let (rate, block) = receive(&mut input)?;
    if rate != SAMPLE_RATE {
        return Err(invalid("FX expects 44100 Hz"));
    }
    validate_block(block as usize)?;
    timing.checked()?;
    send(&mut output, timing.latency, timing.tail)?;
    while let Some(mut frames) = packet(&mut input, block as usize, false)? {
        effect(&mut frames)?;
        write_frames(&mut output, frames.into_iter())?;
    }
    Ok(())
}

/// Host side. Pass owned pipes so dropping the writer signals end of stream.
pub fn render(
    mut input: impl Read,
    mut output: impl Write,
    mut frames: Vec<[f64; 2]>,
    block: usize,
    mut progress: impl FnMut() -> Result<()>,
) -> Result<(Vec<[f64; 2]>, Timing)> {
    validate_block(block)?;
    send(&mut output, SAMPLE_RATE, block as u32)?;
    let (latency, tail) = receive(&mut input)?;
    let timing = Timing { latency, tail }.checked()?;
    progress()?;
    frames.resize(frames.len() + latency as usize + tail as usize, [0.; 2]);
    for chunk in frames.chunks_mut(block) {
        write_frames(&mut output, chunk.iter().map(|f| f.map(|x| x as f32)))?;
        let reply =
            packet(&mut input, chunk.len(), true)?.ok_or_else(|| invalid("missing FX block"))?;
        for (dst, src) in chunk.iter_mut().zip(reply) {
            *dst = src.map(f64::from);
        }
        progress()?;
    }
    drop(output);
    if input.read(&mut [0])? != 0 {
        return Err(invalid("trailing FX data"));
    }
    frames.drain(..latency as usize);
    Ok((frames, timing))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timing_and_packet_bounds() -> Result<()> {
        Timing {
            latency: 44100,
            tail: 441000,
        }
        .checked()?;
        assert!(Timing {
            latency: 44101,
            tail: 0
        }
        .checked()
        .is_err());
        assert!(Timing {
            latency: 0,
            tail: 441001
        }
        .checked()
        .is_err());
        validate_block(1)?;
        validate_block(MAX_BLOCK)?;
        assert!(validate_block(0).is_err());
        assert!(validate_block(MAX_BLOCK + 1).is_err());
        let mut data = Vec::new();
        write_frames(&mut data, [[1., -1.]].into_iter())?;
        let mut short = &data[..data.len() - 1];
        assert!(packet(&mut short, 1, true).is_err());
        let mut oversized = data.as_slice();
        assert!(packet(&mut oversized, 0, false).is_err());
        let mut bad_version = data.as_slice();
        assert!(receive(&mut bad_version).is_err());
        Ok(())
    }
}
