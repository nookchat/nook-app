//! Nook's design tokens (src/brand/tokens.css), for gpui. Build with these names, never raw colours.

use gpui::{rgb, rgba, App, Global, Hsla, Rgba, Window, WindowAppearance};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub dark: bool,
    pub surface_0: Hsla,
    pub surface_1: Hsla,
    pub surface_2: Hsla,
    pub surface_rail: Hsla,
    pub surface_bar: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,
    pub brand: Hsla,
    pub on_brand: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub accent_soft: Hsla,
    pub accent_text: Hsla,
    pub focus_ring: Hsla,
    pub online: Hsla,
    pub danger: Hsla,
    pub warning: Hsla,
    pub scrim: Hsla,
    pub shadow: Hsla,
}

fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

fn ca(hex: u32) -> Hsla {
    rgba(hex).into()
}

impl Theme {
    pub fn light() -> Self {
        Self {
            dark: false,
            surface_0: c(0xFFFCF9),
            surface_1: c(0xFFFFFF),
            surface_2: c(0xF1EAE5),
            surface_rail: c(0xF6EFE9),
            surface_bar: c(0xF6EFE9),
            border: c(0xE6DCD5),
            border_strong: c(0x8F837E),
            text_primary: c(0x191412),
            text_secondary: c(0x5F5551),
            text_muted: c(0x6F6561),
            brand: c(0x191412),
            on_brand: c(0xFDF6F3),
            accent: c(0xFF8A5B),
            on_accent: c(0x191412),
            accent_soft: c(0xFFDCC9),
            accent_text: c(0xB83E10),
            focus_ring: c(0xB83E10),
            online: c(0x2B8452),
            danger: c(0xC22E48),
            warning: c(0x9A6412),
            scrim: ca(0x100C0B80),
            shadow: ca(0x19141224),
        }
    }

    pub fn dark() -> Self {
        Self {
            dark: true,
            surface_0: c(0x1B191B),
            surface_1: c(0x272426),
            surface_2: c(0x343033),
            surface_rail: c(0x211F21),
            surface_bar: c(0x211F21),
            border: c(0x403B3E),
            border_strong: c(0x736965),
            text_primary: c(0xF8EDE9),
            text_secondary: c(0xB6ADA9),
            text_muted: c(0x9A918E),
            brand: c(0xFDF6F3),
            on_brand: c(0x191412),
            accent: c(0xFF8A5B),
            on_accent: c(0x191412),
            accent_soft: c(0x54362C),
            accent_text: c(0xFF9E78),
            focus_ring: c(0xFF9E78),
            online: c(0x5FD39A),
            danger: c(0xFF7A8A),
            warning: c(0xF2C14E),
            scrim: ca(0x00000099),
            shadow: ca(0x0000008C),
        }
    }

    /// A 6% wash of the text colour: a hovered row.
    pub fn hover(&self) -> Hsla {
        self.text_primary.opacity(0.06)
    }

    /// A person's or space's own hue in degrees, from its id, as the web client picks it.
    pub fn hue_of(id: &str) -> f32 {
        let mut sum: u32 = 0;
        for unit in id.encode_utf16() {
            sum = (sum * 33 + unit as u32) % 3600;
        }
        (sum % 360) as f32
    }

    /// The fill of a face with no picture (the Cozy tint).
    pub fn face_fill(&self, id: &str) -> Hsla {
        let h = Self::hue_of(id);
        if self.dark {
            mix_oklab(oklch(0.55, 0.12, h), self.surface_1, 0.7)
        } else {
            mix_oklab(oklch(0.75, 0.14, h), self.surface_1, 0.55)
        }
    }

    /// The letters on a face with no picture.
    pub fn face_text(&self, id: &str) -> Hsla {
        let h = Self::hue_of(id);
        if self.dark {
            mix_oklab(oklch(0.93, 0.05, h), self.text_primary, 0.8)
        } else {
            mix_oklab(oklch(0.42, 0.15, h), self.text_primary, 0.7)
        }
    }

    /// A person's name, in their own hue: dark enough to read on every pane.
    pub fn name_colour(&self, id: &str) -> Hsla {
        if self.dark {
            oklch(0.8, 0.11, Self::hue_of(id))
        } else {
            oklch(0.47, 0.15, Self::hue_of(id))
        }
    }

    /// The panes beside the conversation: warm tinted.
    pub fn pane(&self) -> Hsla {
        self.surface_rail
    }

    /// A strong grey wash, for what is picked when it is not the accent.
    pub fn select_strong(&self) -> Hsla {
        self.text_primary.opacity(0.14)
    }

    /// Green that reads: online, connected.
    pub fn good(&self) -> Hsla {
        mix_srgb(self.online, self.text_primary, 0.88)
    }

    pub fn warn(&self) -> Hsla {
        mix_srgb(self.warning, self.text_primary, 0.94)
    }

    /// How a name mentioned looks: in the colour of its level, or the accent. Louder for `mine`,
    /// a mention of the person reading.
    pub fn tag(&self, level: &str, mine: bool) -> Tag {
        match (level_hex(level).zip(self.level_colour(level)), mine) {
            (Some((own, ink)), false) => Tag { ink, fill: own.opacity(0.16), edge: None },
            (Some((own, ink)), true) => Tag { ink, fill: own.opacity(0.3), edge: Some(own.opacity(0.55)) },
            (None, false) => Tag { ink: self.accent_text, fill: self.accent_soft, edge: None },
            (None, true) => Tag { ink: self.on_accent, fill: self.accent, edge: None },
        }
    }

    /// A level's colour as text: a little of the ink in light, so it reads.
    pub fn level_colour(&self, hex: &str) -> Option<Hsla> {
        let colour = level_hex(hex)?;
        if self.dark {
            return Some(colour);
        }
        let ink: Rgba = self.text_primary.into();
        let own: Rgba = colour.into();
        let mix = |a: f32, b: f32| a * 0.45 + b * 0.55;
        Some(Rgba { r: mix(own.r, ink.r), g: mix(own.g, ink.g), b: mix(own.b, ink.b), a: 1.0 }.into())
    }
}

/// The colours of a mention.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tag {
    pub ink: Hsla,
    pub fill: Hsla,
    pub edge: Option<Hsla>,
}

fn level_hex(hex: &str) -> Option<Hsla> {
    u32::from_str_radix(hex.trim_start_matches('#'), 16).ok().map(c)
}

pub struct ThemeState {
    pub mode: Mode,
    pub theme: Theme,
}

impl Global for ThemeState {}

pub const MODE_KEY: &str = "nook.theme.v1";

pub fn init(cx: &mut App) {
    let mode = match nook_core::store::store().get(MODE_KEY).as_deref() {
        Some("light") => Mode::Light,
        Some("dark") => Mode::Dark,
        _ => Mode::System,
    };
    let dark = match mode {
        Mode::Dark => true,
        Mode::Light => false,
        Mode::System => matches!(cx.window_appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark),
    };
    cx.set_global(ThemeState { mode, theme: if dark { Theme::dark() } else { Theme::light() } });
}

pub fn set_mode(mode: Mode, window: &Window, cx: &mut App) {
    let key = match mode {
        Mode::System => None,
        Mode::Light => Some("light"),
        Mode::Dark => Some("dark"),
    };
    match key {
        Some(k) => nook_core::store::store().set(MODE_KEY, k),
        None => nook_core::store::store().remove(MODE_KEY),
    }
    follow_system(mode, window, cx);
}

/// Picks the colours for the mode, and for the system's look when the mode follows it.
pub fn follow_system(mode: Mode, window: &Window, cx: &mut App) {
    let dark = match mode {
        Mode::Dark => true,
        Mode::Light => false,
        Mode::System => matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark),
    };
    cx.set_global(ThemeState { mode, theme: if dark { Theme::dark() } else { Theme::light() } });
    cx.refresh_windows();
}

pub fn theme(cx: &App) -> Theme {
    cx.global::<ThemeState>().theme
}

pub fn mode(cx: &App) -> Mode {
    cx.global::<ThemeState>().mode
}

/// The bundled fonts' families. Windows adds the optical size to the name in the file.
#[cfg(windows)]
pub const SANS: &str = "DM Sans 9pt 14pt";
#[cfg(windows)]
pub const DISPLAY: &str = "Bricolage Grotesque 96pt ExtraBold 14pt";
#[cfg(not(windows))]
pub const SANS: &str = "DM Sans 9pt";
#[cfg(not(windows))]
pub const DISPLAY: &str = "Bricolage Grotesque 96pt ExtraBold";

static MONO: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// The font for code and addresses: the first of these the computer has. Asking for one that
/// is not there can end the app, when none of gpui's own stand-ins are there either.
pub fn mono() -> &'static str {
    MONO.get().copied().unwrap_or(SANS)
}

/// Once the bundled fonts are in: settles `mono`, and says so if one of ours did not take.
pub fn find_fonts(cx: &App) {
    let have = cx.text_system().all_font_names();
    let has = |name: &str| have.iter().any(|h| h == name);
    let first = ["Consolas", "Menlo", "DejaVu Sans Mono", "Liberation Mono", "Noto Sans Mono", "Ubuntu Mono", "Adwaita Mono"].into_iter().find(|n| has(n));
    let _ = MONO.set(first.unwrap_or(SANS));
    for ours in [SANS, DISPLAY] {
        if !has(ours) {
            log::warn!("the bundled font {ours} is not there by that name");
        }
    }
}

fn to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn from_linear(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn to_oklab(colour: Hsla) -> [f32; 3] {
    let Rgba { r, g, b, .. } = colour.into();
    let (r, g, b) = (to_linear(r), to_linear(g), to_linear(b));
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    [
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    ]
}

fn from_oklab([l, a, b]: [f32; 3]) -> Hsla {
    let l_ = (l + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let m_ = (l - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let s_ = (l - 0.0894841775 * a - 1.2914855480 * b).powi(3);
    Rgba {
        r: from_linear(4.0767416621 * l_ - 3.3077115913 * m_ + 0.2309699292 * s_),
        g: from_linear(-1.2684380046 * l_ + 2.6097574011 * m_ - 0.3413193965 * s_),
        b: from_linear(-0.0041960863 * l_ - 0.7034186147 * m_ + 1.7076147010 * s_),
        a: 1.0,
    }
    .into()
}

/// `color-mix(in srgb, a share%, b)`.
pub fn mix_srgb(a: Hsla, b: Hsla, share: f32) -> Hsla {
    let (x, y): (Rgba, Rgba) = (a.into(), b.into());
    Rgba { r: x.r * share + y.r * (1.0 - share), g: x.g * share + y.g * (1.0 - share), b: x.b * share + y.b * (1.0 - share), a: x.a * share + y.a * (1.0 - share) }.into()
}

/// A CSS `oklch()` colour.
pub fn oklch(l: f32, c: f32, hue_degrees: f32) -> Hsla {
    let h = hue_degrees.to_radians();
    from_oklab([l, c * h.cos(), c * h.sin()])
}

/// `color-mix(in oklch, a share%, b)`, near enough: mixed in OKLab.
pub fn mix_oklab(a: Hsla, b: Hsla, share: f32) -> Hsla {
    let (x, y) = (to_oklab(a), to_oklab(b));
    from_oklab([x[0] * share + y[0] * (1.0 - share), x[1] * share + y[1] * (1.0 - share), x[2] * share + y[2] * (1.0 - share)])
}
