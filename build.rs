use std::{env, fs, io, path::Path, process::Command};

const PROMPTS: [(&str, &str); 3] = [
    ("status", "Checking agent status."),
    ("activity", "Checking recent activity."),
    ("retry", "Checking connection."),
];

fn main() {
    println!("cargo:rerun-if-env-changed=VISACLI_VOICE");
    if env::var_os("CARGO_FEATURE_DIY").is_some() {
        build_voice();
    }
    embuild::espidf::sysenv::output();
}

fn build_voice() {
    let out = env::var_os("OUT_DIR").unwrap();
    let out = Path::new(&out);
    let voice_enabled = env::var("VISACLI_VOICE").as_deref() == Ok("1");
    for (name, phrase) in PROMPTS {
        let pcm = if voice_enabled {
            synthesize(out, name, phrase).unwrap_or_else(|error| {
                panic!("Could not generate voice prompt {name}: {error}. Run the voice build in macOS Terminal.");
            })
        } else {
            Vec::new()
        };
        fs::write(out.join(format!("{name}.pcm")), pcm).unwrap();
    }
}

fn synthesize(out: &Path, name: &str, phrase: &str) -> io::Result<Vec<u8>> {
    let source = out.join(format!("{name}.aiff"));
    let wave = out.join(format!("{name}.wav"));
    for path in [&source, &wave] {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    run(Command::new("say")
        .args(["-r", "175", "-o"])
        .arg(&source)
        .arg(phrase))?;
    run(Command::new("afconvert")
        .args(["-f", "WAVE", "-d", "LEI16@16000", "-c", "1"])
        .arg(&source)
        .arg(&wave))?;
    let audio = fs::read(wave)?;
    let mut pcm = wave_data(&audio)
        .filter(|data| data.len() >= 3200 && data.len() % 2 == 0)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Empty or invalid WAV audio"))?
        .to_vec();
    let mut audible = false;
    for sample in pcm.chunks_exact_mut(2) {
        let value = i16::from_le_bytes([sample[0], sample[1]]);
        audible |= value.unsigned_abs() > 32;
        sample.copy_from_slice(&(value / 2).to_le_bytes());
    }
    if !audible {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Voice prompt is silent",
        ));
    }
    Ok(pcm)
}

fn run(command: &mut Command) -> io::Result<()> {
    let status = command.status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{:?} returned {status}",
            command.get_program()
        )))
    }
}

fn wave_data(wave: &[u8]) -> Option<&[u8]> {
    if wave.get(..4)? != b"RIFF" || wave.get(8..12)? != b"WAVE" {
        return None;
    }
    let mut chunks = wave.get(12..)?;
    let mut pcm_format = false;
    while let Some(header) = chunks.get(..8) {
        let len = u32::from_le_bytes(header[4..8].try_into().ok()?) as usize;
        let data = chunks.get(8..8 + len)?;
        match &header[..4] {
            b"fmt " => {
                // PCM, one channel, 16 kHz, 16 bits per sample.
                pcm_format =
                    data.get(..16)? == [1, 0, 1, 0, 128, 62, 0, 0, 0, 125, 0, 0, 2, 0, 16, 0];
            }
            b"data" if pcm_format => return Some(data),
            _ => {}
        }
        chunks = chunks.get(8 + len + (len % 2)..)?;
    }
    None
}
