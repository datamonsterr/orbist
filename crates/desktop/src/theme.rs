use gpui::{Hsla, rgb, rgba};

macro_rules! tokens {
    ($($name:ident = $value:literal),* $(,)?) => {
        $(
            #[must_use]
            pub fn $name() -> Hsla {
                rgb($value).into()
            }
        )*
    };
}

macro_rules! veils {
    ($($name:ident = $value:literal),* $(,)?) => {
        $(
            #[must_use]
            pub fn $name() -> Hsla {
                rgba($value).into()
            }
        )*
    };
}

tokens! {
    void = 0x0005_070d,
    surface = 0x000a_0e18,
    raised = 0x000f_1424,
    hover = 0x0016_1c30,
    text = 0x00e9_eef8,
    muted = 0x0098_a4bd,
    quiet = 0x007a_86a0,
    idle = 0x005d_6884,
    accent = 0x007f_dcff,
    core = 0x00e9_f8ff,
    ember = 0x00ff_a257,
    lava = 0x00ff_6b52,
    violet = 0x00b9_9cff,
}

veils! {
    hairline = 0x96b4_ff1f,
    hairline_strong = 0x96b4_ff3d,
    hairline_faint = 0x96b4_ff1a,
    ring_front = 0x96b4_ff38,
    accent_wash = 0x7fdc_ff12,
    accent_fill = 0x7fdc_ff1f,
    accent_glow = 0x7fdc_ff59,
    accent_halo = 0x7fdc_ff0b,
    ember_glow = 0xff94_4242,
    composer = 0x0a0e_18b3,
    scrim = 0x0507_0dc4,
    danger_edge = 0xff6b_5266,
    clear = 0x0000_0000,
}

pub const SANS: &str = "Space Grotesk";
pub const MONO: &str = "JetBrains Mono";
