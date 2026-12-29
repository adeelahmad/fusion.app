//! Fusion's own colors and letters (docs/STYLE_GUIDE.md), in light and dark, at the size the owner reads best.

use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2_core_foundation::CGFloat;
use objc2_ui_kit::{UIColor, UIFont, UIFontMetrics, UITraitCollection, UIUserInterfaceStyle};

fn plain(rgb: u32) -> Retained<UIColor> {
    let part = |shift: u32| CGFloat::from((rgb >> shift) & 0xff) / 255.0;
    UIColor::colorWithRed_green_blue_alpha(part(16), part(8), part(0), 1.0)
}

fn color(light: u32, dark: u32) -> Retained<UIColor> {
    let (light, dark) = (plain(light), plain(dark));
    let pick = RcBlock::new(move |t: NonNull<UITraitCollection>| {
        // SAFETY: UIKit passes a valid trait collection, for the length of this call
        let style = unsafe { t.as_ref().userInterfaceStyle() };
        // (the block keeps both, so what's pointed at outlives the call)
        NonNull::from(if style == UIUserInterfaceStyle::Dark {
            &*dark
        } else {
            &*light
        })
    });
    // SAFETY: the block gives a valid color each time
    unsafe { UIColor::colorWithDynamicProvider(&pick) }
}

pub fn page() -> Retained<UIColor> {
    color(0xF8F8F8, 0x161616)
}
pub fn surface() -> Retained<UIColor> {
    color(0xFFFFFF, 0x1F1F1F)
}
pub fn ink() -> Retained<UIColor> {
    color(0x131313, 0xF1F1F1)
}
pub fn quiet() -> Retained<UIColor> {
    color(0x505050, 0xB4B4B4)
}
pub fn line() -> Retained<UIColor> {
    color(0xE1E1E1, 0x363636)
}
/// Around a box to type in: seen well enough by anyone (WCAG's 3:1).
pub fn edge() -> Retained<UIColor> {
    color(0x8A8A8A, 0x8A8A8A)
}
pub fn accent() -> Retained<UIColor> {
    color(0x3B63FB, 0x5B82FF)
}
/// A main button's ground: white on it reads well in both.
pub fn main() -> Retained<UIColor> {
    color(0x274DEA, 0x3B63FB)
}
pub fn good() -> Retained<UIColor> {
    color(0x05834E, 0x44C98E)
}
pub fn chip() -> Retained<UIColor> {
    color(0xE9E9E9, 0x2E2E2E)
}
/// Something to tap on the keyboard's own ground.
pub fn tile() -> Retained<UIColor> {
    color(0xFFFFFF, 0x4A4A4D)
}
pub fn source() -> Retained<UIColor> {
    color(0xEBEFFF, 0x243054)
}
pub fn source_ink() -> Retained<UIColor> {
    color(0x274DEA, 0x8AA6FF)
}
pub fn hit() -> Retained<UIColor> {
    color(0xFFE58A, 0x6B5600)
}
pub fn white() -> Retained<UIColor> {
    UIColor::whiteColor()
}

pub const REGULAR: CGFloat = 0.0;
pub const SEMIBOLD: CGFloat = 0.3;
pub const HEAVY: CGFloat = 0.56;

/// The system's letters at this size, larger or smaller as the owner set text to be.
pub fn font(size: CGFloat, weight: CGFloat) -> Retained<UIFont> {
    UIFontMetrics::defaultMetrics()
        .scaledFontForFont(&UIFont::systemFontOfSize_weight(size, weight))
}
