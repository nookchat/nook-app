//! Two people in a fresh space on a test server, in the same call channel, from two processes:
//! they must find each other through the server and get a call going.
//!
//!   NOOK_DATA_DIR=<one> voicetest <server> make      prints the space's secret, then waits
//!   NOOK_DATA_DIR=<two> voicetest <server> join <secret or link> [channel]

use std::time::{Duration, Instant};

use nook_core::book::add_server;
use nook_core::room::new_secret;
use nook_core::space::{OpenSpace, Space, VoiceLink};


fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let server = args[0].clone();
    let fresh = args[1] == "make";
    let secret = if fresh {
        new_secret()
    } else {
        nook_core::room::parse_link(&args[2]).map(|l| l.secret).unwrap_or_else(|| args[2].clone())
    };
    let channel = args.get(3).cloned().unwrap_or_else(|| "call-0123456789abcdef".into());
    let channel = channel.as_str();
    nook_media::audio::TEST_TONE.store(std::env::var("NOOK_TEST_TONE").is_ok(), std::sync::atomic::Ordering::SeqCst);
    nook_core::me::save_display_name(if fresh { "Tester A" } else { "Tester B" });
    add_server(&server, true);
    let space = Space::start(OpenSpace { secret: secret.clone(), server: server.clone(), fresh, name: "Voice test".into(), ..Default::default() }).expect("a space");
    let started = Instant::now();
    while !space.history_in() && started.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(50));
    }
    if fresh {
        println!("SECRET {secret}");
    }
    let voice = nook_media::voice::attach(&space);
    space.join_voice(channel).expect("joins");
    // Nothing from the speakers: both processes hear the same microphone.
    if let Some(engine) = nook_media::audio::running() {
        engine.set_deaf(true);
    }
    let started = Instant::now();
    let mut connected_at = None;
    loop {
        let members = voice.members_of(channel).len();
        let connected = voice.connected();
        let hears: Vec<String> = voice.members_of(channel).into_iter().filter(|id| *id != space.self_id && voice.talking(id)).collect();
        println!("{:>5.1}s  {} in the channel, connected to {connected}, hears {}", started.elapsed().as_secs_f32(), members, if hears.is_empty() { "nobody".into() } else { format!("{} talking", hears.len()) });
        if connected >= 1 && connected_at.is_none() {
            connected_at = Some(Instant::now());
            println!("CONNECTED");
        }
        if connected_at.is_some_and(|at| at.elapsed() > Duration::from_secs(std::env::var("NOOK_TEST_STAY").ok().and_then(|s| s.parse().ok()).unwrap_or(6))) {
            break;
        }
        if started.elapsed() > Duration::from_secs(45) {
            println!("NOT CONNECTED");
            break;
        }
        std::thread::sleep(Duration::from_millis(1000));
    }
    space.leave_voice();
    space.stop();
    std::thread::sleep(Duration::from_millis(500));
}
