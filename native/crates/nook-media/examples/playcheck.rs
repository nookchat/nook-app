//! Plays video files without sound and says how smoothly: pictures a second, the gaps between
//! them, how far the video fell behind the clock, and the processor it took. Reads only.
//!
//!   playcheck <width, 0 for whole> <file>...

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nook_media::video::{Options, Player, Source};

#[cfg(windows)]
fn cpu() -> f64 {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let (mut a, mut b, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    let _ = unsafe { GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut k, &mut u) };
    let t = |f: FILETIME| ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) as f64 / 1e7;
    t(k) + t(u)
}
#[cfg(not(windows))]
fn cpu() -> f64 {
    0.0
}

fn main() {
    let mut args = std::env::args().skip(1);
    let most_width: u32 = args.next().and_then(|w| w.parse().ok()).unwrap_or(0);
    for path in args {
        let times = Arc::new(Mutex::new(Vec::<Instant>::new()));
        let seen = times.clone();
        let opened = Instant::now();
        let player = Player::open(Source::Url(path.clone()), Options { sound: false, looping: false, autoplay: true, most_width }, Some(Arc::new(move || seen.lock().unwrap().push(Instant::now()))));
        while times.lock().unwrap().is_empty() && opened.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let first = opened.elapsed();
        let (from, at, used) = (Instant::now(), player.position(), cpu());
        std::thread::sleep(Duration::from_secs(8));
        let (wall, moved, used) = (from.elapsed().as_secs_f64(), player.position() - at, cpu() - used);
        let t: Vec<Instant> = times.lock().unwrap().iter().copied().filter(|t| *t >= from).collect();
        let mut gaps: Vec<f64> = t.windows(2).map(|w| (w[1] - w[0]).as_secs_f64() * 1000.0).collect();
        gaps.sort_by(f64::total_cmp);
        let at_part = |p: f64| gaps.get(((gaps.len() as f64 * p) as usize).min(gaps.len().saturating_sub(1))).copied().unwrap_or(0.0);
        let size = player.picture().map(|p| format!("{}x{}", p.width, p.height)).unwrap_or_default();
        println!(
            "{:<34.34} {size:>9}  open {:>4}ms  {:>5.1} fps  gap half {:>5.1} 95% {:>5.1} worst {:>6.1} ms  behind {:>5.2}s  cpu {:>4.0}%  {}",
            std::path::Path::new(&path).file_name().unwrap_or_default().to_string_lossy(),
            first.as_millis(),
            t.len() as f64 / wall,
            at_part(0.5),
            at_part(0.95),
            gaps.last().copied().unwrap_or(0.0),
            wall - moved,
            used / wall * 100.0,
            player.failed().unwrap_or_default()
        );
        player.stop();
    }
}
