//! How good voices and shared screens may be in the space you are in voice in, as its keepers set
//! it. One call goes on at a time, so one set of limits holds, and whatever sends looks here.

use std::sync::atomic::{AtomicU32, Ordering};

use nook_core::log::Quality;

/// 0 is as Nook sends it: see `VOICE_BITRATE`.
static VOICE_KBPS: AtomicU32 = AtomicU32::new(0);
static SCREEN_ROWS: AtomicU32 = AtomicU32::new(0);

pub fn set(q: Quality) {
    VOICE_KBPS.store(q.voice_kbps, Ordering::Relaxed);
    SCREEN_ROWS.store(q.screen_rows, Ordering::Relaxed);
}

/// Bits a second a voice may take.
pub fn voice_bitrate() -> i32 {
    match VOICE_KBPS.load(Ordering::Relaxed) {
        0 => crate::audio::VOICE_BITRATE,
        kbps => (kbps as i32 * 1000).min(crate::audio::MOST_VOICE_BITRATE),
    }
}

/// What a shared screen may be: how wide, and how many bits a second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub width: usize,
    pub bitrate: u32,
}

pub fn screen() -> Screen {
    screen_for(SCREEN_ROWS.load(Ordering::Relaxed))
}

fn screen_for(rows: u32) -> Screen {
    match rows {
        480 => Screen { width: 854, bitrate: 1_200_000 },
        720 => Screen { width: 1280, bitrate: 2_500_000 },
        _ => Screen { width: 1920, bitrate: 4_000_000 },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn less_is_asked_for_and_never_more() {
        assert_eq!(screen_for(0), screen_for(1080));
        assert!(screen_for(720).bitrate < screen_for(1080).bitrate && screen_for(480).width < screen_for(720).width);
        set(Quality { voice_kbps: 64, screen_rows: 720 });
        assert_eq!((voice_bitrate(), screen().width), (64_000, 1280));
        set(Quality { voice_kbps: 256, screen_rows: 0 });
        assert_eq!(voice_bitrate(), 256_000);
        set(Quality { voice_kbps: 999, screen_rows: 0 });
        assert_eq!(voice_bitrate(), crate::audio::MOST_VOICE_BITRATE);
        set(Quality::default());
        assert_eq!((voice_bitrate(), screen().width), (crate::audio::VOICE_BITRATE, 1920));
    }
}
