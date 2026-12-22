//! Compare one dry note with a named instrument, then try one cutoff change.
use crate::{
    audio::{frame_at, StereoBuffer},
    instrument::render,
    sound::spectrum,
    Error, FrameLength, Result, SampleRate,
};
use std::{
    fs,
    io::{self, Write},
    path::Path,
};
use toml::Value;

const RATE: usize = 44100;
const WINDOW: usize = 1024;
const BANDS: [usize; 4] = [0, 500, 2000, 8000];
const FLOOR: f64 = 1e-10;

struct Region {
    name: &'static str,
    start: usize,
    end: usize,
}

type Bands = std::result::Result<[f64; 3], &'static str>;

impl Region {
    // Average both channels' powers, not their waveforms. A synthesizer's known
    // end is followed by silence. A missing part of a recording is unknown.
    fn measure(&self, note: &StereoBuffer, reference: bool) -> Bands {
        if self.end - self.start < WINDOW {
            return Err("too_short");
        }
        if reference && note.frames().len() < self.end {
            return Err("reference_truncated");
        }
        let mut power = [0.; 3];
        // Spread the windows evenly over the interval, including its last sample.
        let span = self.end - self.start - WINDOW;
        let steps = (span + WINDOW - 1) / WINDOW;
        for i in 0..=steps {
            let start = self.start + i * span / steps.max(1);
            for ch in 0..2 {
                let samples =
                    std::array::from_fn(|j| note.frames().get(start + j).map_or(0., |f| f[ch]));
                for (k, magnitude) in spectrum(&samples).into_iter().enumerate() {
                    let hz = k * RATE / WINDOW;
                    if let Some(band) = BANDS[1..].iter().position(|&upper| hz < upper) {
                        let sides = if k == 0 { 1. } else { 2. };
                        power[band] += sides * magnitude.powi(2);
                    }
                }
            }
        }
        // Parseval normalization including the symmetric Hann window energy.
        let norm = 2. * (steps + 1) as f64 * WINDOW as f64 * (WINDOW - 1) as f64 * 3. / 8.;
        if power.iter().sum::<f64>() <= FLOOR * norm {
            return Err(if reference {
                "reference_silent"
            } else {
                "candidate_silent"
            });
        }
        Ok(power.map(|p| 10. * (p / norm).max(FLOOR).log10()))
    }
}

fn compare(regions: &[Region], reference: &[Bands], note: &StereoBuffer) -> (Option<f64>, String) {
    let mut total = Some(0.);
    let mut rows = Vec::new();
    for (region, &target) in regions.iter().zip(reference) {
        let header = format!(
            r#""name":"{}","start_frame":{},"end_frame_exclusive":{}"#,
            region.name, region.start, region.end
        );
        match target.and_then(|a| region.measure(note, false).map(|b| (a, b))) {
            Ok((a, b)) => {
                for (i, band) in BANDS.windows(2).enumerate() {
                    let delta = b[i] - a[i];
                    total = total.map(|sum| sum + delta.abs());
                    rows.push(format!(
                        r#"{{{header},"status":"ok","band_hz":[{},{}],"energy_delta_db":{delta}}}"#,
                        band[0], band[1]
                    ));
                }
            }
            Err(reason) => {
                total = None;
                rows.push(format!(
                    r#"{{{header},"status":"unavailable","reason":"{reason}"}}"#
                ));
            }
        }
    }
    let score = total.map(|sum| sum / rows.len() as f64);
    let value = score.map_or_else(|| "null".into(), |v| v.to_string());
    (
        score,
        format!(
            r#"{{"mean_absolute_db":{value},"regions":[{}]}}"#,
            rows.join(",")
        ),
    )
}

pub fn run(args: &[String]) -> Result<()> {
    if args.len() != 15 {
        return Err(Error::invalid("expected BANK REFERENCE.wav NAME --midi N --velocity N --gate S --seconds S --cutoff HZ --out NEW_DIR"));
    }
    let option = |name: &str| {
        args[3..]
            .chunks_exact(2)
            .find(|p| p[0] == name)
            .map(|p| p[1].as_str())
            .ok_or_else(|| Error::invalid(format!("missing {name}")))
    };
    let number = |name| {
        option(name)?
            .parse::<f64>()
            .map_err(|_| Error::invalid(format!("expected number for {name}")))
    };
    let integer = |name| {
        option(name)?
            .parse::<u8>()
            .map_err(|_| Error::invalid(format!("expected integer for {name}")))
    };
    let midi = integer("--midi")?;
    let velocity = integer("--velocity")?;
    let rate = SampleRate::new(RATE as u32)?;
    let gate = FrameLength::new(frame_at(rate, number("--gate")?)?.get())?;
    let end = frame_at(rate, number("--seconds")?)?.get();
    if end < gate.get() || end > RATE as u64 * 40 {
        return Err(Error::invalid("expected gate <= seconds <= 40"));
    }
    let cutoff = number("--cutoff")?;
    let out = Path::new(option("--out")?);
    let reference = StereoBuffer::read_wav(&args[1])?;
    if reference.sample_rate() != rate {
        return Err(Error::invalid("expected 44100 Hz reference"));
    }
    let original = fs::read_to_string(&args[0])?;
    let note = |bank| render(bank, &args[2], midi, velocity, gate);
    let before = note(&original)?;
    let mut bank = original
        .parse::<Value>()
        .map_err(|e| Error::invalid(e.to_string()))?;
    // A physical patch can share its exciter with other instruments. Keep
    // the original definition untouched, even when this trial is accepted.
    let source = crate::instrument::physical::patch::source(&bank, &args[2]).map(str::to_owned);
    let patches = bank
        .get_mut("instruments")
        .and_then(Value::as_table_mut)
        .ok_or_else(|| Error::invalid("missing instruments"))?;
    if source.is_some()
        && crate::instrument::physical::patch::touch_cutoff(&patches[&args[2]], velocity)?.is_some()
    {
        patches.get_mut(&args[2]).unwrap()["touch"]["cutoff"] = Value::Float(cutoff);
    } else {
        let selected = if let Some(source) = &source {
            let mut id = format!("{}_cutoff", args[2]);
            for n in 1.. {
                if !patches.contains_key(&id) {
                    break;
                }
                id = format!("{}_cutoff_{n}", args[2]);
            }
            let src = patches[source].clone();
            patches.insert(id.clone(), src);
            patches.get_mut(&args[2]).unwrap()["exciter"]["source"] = Value::String(id.clone());
            id
        } else {
            args[2].clone()
        };
        patches
            .get_mut(&selected)
            .and_then(Value::as_table_mut)
            .ok_or_else(|| Error::invalid("missing patch"))?
            .insert("cutoff".into(), Value::Float(cutoff));
    }
    let trial = toml::to_string(&bank).map_err(|e| Error::invalid(e.to_string()))?;
    let after = note(&trial)?;
    if before.peak() >= 1. || after.peak() >= 1. {
        return Err(Error::invalid("clipped preview"));
    }

    let key_up = gate.get() as usize;
    let attack = (RATE / 20).min(key_up);
    let regions = [
        Region {
            name: "attack",
            start: 0,
            end: attack,
        },
        Region {
            name: "sustain",
            start: attack,
            end: key_up,
        },
        Region {
            name: "release",
            start: key_up,
            end: end as usize,
        },
    ];
    let target: Vec<_> = regions
        .iter()
        .map(|r| r.measure(&reference, true))
        .collect();
    let (a, baseline) = compare(&regions, &target, &before);
    let (b, attempt) = compare(&regions, &target, &after);
    let accepted = matches!((a, b), (Some(x), Some(y)) if y < x);
    let strike = if source.is_some() {
        format!(
            r#","excitation_gate_frames":{}"#,
            key_up.min(crate::instrument::physical::pluck::GATE)
        )
    } else {
        String::new()
    };
    let report = format!(
        r#"{{
  "condition":{{"midi":{midi},"velocity":{velocity},"gate_frames":{key_up}{strike},"sample_rate":{RATE},"end_frame_exclusive":{end}}},
  "comparison":"candidate_minus_reference","level_correction":"none",
  "power":"stereo mean, Hann 1024, half-open bands Hz, dBFS floor -100, silent regions unavailable",
  "trial_cutoff_hz":{cutoff},"accepted":{accepted},
  "before":{baseline},
  "after":{attempt}
}}"#
    );
    fs::create_dir(out)?;
    before.write_wav24(out.join("before.wav"))?;
    after.write_wav24(out.join("after.wav"))?;
    fs::write(
        out.join("selected.toml"),
        if accepted { trial } else { original },
    )?;
    fs::write(out.join("results.json"), &report)?;
    writeln!(io::stdout().lock(), "{report}")?;
    if a.is_none() || b.is_none() {
        return Err(Error::invalid("incomplete diagnosis, see results.json"));
    }
    Ok(())
}
