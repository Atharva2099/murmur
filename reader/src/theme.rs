//! The app's own colours and its serif, in this one place. Each colour is 0xRRGGBB, in sRGB;
//! article.css repeats them for the web view, and a test holds the two together.

use block2::RcBlock;
use objc2::rc::Retained;
use objc2_app_kit::*;
use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize, NSString};
use std::ptr::NonNull;

/// One appearance's colours. The link, block and mark-ink are only the article's.
#[derive(Clone, Copy)]
#[cfg_attr(not(test), allow(dead_code))]
pub struct Palette {
    /// The article card, the library's cards and the bar.
    pub paper: u32,
    pub ink: u32,
    pub head: u32,
    pub quiet: u32,
    pub link: u32,
    /// The window: around pages and behind the contents.
    pub ground: u32,
    /// Code and the like, a step between paper and ground.
    pub block: u32,
    pub mark: u32,
    pub mark_ink: u32,
    pub button: u32,
    pub button_ink: u32,
    pub line: u32,
    /// Progress and the current section's mark, never small text.
    pub accent: u32,
    pub error: u32,
    /// What floats over a page (the bar, the section strip and list, the notice) and its edge.
    pub raised: u32,
    pub edge: u32,
    /// The home page: its ground, words and quiet words.
    pub home: u32,
    pub home_ink: u32,
    pub home_quiet: u32,
    pub home_accent: u32,
}

pub const DARK: Palette = Palette { paper: 0x1F2434, ink: 0xDAD7CD, head: 0xF3EEDF, quiet: 0x9CA0B2, link: 0xF0BC5A, ground: 0x171B28, block: 0x1B202E, mark: 0x6A5120, mark_ink: 0xFFF3D2, button: 0xE9A92E, button_ink: 0x1B1D26, line: 0x343B52, accent: 0xE9A92E, error: 0xFF6961, raised: 0x2A3148, edge: 0x465073, home: 0x000000, home_ink: 0xC9C6BD, home_quiet: 0x8A8EA0, home_accent: 0xE9A92E };
pub const LIGHT: Palette = Palette { paper: 0xFBF7EC, ink: 0x2A2C3A, head: 0x1B2136, quiet: 0x5E5F6E, link: 0x34498A, ground: 0xE9E2D0, block: 0xF2EDDE, mark: 0xFAD978, mark_ink: 0x1B1D26, button: 0x2E3852, button_ink: 0xFBF7EC, line: 0xDCD3BE, accent: 0xC07F12, error: 0xB3241B, raised: 0xFBF7EC, edge: 0xDCD3BE, home: 0xE9E2D0, home_ink: 0x2A2C3A, home_quiet: 0x5E5F6E, home_accent: 0x8A5A08 };
// With Increase Contrast: every text at 7:1 or more, and lines that can be seen.
pub const DARK_HIGH: Palette = Palette { ink: 0xEDEBE4, head: 0xFFFFFF, mark_ink: 0xFFFFFF, quiet: 0xC3C6D4, line: 0x767E9C, edge: 0x767E9C, error: 0xFF9C96, home_ink: 0xEDEBE4, home_quiet: 0xC3C6D4, ..DARK };
pub const LIGHT_HIGH: Palette = Palette { ink: 0x14151F, head: 0x0B0F1F, quiet: 0x3A3B47, link: 0x22346E, line: 0x7D745C, edge: 0x7D745C, accent: 0x8A5A08, error: 0x8C140D, home_ink: 0x14151F, home_quiet: 0x3A3B47, ..LIGHT };

pub const fn pick(dark: bool, high: bool) -> &'static Palette {
    match (dark, high) {
        (false, false) => &LIGHT,
        (false, true) => &LIGHT_HIGH,
        (true, false) => &DARK,
        (true, true) => &DARK_HIGH,
    }
}

/// What a generated article cover may be: muted, and each one white words read on.
pub const COVERS: [u32; 6] = [0x2E3852, 0x56695A, 0x8A5A34, 0x6E4A52, 0x4C5770, 0x7A6A3E];

pub fn rgb(c: u32) -> [u8; 3] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

/// A colour that stays as it is in any appearance.
pub fn colour(c: u32) -> Retained<NSColor> {
    faded(c, 1.0)
}

fn faded(c: u32, alpha: f64) -> Retained<NSColor> {
    let [r, g, b] = rgb(c).map(|v| f64::from(v) / 255.0);
    NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, alpha)
}

/// Whether an appearance is dark, and whether it is one of Increase Contrast's.
pub fn kind(appearance: &NSAppearance) -> (bool, bool) {
    let names = unsafe { [NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSAppearanceNameAccessibilityHighContrastAqua, NSAppearanceNameAccessibilityHighContrastDarkAqua] };
    let found = appearance.bestMatchFromAppearancesWithNames(&NSArray::from_slice(&names));
    let at = found.and_then(|f| names.iter().position(|n| **n == *f)).unwrap_or(0);
    (at % 2 == 1, at >= 2)
}

/// A colour that follows the appearance it is drawn in, live.
pub fn dynamic(role: fn(&Palette) -> u32, alpha: f64) -> Retained<NSColor> {
    let provider = RcBlock::new(move |appearance: NonNull<NSAppearance>| {
        let (dark, high) = kind(unsafe { appearance.as_ref() });
        // Autoreleased, as the provider of a colour is expected to answer.
        NonNull::new(Retained::autorelease_return(faded(role(pick(dark, high)), alpha))).expect("a colour")
    });
    unsafe { NSColor::colorWithName_dynamicProvider(None, &provider) }
}

macro_rules! roles {
    ($($name:ident),*) => {
        $(pub fn $name() -> Retained<NSColor> {
            dynamic(|p| p.$name, 1.0)
        })*
    };
}
roles!(home, home_ink, home_quiet, home_accent, ink, head, quiet, ground, line, button, button_ink, accent, error, edge);

/// Relative luminance, as WCAG measures it.
pub fn light_of(c: u32) -> f64 {
    let [r, g, b] = rgb(c).map(|v| {
        let v = f64::from(v) / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// The contrast of two colours, from 1 to 21.
pub fn ratio(a: u32, b: u32) -> f64 {
    let (a, b) = (light_of(a) + 0.05, light_of(b) + 0.05);
    a.max(b) / a.min(b)
}

/// The 1 px edge of what floats over a page, in the dark: in light the blur already sets it off.
pub fn outline(view: &NSView, bounds: NSRect, radius: f64) {
    if kind(&view.effectiveAppearance()).0 {
        edge().setStroke();
        let inside = NSRect::new(NSPoint::new(bounds.origin.x + 0.5, bounds.origin.y + 0.5), NSSize::new(bounds.size.width - 1.0, bounds.size.height - 1.0));
        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(inside, radius - 0.5, radius - 0.5).stroke();
    }
}

/// The font of titles: Charter, which comes with macOS.
pub fn serif(size: f64) -> Retained<NSFont> {
    let named = |name: &str| NSFont::fontWithName_size(&NSString::from_str(name), size);
    named("Charter-Bold").or_else(|| named("Georgia-Bold")).unwrap_or_else(|| NSFont::boldSystemFontOfSize(size))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// As WCAG measures it.
    pub fn contrast(a: u32, b: u32) -> f64 {
        let light = |c: u32| {
            let [r, g, b] = rgb(c).map(|v| {
                let v = f64::from(v) / 255.0;
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
        };
        light(a).max(light(b)) / light(a).min(light(b))
    }

    #[test]
    fn every_text_reads() {
        for (dark, high) in [(false, false), (false, true), (true, false), (true, true)] {
            let p = pick(dark, high);
            let least = if high { 7.0 } else { 4.5 };
            for back in [p.paper, p.ground, p.block, p.raised] {
                for (name, text, need) in [("ink", p.ink, 7.0), ("head", p.head, 7.0), ("quiet", p.quiet, least), ("link", p.link, least), ("error", p.error, 4.5)] {
                    assert!(contrast(text, back) >= need, "{dark} {high} {name} on {back:06X}: {:.2}", contrast(text, back));
                }
            }
            for (name, text, need) in [("head", p.head, 7.0), ("home ink", p.home_ink, 7.0), ("home quiet", p.home_quiet, least.min(if high { 7.0 } else { 4.5 })), ("accent", p.home_accent, 3.0)] {
                assert!(contrast(text, p.home) >= need, "{dark} {high} {name} on the home ground: {:.2}", contrast(text, p.home));
            }
            // In the dark the home page is true black, and what is raised stands off it.
            assert!(!dark || (p.home == 0 && p.paper != p.home && p.raised != p.home));
            assert!(contrast(p.mark_ink, p.mark) >= least && contrast(p.button_ink, p.button) >= 7.0, "{dark} {high}");
            // In the dark, what floats stands off the page by its own colour and an edge.
            assert!(!dark || (p.raised != p.paper && contrast(p.edge, p.paper) > 1.8));
            // Progress is a shape, not words.
            assert!(contrast(p.accent, p.paper) >= 3.0, "{dark} {high} {:.2}", contrast(p.accent, p.paper));
        }
        assert!(COVERS.iter().all(|&c| contrast(0xFFFFFF, c) >= 4.5));
        // Stronger lines with Increase Contrast.
        for dark in [false, true] {
            let at = |high| contrast(pick(dark, high).line, pick(dark, high).paper);
            assert!(at(true) >= 3.0 && at(true) > at(false));
        }
    }

    #[test]
    fn each_appearance_has_its_own() {
        assert_eq!((pick(true, false).paper, pick(false, false).paper, pick(true, true).paper), (0x1F2434, 0xFBF7EC, 0x1F2434));
        for (name, dark, high) in unsafe { [(NSAppearanceNameAqua, false, false), (NSAppearanceNameDarkAqua, true, false)] } {
            assert_eq!(kind(&NSAppearance::appearanceNamed(name).unwrap()), (dark, high));
        }
    }

    #[test]
    fn the_article_page_has_the_same_colours() {
        let css = include_str!("article.css");
        let blocks: Vec<&str> = css.split(":root {").skip(1).map(|b| b.split('}').next().unwrap()).collect();
        assert_eq!(blocks.len(), 4);
        for (block, p) in blocks.iter().zip([&LIGHT, &DARK, &LIGHT_HIGH, &DARK_HIGH]) {
            let pairs = [("ground", p.ground), ("side", p.ground), ("paper", p.paper), ("ink", p.ink), ("head", p.head), ("soft", p.quiet), ("line", p.line), ("block", p.block), ("link", p.link), ("mark", p.mark), ("mark-ink", p.mark_ink)];
            for (name, c) in pairs {
                let want = format!("--{name}: #{c:06x};");
                assert!(block.to_lowercase().contains(&want), "{want} in {block}");
            }
        }
    }
}
