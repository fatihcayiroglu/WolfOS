//! What WolfOS says for a text, on the host: `speech_pcm LANGUAGE SPEED
//! VOLUME TEXT` writes the same signed 16-bit 48 kHz stereo samples the
//! desktop gives its mixer. `qemu_desktop_speech_smoke.py` compares them with
//! what the emulated sound device played.

use std::io::Write;
use wolfos_model::audio_service::Controls;
use wolfos_model::speech::{Language, Speaker};
use wolfos_model::speech_voice::OUT_FRAME;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, language, speed, volume, text] = &args[..] else {
        eprintln!("usage: speech_pcm LANGUAGE SPEED VOLUME TEXT");
        std::process::exit(2);
    };
    let mut speaker = Box::new(Speaker::new());
    speaker.language = Language::find(language.as_bytes()).expect("a language it has");
    speaker.rate = speed.parse().expect("a speed in percent");
    let controls = Controls::new().at(volume.parse().expect("a volume in percent"));
    speaker.say(text);
    let (mut pcm, mut all) = ([0; 4 * OUT_FRAME], Vec::new());
    while speaker.block(&mut pcm) {
        controls.apply(&mut pcm);
        all.extend_from_slice(&pcm);
    }
    std::io::stdout().write_all(&all).expect("somewhere to write");
}
