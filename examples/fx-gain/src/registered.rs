// The registered host sends one DAWSET01 line before the DAWFX002 handshake.
// These examples have no parameters. Leave the binary handshake in stdin.
use sourceform_fx_sdk::stream::{run, Timing};
use std::io::{self, BufRead, Read, Result};

pub fn process(effect: impl FnMut(&mut [[f32; 2]]) -> Result<()>) -> Result<()> {
    let mut header = Vec::new();
    io::stdin()
        .lock()
        .take(1024 * 1024)
        .read_until(b'\n', &mut header)?;
    if !header.starts_with(b"DAWSET01{") || !header.ends_with(b"}\n") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected DAWSET01 settings",
        ));
    }
    run(
        Timing {
            latency: 0,
            tail: 0,
        },
        effect,
    )
}
