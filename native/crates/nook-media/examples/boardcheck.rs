//! Opens this device's spaces and every sound on their soundboards, to see each one decodes.
//! Reads only: nothing is played or sent.

use std::time::{Duration, Instant};

fn main() {
    nook_core::rt::block_on(nook_core::registry::load());
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(20) && !nook_core::registry::all().iter().all(|s| s.history_in()) {
        std::thread::sleep(Duration::from_millis(100));
    }
    let (mut good, mut bad) = (0, 0);
    for space in nook_core::registry::all() {
        let sounds = space.chat.lock().log.board_sounds();
        for s in sounds.iter() {
            let f = &s.file;
            let got = nook_core::rt::block_on(nook_core::files::open_file(&space.server, &space.room.id, &f.id, &f.key, f.size, f.chunk));
            match got {
                Ok(bytes) => {
                    let head: String = bytes.iter().take(4).map(|b| if b.is_ascii_graphic() { *b as char } else { '.' }).collect();
                    match nook_media::board::decode(&f.id, &bytes) {
                        Some(clip) => {
                            good += 1;
                            println!("ok   {:>8} bytes {head:4} {:>5.1}s  {}", bytes.len(), clip.len() as f32 / 48_000.0, f.mime);
                        }
                        None => {
                            bad += 1;
                            println!("FAIL {:>8} bytes {head:4}  {}", bytes.len(), f.mime);
                        }
                    }
                }
                Err(err) => {
                    bad += 1;
                    println!("FETCH {err}");
                }
            }
        }
    }
    println!("{good} decode, {bad} do not");
    nook_core::registry::stop_all();
}
