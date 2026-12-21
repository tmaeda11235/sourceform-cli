//! Fixed A4 regression fixture. Inputs are deterministic, dry mono previews.
use crate::{
    audio::{frame_at, StereoBuffer},
    instrument::render,
    sound::centroid,
    Error, FrameLength, Result, SampleRate,
};
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

const RATE: u32 = 44100;
const SOFT_TOL: f64 = 0.03;
const DB_TOL: f64 = 1.;
const MIN_RATIO: f64 = 1.2;
const CENT_TOL: f64 = 5.;

pub fn region(note: &StereoBuffer, start_s: f64, end_s: f64) -> Result<StereoBuffer> {
    let start = frame_at(note.sample_rate(), start_s)?;
    let end = frame_at(note.sample_rate(), end_s)?;
    note.slice(
        start,
        FrameLength::new(end.get().saturating_sub(start.get()))?,
    )
}

/// First strong local autocorrelation peak (80..1500 Hz), with parabolic
/// interpolation. Reject DC and ambiguous or weak periodicity.
pub fn fundamental(note: &StereoBuffer) -> Result<f64> {
    let rate = f64::from(note.sample_rate().get());
    let max = (rate / 80.).ceil() as usize;
    let n = note.frames().len();
    if n < 4 * max || note.peak() == 0. {
        return Err(Error::invalid("short or silent pitch region"));
    }
    let mean = note.frames().iter().map(|f| f[0]).sum::<f64>() / n as f64;
    let x: Vec<_> = note.frames().iter().map(|f| f[0] - mean).collect();
    let corr = |lag: usize| {
        let (mut a, mut b, mut ab) = (0., 0., 0.);
        for (&u, &v) in x.iter().zip(&x[lag..]) {
            a += u * u;
            b += v * v;
            ab += u * v;
        }
        ab / (a * b).sqrt()
    };
    let mut left = corr(0);
    let mut center = corr(1);
    for lag in 1..=max {
        let right = corr(lag + 1);
        if center > 0.98 && center > left && center >= right {
            let shift = 0.5 * (left - right) / (left - 2. * center + right);
            let hz = rate / (lag as f64 + shift);
            if (80.0..=1500.0).contains(&hz) {
                return Ok(hz);
            }
            break;
        }
        left = center;
        center = right;
    }
    Err(Error::invalid("no reliable periodic pitch in 80..1500 Hz"))
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub struct Measurement {
    pub attack_hz: f64,
    pub rms: f64,
    pub cents: f64,
}

pub fn measure(note: &StereoBuffer) -> Result<Measurement> {
    if note.sample_rate().get() != RATE || note.peak() >= 1. {
        return Err(Error::invalid("expected unclipped 44100 Hz note"));
    }
    let pitch = fundamental(&region(note, 0.1, 0.5)?)?;
    Ok(Measurement {
        attack_hz: centroid(note)?,
        rms: note.rms(),
        cents: 1200. * (pitch / 440.).log2(),
    })
}

#[derive(Debug, PartialEq)]
pub struct Report {
    pub before: [Measurement; 2],
    pub after: [Measurement; 2],
}

impl Report {
    pub fn soft_ratio(&self) -> f64 {
        self.after[0].attack_hz / self.before[0].attack_hz
    }
    pub fn soft_db(&self) -> f64 {
        20. * (self.after[0].rms / self.before[0].rms).log10()
    }
    pub fn hard_ratio(&self) -> f64 {
        self.after[1].attack_hz / self.before[1].attack_hz
    }
    pub fn preserved(&self) -> bool {
        (self.soft_ratio() - 1.).abs() <= SOFT_TOL && self.soft_db().abs() <= DB_TOL
    }
    pub fn brighter(&self) -> bool {
        self.hard_ratio() >= MIN_RATIO
    }
    pub fn in_tune(&self) -> bool {
        self.before
            .iter()
            .chain(&self.after)
            .all(|m| m.cents.abs() <= CENT_TOL)
    }
    pub fn passed(&self) -> bool {
        self.in_tune() && self.preserved() && self.brighter()
    }
    fn json(&self) -> String {
        let row = |m: Measurement| {
            format!(
                r#"{{"attack_hz":{},"rms":{},"cents":{}}}"#,
                m.attack_hz, m.rms, m.cents
            )
        };
        format!(
            r#"{{
  "midi":69,"gate_s":1,"rate":{RATE},"velocities":[48,112],
  "attack_frames":[0,1024],"pitch_s":[0.1,0.5],"rms_region":"full",
  "before":[{},{}],"after":[{},{}],
  "pitch":{{"max_abs_cents":{CENT_TOL},"passed":{}}},
  "soft":{{"ratio":{},"max_ratio_delta":{SOFT_TOL},"delta_db":{},"max_abs_db":{DB_TOL},"passed":{}}},
  "hard":{{"ratio":{},"min_ratio":{MIN_RATIO},"passed":{}}},
  "passed":{}
}}"#,
            row(self.before[0]),
            row(self.before[1]),
            row(self.after[0]),
            row(self.after[1]),
            self.in_tune(),
            self.soft_ratio(),
            self.soft_db(),
            self.preserved(),
            self.hard_ratio(),
            self.brighter(),
            self.passed()
        )
    }
}

type Pair = [StereoBuffer; 2];
fn notes(bank: &str, name: &str) -> Result<Pair> {
    crate::sound::check_brightness_target(bank, name)?;
    let gate = FrameLength::new(u64::from(RATE))?;
    Ok([
        render(bank, name, 69, 48, gate)?,
        render(bank, name, 69, 112, gate)?,
    ])
}

pub fn compare(before: &Pair, after: &Pair) -> Result<Report> {
    Ok(Report {
        before: [measure(&before[0])?, measure(&before[1])?],
        after: [measure(&after[0])?, measure(&after[1])?],
    })
}

fn phrase(notes: &Pair) -> Result<StereoBuffer> {
    let step = 2 * RATE as usize;
    let mut frames = vec![[0.; 2]; 3 * step + notes[1].frames().len()];
    for i in 0..4 {
        for (dst, src) in frames[i * step..].iter_mut().zip(notes[i % 2].frames()) {
            dst[0] += src[0];
            dst[1] += src[1];
        }
    }
    let clip = StereoBuffer::new(SampleRate::new(RATE)?, frames)?;
    if clip.peak() >= 1. {
        return Err(Error::invalid("clipped regression phrase"));
    }
    Ok(clip)
}

pub fn run(args: &[String]) -> Result<()> {
    let [base,candidate,name,out]=args else {
        return Err(Error::invalid("expected BEFORE.toml AFTER.toml INSTRUMENT NEW_DIRECTORY"));
    };
    let before = notes(&fs::read_to_string(base)?, name)?;
    let after = notes(&fs::read_to_string(candidate)?, name)?;
    let report = compare(&before, &after)?;
    let a = phrase(&before)?;
    let b = phrase(&after)?;
    let dir = Path::new(out);
    fs::create_dir(dir)?;
    a.write_wav24(dir.join("before.wav"))?;
    b.write_wav24(dir.join("after.wav"))?;
    let json = report.json();
    fs::write(dir.join("report.json"), &json)?;
    writeln!(io::stdout().lock(), "{json}")?;
    if report.passed() {
        Ok(())
    } else {
        Err(Error::invalid("sound regression failed"))
    }
}
