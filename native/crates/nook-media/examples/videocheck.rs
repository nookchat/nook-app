//! Opens this device's spaces, finds videos people sent, and plays each a moment without sound,
//! to see Windows decodes them. Reads only.

use std::time::{Duration, Instant};

use nook_media::video::{Options, Player, Source};

fn main() {
    nook_core::rt::block_on(nook_core::registry::load());
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(20) && !nook_core::registry::all().iter().all(|s| s.history_in()) {
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut tried = 0;
    for space in nook_core::registry::all() {
        let files: Vec<_> = {
            let chat = space.chat.lock();
            let mut f: Vec<_> = chat.log.messages().iter().flat_map(|m| m.files.clone()).filter(|f| f.is_video()).collect();
            f.extend(chat.log.board_sounds().iter().map(|b| b.file.clone()).filter(|f| f.mime.starts_with("video/")));
            f
        };
        for f in files.into_iter().rev().take(4) {
            let Ok(bytes) = nook_core::rt::block_on(nook_core::files::open_file(&space.server, &space.room.id, &f.id, &f.key, f.size, f.chunk)) else { continue };
            let player = Player::open(Source::Bytes(std::sync::Arc::new(bytes)), Options { sound: false, looping: false, autoplay: true, most_width: 480 }, None);
            std::thread::sleep(Duration::from_millis(1500));
            let pic = player.picture();
            println!(
                "{:<12} {:>8} bytes  {:>5.1}s long  at {:>4.1}s  frame {}  {}",
                f.mime,
                f.size,
                player.duration(),
                player.position(),
                pic.as_ref().map(|p| format!("{}x{} #{}", p.width, p.height, p.seq)).unwrap_or("none".into()),
                player.failed().unwrap_or_default()
            );
            player.stop();
            tried += 1;
        }
    }
    println!("{tried} videos tried");
    nook_core::registry::stop_all();
}
