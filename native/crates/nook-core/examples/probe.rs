//! Drives the core against a real server, for trying it by hand and in interop tests.
//!
//!   probe <server> make <name>             makes a space, prints its code
//!   probe <server> say <code> <channel> <text>
//!   probe <server> read <code> <channel>   prints the channel's messages, one per line
//!   probe <server> wait <code> <channel> <text> [seconds]   until somebody says it
//!
//! NOOK_DATA_DIR picks whose device it is.

use std::time::{Duration, Instant};

use nook_core::book::{book_for, add_server};
use nook_core::rt;
use nook_core::space::{OpenSpace, Space};

fn open(server: &str, secret: &str, fresh: bool, name: &str) -> std::sync::Arc<Space> {
    add_server(server, true);
    let space = Space::start(OpenSpace { secret: secret.into(), server: server.into(), fresh, name: name.into(), ..Default::default() }).expect("a space");
    let started = Instant::now();
    while !space.history_in() && started.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(50));
    }
    space
}

fn settle(space: &Space) {
    // Writes go out at once; give the server a moment to take them before the socket closes.
    std::thread::sleep(Duration::from_millis(800));
    space.stop();
    rt::wait(book_for(&space.server).flush());
    std::thread::sleep(Duration::from_millis(300));
}

fn main() {
    let _ = env_logger_init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let server = args.first().cloned().unwrap_or_default();
    match args.get(1).map(String::as_str) {
        Some("backup") => {
            // Brings the account over into this folder, then saves its record from the server.
            let done = nook_core::import::import_from_electron().expect("import");
            println!("imported {} keys from {}", done.keys, done.origin);
            let to = args.get(2).expect("a file to write");
            match nook_core::rt::block_on(nook_core::book::sealed_record(&server)) {
                Some((raw, count)) => {
                    std::fs::write(to, &raw).expect("write");
                    println!("saved {} bytes, {count} spaces listed", raw.len());
                }
                None => println!("could not read the record"),
            }
        }
        Some("restore-avatar") => {
            // Puts back the last picture this account had in a space, after one was taken away by mistake.
            let room = args.get(2).expect("a room id");
            let note = rt::block_on(book_for(&server).get(room)).expect("the space is listed");
            let space = open(&server, &note.secret, false, "");
            let started = Instant::now();
            while !space.channel.synced() && started.elapsed() < Duration::from_secs(30) {
                std::thread::sleep(Duration::from_millis(100));
            }
            assert!(space.channel.synced(), "the history did not come");
            let me = nook_core::me::identity().pubkey.clone();
            let (now, last) = {
                let chat = space.chat.lock();
                let last = chat
                    .log
                    .all()
                    .iter()
                    .filter(|e| e.kind == "profile" && e.author == me)
                    .filter_map(|e| e.body.get("avatar").and_then(|v| v.as_str()).filter(|a| !a.is_empty()).map(str::to_string))
                    .last();
                (chat.avatar_of(&me), last)
            };
            println!("picture now: {} bytes; last one had: {} bytes", now.len(), last.as_ref().map(String::len).unwrap_or(0));
            if now.is_empty() {
                if let Some(picture) = last {
                    let name = nook_core::me::display_name();
                    let wrote = space.write(|chat| chat.announce_name(&name, Some(&picture), None).is_some());
                    println!("wrote it back: {wrote}");
                }
            }
            let after = space.chat.lock().avatar_of(&me).len();
            println!("picture after: {after} bytes");
            settle(&space);
        }
        Some("profiles") => {
            // Offline: the profile events this account signed in a space's kept copy. Writes nothing.
            let room = args.get(2).expect("a room id");
            let note = nook_core::rt::block_on(book_for(&server).get(room)).expect("the space is listed");
            let r = nook_core::room::derive_room(&note.secret, &note.password.clone().unwrap_or_default()).expect("room");
            let me = nook_core::me::identity().pubkey.clone();
            let copy = nook_core::store::read_room(room).expect("a kept copy");
            let (mut opened, mut tagged) = (0, 0);
            for line in &copy.lines {
                let (tag, wire) = nook_core::keys::untag(line);
                if !tag.is_empty() {
                    tagged += 1;
                    continue;
                }
                let Some(ev) = nook_core::envelope::open(&r.key, wire).and_then(|e| e.data) else { continue };
                opened += 1;
                if ev.get("kind").and_then(|k| k.as_str()) != Some("profile") || ev.get("author").and_then(|a| a.as_str()) != Some(me.as_str()) {
                    continue;
                }
                let body = ev.get("body").cloned().unwrap_or_default();
                let len = |k: &str| body.get(k).and_then(|v| v.as_str()).map(|s| s.len() as i64).unwrap_or(-1);
                println!("lamport={} at={} name={:?} avatar_len={} cover_len={}", ev.get("lamport").cloned().unwrap_or_default(), ev.get("at").cloned().unwrap_or_default(), body.get("name").cloned().unwrap_or_default(), len("avatar"), len("cover"));
            }
            println!("{} lines, {opened} opened, {tagged} under other keys", copy.lines.len());
        }
        Some("compare") => {
            // Each space's entry in the backup beside the one on the server now. Secrets hidden.
            let backup = std::fs::read_to_string(args.get(2).expect("backup file")).expect("read");
            let before = nook_core::book::open_record(&backup).expect("open backup");
            let (raw, _) = nook_core::rt::block_on(nook_core::book::sealed_record(&server)).expect("record");
            let after = nook_core::book::open_record(&raw).expect("open record");
            let hide = |v: &serde_json::Value| {
                let mut v = v.clone();
                if let Some(m) = v.as_object_mut() {
                    for k in ["secret", "password", "pass"] {
                        if m.contains_key(k) {
                            m.insert(k.into(), "<hidden>".into());
                        }
                    }
                    m.remove("read");
                    m.remove("readDm");
                }
                v
            };
            let notes = |r: &serde_json::Value| -> std::collections::BTreeMap<String, serde_json::Value> {
                r.get("notes").and_then(|n| n.as_array()).map(|a| a.iter().filter_map(|n| Some((n.get("room")?.as_str()?.to_string(), n.clone()))).collect()).unwrap_or_default()
            };
            let (b, a) = (notes(&before), notes(&after));
            for room in b.keys().chain(a.keys().filter(|k| !b.contains_key(*k))) {
                let (x, y) = (b.get(room).map(hide), a.get(room).map(hide));
                if x == y {
                    println!("SAME {room} {}", x.as_ref().and_then(|v| v.get("title")).cloned().unwrap_or_default());
                } else {
                    println!("DIFF {room}\n  before {}\n  after  {}", x.map(|v| v.to_string()).unwrap_or("-".into()), y.map(|v| v.to_string()).unwrap_or("-".into()));
                }
            }
            println!("prefs same: {}", before.get("prefs") == after.get("prefs"));
        }
        Some("electron") => {
            // Shows what would come over, never the values themselves.
            match nook_core::import::electron_values() {
                Ok((origin, values)) => {
                    println!("origin {origin}, {} keys", values.len());
                    for (key, value) in &values {
                        let shown = matches!(key.as_str(), "nook.server.v1" | "nook.servers.v1" | "nook.own.v1" | "nook.clusters.v1" | "nook.name.v1");
                        println!("  {key}{}", if shown { format!(" = {value}") } else { String::new() });
                    }
                    let id = values.get(nook_core::me::PRIV_KEY).and_then(|s| nook_core::identity::Identity::from_secret(s));
                    println!("identity parses: {}", id.as_ref().map(|i| format!("yes, pubkey {}…", &i.pubkey[..8])).unwrap_or_else(|| "no".into()));
                }
                Err(e) => println!("error: {e}"),
            }
        }
        Some("list") => {
            for note in nook_core::rt::block_on(nook_core::book::book_for(&nook_core::server::server_url(&server)).list()) {
                println!("{} {}", note.secret, note.title);
            }
        }
        Some("make") => {
            let secret = nook_core::room::new_secret();
            let space = open(&server, &secret, true, args.get(2).map(String::as_str).unwrap_or("Probe"));
            std::thread::sleep(Duration::from_millis(500));
            println!("{secret}");
            settle(&space);
        }
        Some("say") => {
            let space = open(&server, &args[2], false, "");
            space.write(|chat| chat.say(&args[4], &args[3], None, false, false, &[]));
            settle(&space);
        }
        Some("read") => {
            let space = open(&server, &args[2], false, "");
            let chat = space.chat.lock();
            println!("space: {}", chat.log.space_name());
            for m in chat.log.messages_in(&args[3]).iter() {
                println!("{}: {}", if m.name.is_empty() { &m.author[..8] } else { &m.name }, m.text);
            }
            drop(chat);
            space.stop();
        }
        Some("dump") => {
            let space = open(&server, &args[2], false, "");
            std::thread::sleep(Duration::from_millis(500));
            let chat = space.chat.lock();
            println!("synced={} founder={}", space.channel.synced(), &chat.log.founder()[..8.min(chat.log.founder().len())]);
            for e in chat.log.everything().iter() {
                println!("{} {} {} {}", e.lamport, &e.author[..8], e.kind, serde_json::Value::Object(e.body.clone()).to_string().chars().take(80).collect::<String>());
            }
            drop(chat);
            space.stop();
        }
        Some("wait") => {
            let space = open(&server, &args[2], false, "");
            let most = args.get(5).and_then(|s| s.parse().ok()).unwrap_or(20);
            let started = Instant::now();
            loop {
                let found = space.chat.lock().log.messages_in(&args[3]).iter().any(|m| m.text == args[4]);
                if found {
                    println!("heard");
                    break;
                }
                if started.elapsed() > Duration::from_secs(most) {
                    println!("not heard");
                    std::process::exit(1);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            space.stop();
        }
        _ => eprintln!("probe <server> make|say|read|wait ..."),
    }
}

fn env_logger_init() -> Option<()> {
    None
}
