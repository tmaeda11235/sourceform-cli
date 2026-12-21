//! The fixed HTS question grammar used by the Yoko reference package.
use crate::{packages, Error, Result};
use std::path::Path;

enum Kind {
    Note,
    Count,
    Interval,
}

struct Numeric<'a> {
    left: &'a str,
    right: &'a str,
    kind: Kind,
}

fn note(value: &str) -> Option<u8> {
    let (octave, name) = value.as_bytes().split_last()?;
    if !octave.is_ascii_digit() {
        return None;
    }
    let pitch = match name {
        b"C" => 0,
        b"Db" => 1,
        b"D" => 2,
        b"Eb" => 3,
        b"E" => 4,
        b"F" => 5,
        b"Gb" => 6,
        b"G" => 7,
        b"Ab" => 8,
        b"A" => 9,
        b"Bb" => 10,
        b"B" => 11,
        _ => return None,
    };
    let midi = (*octave - b'0' + 1) * 12 + pitch;
    (21..=127).contains(&midi).then_some(midi)
}

impl<'a> Numeric<'a> {
    fn parse(body: &'a str) -> Result<Self> {
        for (token, kind) in [
            (r"(\NOTE)", Kind::Note),
            (r"(\d+)", Kind::Count),
            (r"([pm]\d+)", Kind::Interval),
        ] {
            if let Some((left, right)) = body.split_once(token) {
                if !left.is_empty() && right.len() == 1 && left.is_ascii() && right.is_ascii() {
                    return Ok(Self { left, right, kind });
                }
            }
        }
        Err(Error::invalid("unsupported numeric HTS question"))
    }

    fn value(&self, label: &str) -> Result<f64> {
        for (index, _) in label.match_indices(self.left) {
            let tail = &label[index + self.left.len()..];
            // In this table values are a pitch name or short integer. Only
            // the delimiter immediately following the value may terminate it.
            let (digits, sign) = match self.kind {
                Kind::Note => {
                    if let Some((name, _)) = tail.split_once(self.right) {
                        if name == "xx" {
                            return Ok(-1.);
                        }
                        return note(name)
                            .map(f64::from)
                            .ok_or_else(|| Error::invalid("unknown HTS note"));
                    }
                    continue;
                }
                Kind::Count => (tail, 1.),
                Kind::Interval => match tail.as_bytes().first() {
                    Some(b'p') => (&tail[1..], 1.),
                    Some(b'm') => (&tail[1..], -1.),
                    _ => continue,
                },
            };
            let len = digits.bytes().take_while(u8::is_ascii_digit).count();
            if len != 0 && digits[len..].starts_with(self.right) {
                let number = digits[..len]
                    .parse::<u32>()
                    .map_err(|_| Error::invalid("HTS count out of range"))?;
                return Ok(sign * f64::from(number as f32));
            }
        }
        Ok(-1.)
    }
}

fn extract(table: &str, labels: &[(String, u64, u64)]) -> Result<Vec<f64>> {
    if labels.is_empty() || labels.len() > 8192 {
        return Err(Error::invalid("invalid phone count"));
    }
    let mut binary = Vec::new();
    let mut numeric = Vec::new();
    for line in table
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
    {
        let (prefix, body) = line
            .strip_suffix('}')
            .and_then(|s| s.split_once('{'))
            .ok_or_else(|| Error::invalid("invalid HTS question"))?;
        match prefix.split_whitespace().next() {
            Some("QS") => {
                let mut needles = Vec::new();
                for item in body.trim().split(',') {
                    let text = item
                        .strip_prefix('*')
                        .and_then(|x| x.strip_suffix('*'))
                        .filter(|v| !v.is_empty() && !v.contains('*'))
                        .ok_or_else(|| Error::invalid("unsupported binary HTS question"))?;
                    needles.push(text);
                }
                binary.push(needles);
            }
            Some("CQS") => numeric.push(Numeric::parse(body.trim())?),
            _ => return Err(Error::invalid("unknown HTS question type")),
        }
    }
    if binary.len() != 285
        || numeric.len() != 46
        || numeric
            .iter()
            .take(3)
            .map(|q| q.left)
            .ne(["/D:", "/E:", "/F:"])
    {
        return Err(Error::invalid("unexpected Yoko question layout"));
    }
    let mut out = Vec::with_capacity(labels.len() * 331);
    for (label, _, _) in labels {
        if !label.is_ascii() || label.len() > 4096 || !label.contains("/E:") {
            return Err(Error::invalid("expected full-context HTS label"));
        }
        for choices in &binary {
            out.push(if choices.iter().any(|s| label.contains(*s)) {
                1.
            } else {
                0.
            });
        }
        for q in &numeric {
            out.push(q.value(label)?);
        }
    }
    Ok(out)
}

/// Convert HTS context labels to Yoko's raw phone matrix in row-major order.
/// The caller supplies the already inspected package root.
pub fn yoko(root: &Path, labels: &[(String, u64, u64)]) -> Result<Vec<f64>> {
    let table = packages::read(&root.join("model/qst.hed"), 1 << 20)?;
    extract(
        std::str::from_utf8(&table).map_err(|_| Error::invalid("expected UTF-8 questions"))?,
        labels,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_questions() -> Result<()> {
        let pitch = Numeric::parse(r"/E:(\NOTE)]")?;
        assert_eq!(pitch.value("/E:Db4]")?, 61.);
        assert_eq!(pitch.value("/E:xx]")?, -1.);
        assert!(pitch.value("/E:C0]").is_err());
        assert_eq!(Numeric::parse(r"~([pm]\d+)+")?.value("~m12+")?, -12.);
        assert_eq!(Numeric::parse(r"+([pm]\d+)!")?.value("+p7!")?, 7.);
        assert_eq!(Numeric::parse(r"#(\d+)#")?.value("#xx#12#")?, 12.);
        assert!(Numeric::parse(r"~(.*)+").is_err());
        Ok(())
    }

    #[test]
    fn binary_and_numeric_order() {
        let labels = vec![("a-sil+b/E:C4]".to_string(), 0, 1)];
        let mut table =
            String::from("CQS D {/D:(\\NOTE)!}\nCQS E {/E:(\\NOTE)]}\nCQS F {/F:(\\NOTE)#}\n");
        table.push_str(&"QS silence {*-pau+*,*-sil+*}\n".repeat(285));
        assert!(extract(&table, &labels).is_err());
        table.push_str(&"CQS count {!(\\d+)@}\n".repeat(43));
        let row = extract(&table, &labels).unwrap();
        assert_eq!(&row[284..289], &[1., -1., 60., -1., -1.]);
    }
}

#[cfg(test)]
mod fixtures {
    use super::*;
    use std::{env, path::PathBuf};

    #[test]
    #[ignore = "requires Yoko package and local phone trace"]
    fn match_331_columns() -> Result<()> {
        let root = PathBuf::from(env::var_os("DAW_VOICE_REFERENCE").unwrap());
        let graphs = PathBuf::from(env::var_os("DAW_VOICE_GRAPHS").unwrap());
        let hash = env::var("DAW_VOICE_SHA256").unwrap();
        let voice = crate::voice::inspect(&root, Some(&hash))?;
        let source = graphs.join("scalers/source.json");
        let labels: Vec<(String, u64, u64)> =
            serde_json::from_slice(&packages::read(&source, 1 << 20)?).unwrap();
        assert_eq!(labels.len(), voice.boundaries.len());
        let actual = yoko(&root, &labels)?;
        let expected = crate::voice::scalers::read_array(
            &graphs.join("scalers/phone.npy"),
            &format!("{}, 331", labels.len()),
            labels.len() * 331,
            true,
        )?;
        assert_eq!(expected.len(), actual.len());
        for (i, (a, b)) in actual.iter().zip(expected).enumerate() {
            assert_eq!(*a, b, "phone {} column {}", i / 331, i % 331);
        }
        println!("{} phones, 331 columns each: exact match", labels.len());
        Ok(())
    }
}
