//! Whether what is behind some text is light or dark, and the text color
//! that reads on it

/// The backdrop luminance at which black and white text contrast equally.
const EVEN: f64 = 0.179;

/// How far past [`EVEN`] a backdrop's luminance has to go to change its
/// shade, so a backdrop near it doesn't flip the text back and forth.
const HYSTERESIS: f64 = 0.03;

/// How light a backdrop is, as far as the text on it goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shade {
    /// Dark text reads on it.
    Light,
    /// Light text reads on it.
    Dark,
}

impl Shade {
    /// The shade of a backdrop of relative `luminance` (0 to 1), which was
    /// `previous` before.
    pub fn of(luminance: f64, previous: Option<Shade>) -> Shade {
        let threshold = match previous {
            None => EVEN,
            Some(Shade::Light) => EVEN - HYSTERESIS,
            Some(Shade::Dark) => EVEN + HYSTERESIS,
        };
        if luminance < threshold {
            Shade::Dark
        } else {
            Shade::Light
        }
    }

    /// The color for text on this shade: `preferred` (0xRRGGBBAA) if it
    /// reads there, else black or white.
    pub fn text(self, preferred: u32) -> u32 {
        let light = relative_luminance(preferred) >= EVEN;
        match (self, light) {
            (Shade::Light, false) | (Shade::Dark, true) => preferred,
            (Shade::Light, true) => 0x000000FF,
            (Shade::Dark, false) => 0xFFFFFFFF,
        }
    }
}

/// The relative luminance (0 to 1) of an sRGB color, as WCAG defines it.
pub fn luminance(r: u8, g: u8, b: u8) -> f64 {
    let linear = |c: u8| {
        let c = c as f64 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

/// The relative luminance of `rgba` (0xRRGGBBAA), its alpha left out.
fn relative_luminance(rgba: u32) -> f64 {
    let [r, g, b, _] = rgba.to_be_bytes();
    luminance(r, g, b)
}

#[cfg(test)]
mod tests {
    use super::{luminance, Shade};

    #[test]
    fn a_dark_terminal_is_dark_and_white_paper_light() {
        assert_eq!(Shade::of(luminance(0x1a, 0x1a, 0x24), None), Shade::Dark);
        assert_eq!(Shade::of(luminance(0xff, 0xff, 0xff), None), Shade::Light);
    }

    #[test]
    fn the_shade_holds_near_the_even_point() {
        let near = 0.19;
        assert_eq!(Shade::of(near, None), Shade::Light);
        assert_eq!(Shade::of(near, Some(Shade::Dark)), Shade::Dark);
        assert_eq!(Shade::of(0.16, Some(Shade::Light)), Shade::Light);
        assert_eq!(Shade::of(0.10, Some(Shade::Light)), Shade::Dark);
        assert_eq!(Shade::of(0.25, Some(Shade::Dark)), Shade::Light);
    }

    #[test]
    fn the_preferred_color_stays_where_it_reads() {
        let black = 0x000000FF;
        let gray = 0x202020FF;
        let white = 0xFFFFFFFF;
        assert_eq!(Shade::Light.text(gray), gray);
        assert_eq!(Shade::Dark.text(gray), white);
        assert_eq!(Shade::Dark.text(0xEEEEEEFF), 0xEEEEEEFF);
        assert_eq!(Shade::Light.text(0xEEEEEEFF), black);
    }
}
