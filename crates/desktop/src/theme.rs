use std::cell::Cell;

use gpui::{Hsla, rgb, rgba};

use crate::sources::THEMES;

thread_local! {
    static LIGHT: Cell<bool> = const { Cell::new(false) };
}

pub const SYSTEM: usize = THEMES.len() - 1;

pub fn set_light(light: bool) {
    LIGHT.set(light);
}

#[must_use]
pub fn is_light() -> bool {
    LIGHT.get()
}

#[must_use]
pub fn light_for(theme: usize, system_light: bool) -> bool {
    theme == 1 || theme == SYSTEM && system_light
}

macro_rules! tokens {
    ($($name:ident = $dark:literal / $light:literal),* $(,)?) => {
        $(
            #[must_use]
            pub fn $name() -> Hsla {
                rgb(if is_light() { $light } else { $dark }).into()
            }
        )*
    };
}

macro_rules! veils {
    ($($name:ident = $dark:literal / $light:literal),* $(,)?) => {
        $(
            #[must_use]
            pub fn $name() -> Hsla {
                rgba(if is_light() { $light } else { $dark }).into()
            }
        )*
    };
}

tokens! {
    void = 0x0005_070d / 0x00f2_f5fb,
    surface = 0x000a_0e18 / 0x00e9_eef8,
    raised = 0x000f_1424 / 0x00ff_ffff,
    hover = 0x0016_1c30 / 0x00e1_e8f4,
    text = 0x00e9_eef8 / 0x0014_1b2d,
    muted = 0x0098_a4bd / 0x003a_4560,
    quiet = 0x007a_86a0 / 0x0055_617c,
    idle = 0x005d_6884 / 0x005f_6b85,
    track = 0x0016_1c30 / 0x0076_829c,
    accent = 0x007f_dcff / 0x001a_6f95,
    core = 0x00e9_f8ff / 0x000b_4f73,
    ember = 0x00ff_a257 / 0x00a8_5410,
    lava = 0x00ff_6b52 / 0x00bd_3620,
    violet = 0x00b9_9cff / 0x006a_4cc0,
}

veils! {
    hairline = 0x96b4_ff1f / 0x3c50_8033,
    hairline_strong = 0x96b4_ff3d / 0x3c50_8059,
    hairline_faint = 0x96b4_ff1a / 0x3c50_8029,
    ring_front = 0x96b4_ff38 / 0x3c50_8052,
    accent_wash = 0x7fdc_ff12 / 0x2b8f_c01a,
    accent_fill = 0x7fdc_ff1f / 0x2b8f_c02e,
    accent_glow = 0x7fdc_ff59 / 0x2b8f_c066,
    accent_halo = 0x7fdc_ff0b / 0x2b8f_c012,
    ember_glow = 0xff94_4242 / 0xa854_1042,
    composer = 0x0a0e_18b3 / 0xffff_ffcc,
    scrim = 0x0507_0dc4 / 0xe1e8_f4cc,
    danger_edge = 0xff6b_5266 / 0xbd36_2066,
    edge = 0x96b4_ff3d / 0x7682_9cff,
    queued = 0x7fdc_ff80 / 0x1a6f_95d9,
    clear = 0x0000_0000 / 0x0000_0000,
}

pub const SANS: &str = "Space Grotesk";
pub const MONO: &str = "JetBrains Mono";
