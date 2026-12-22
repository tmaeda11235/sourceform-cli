//! Command-line events for the standalone SDK example.
#[path = "note_fx/oscillator.rs"]
mod oscillator;

fn main() -> std::io::Result<()> {
    let notes = std::env::args()
        .skip(1)
        .map(|s| oscillator::Note::parse(&s).map(|note| (note, 1.)))
        .collect::<std::io::Result<Vec<_>>>()?;
    oscillator::play(notes, 1.)
}
