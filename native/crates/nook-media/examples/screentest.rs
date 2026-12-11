//! Screens between this app and another, through a test server.
//!
//!   NOOK_DATA_DIR=<dir> screentest <server> watch <link>     watches whoever shares there
//!   NOOK_DATA_DIR=<dir> NOOK_TEST_SHARE_PRIMARY=1 screentest <server> share <page url>
//!       makes a space, prints a link to it on that page, shares the main screen

use std::time::{Duration, Instant};

use nook_core::book::add_server;
use nook_core::room::{new_secret, parse_link, room_link};
use nook_core::space::{OpenSpace, Space};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let server = args[0].clone();
    let sharing = args[1] == "share";
    add_server(&server, true);
    nook_core::me::save_display_name(if sharing { "Native sharer" } else { "Native watcher" });
    let secret = if sharing { new_secret() } else { parse_link(&args[2]).map(|l| l.secret).expect("a link") };
    let space = Space::start(OpenSpace { secret: secret.clone(), server: server.clone(), fresh: sharing, name: "Screen test".into(), ..Default::default() }).expect("a space");
    let started = Instant::now();
    while !space.history_in() && started.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let voice = nook_media::voice::attach(&space);
    let screens = voice.screens.clone();
    if sharing {
        let link = room_link(&secret, false, &server, "");
        let code = link.split('#').nth(1).unwrap_or(&link).to_string();
        println!("LINK {}#{}", args[2], code);
        screens.share(None).expect("shares");
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(60) {
            println!("{:>5.1}s  {} watching", started.elapsed().as_secs_f32(), screens.watcher_count());
            std::thread::sleep(Duration::from_secs(2));
        }
        screens.stop_sharing();
    } else {
        let started = Instant::now();
        let mut watching = None;
        let mut frames = 0u64;
        let mut last_seq = 0;
        while started.elapsed() < Duration::from_secs(60) {
            if watching.is_none() {
                if let Some((who, _)) = screens.sharers().into_iter().next() {
                    println!("watching {who}");
                    screens.watch(&who);
                    watching = Some(who);
                }
            }
            if let Some(who) = &watching {
                if let Some(p) = screens.picture(who) {
                    if p.seq != last_seq {
                        last_seq = p.seq;
                        frames += 1;
                        if frames == 1 || frames % 30 == 0 {
                            println!("PICTURE {}x{}  ({frames} pictures so far)", p.width, p.height);
                        }
                    }
                }
            }
            if frames >= 60 {
                println!("WATCHED");
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if frames == 0 {
            println!("NO PICTURE");
        }
    }
    space.stop();
    std::thread::sleep(Duration::from_millis(500));
}
