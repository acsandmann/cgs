use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::{ClassType, msg_send};
use objc2_app_kit::*;
use objc2_foundation::{NSArray, NSString};

pub struct Font;
impl Font {
    pub fn body() -> Retained<NSFont> { NSFont::systemFontOfSize(NSFont::systemFontSize()) }

    pub fn body_emphasized() -> Retained<NSFont> {
        NSFont::boldSystemFontOfSize(NSFont::systemFontSize())
    }

    pub fn caption() -> Retained<NSFont> { NSFont::systemFontOfSize(NSFont::smallSystemFontSize()) }

    /// A caption that marks the chosen item, such as a selected thumbnail's name.
    pub fn caption_emphasized() -> Retained<NSFont> {
        NSFont::systemFontOfSize_weight(NSFont::smallSystemFontSize(), unsafe {
            NSFontWeightSemibold
        })
    }

    /// The name of an inspected item, between a page title and a section title.
    pub fn title3() -> Retained<NSFont> {
        NSFont::systemFontOfSize_weight(15.0, unsafe { NSFontWeightSemibold })
    }

    pub fn title() -> Retained<NSFont> {
        NSFont::systemFontOfSize_weight(20.0, unsafe { NSFontWeightSemibold })
    }

    pub fn section_title() -> Retained<NSFont> {
        NSFont::systemFontOfSize_weight(NSFont::systemFontSize(), unsafe { NSFontWeightSemibold })
    }

    pub fn subsection_title() -> Retained<NSFont> {
        NSFont::systemFontOfSize_weight(NSFont::smallSystemFontSize(), unsafe {
            NSFontWeightSemibold
        })
    }

    pub fn monospaced() -> Retained<NSFont> {
        NSFont::monospacedSystemFontOfSize_weight(NSFont::systemFontSize(), unsafe {
            NSFontWeightRegular
        })
    }
}
pub struct Color;
impl Color {
    /// Whether `view` draws in a dark appearance, including its high-contrast variant.
    pub fn is_dark(view: &NSView) -> bool { Self::is_dark_in(&view.effectiveAppearance()) }

    fn is_dark_in(appearance: &NSAppearance) -> bool {
        let names = NSArray::from_slice(&[
            unsafe { NSAppearanceNameAqua },
            unsafe { NSAppearanceNameDarkAqua },
        ]);
        appearance
            .bestMatchFromAppearancesWithNames(&names)
            .is_some_and(|name| &*name == unsafe { NSAppearanceNameDarkAqua })
    }

    /// The detail pane, which sits below the sidebar and its cards.
    pub(crate) fn settings_background_for(dark: bool) -> Retained<NSColor> {
        if dark {
            Self::rgba(0.078, 0.082, 0.092, 1.0)
        } else {
            Self::rgba(0.980, 0.980, 0.982, 1.0)
        }
    }

    pub(crate) fn settings_sidebar(dark: bool) -> Retained<NSColor> {
        if dark {
            Self::rgba(0.106, 0.110, 0.122, 1.0)
        } else {
            Self::rgba(1.0, 1.0, 1.0, 1.0)
        }
    }

    /// A group of settings, and a window shown on a stage in the dark appearance.
    pub fn settings_card(dark: bool) -> Retained<NSColor> {
        if dark {
            Self::rgba(0.110, 0.114, 0.126, 1.0)
        } else {
            Self::rgba(0.955, 0.956, 0.960, 1.0)
        }
    }

    pub(crate) fn settings_card_border(dark: bool) -> Retained<NSColor> {
        if dark {
            Self::rgba(1.0, 1.0, 1.0, 0.075)
        } else {
            Self::rgba(0.0, 0.0, 0.0, 0.065)
        }
    }

    /// The well behind a live preview.
    pub fn settings_stage(dark: bool) -> Retained<NSColor> {
        if dark {
            Self::rgba(0.062, 0.065, 0.076, 1.0)
        } else {
            Self::rgba(0.955, 0.956, 0.960, 1.0)
        }
    }

    /// A selected row; hovering shows a fainter version of it.
    pub(crate) fn settings_highlight(dark: bool) -> Retained<NSColor> {
        if dark {
            Self::rgba(1.0, 1.0, 1.0, 0.09)
        } else {
            Self::rgba(0.0, 0.0, 0.0, 0.045)
        }
    }

    pub fn label() -> Retained<NSColor> { NSColor::labelColor() }

    pub fn secondary_label() -> Retained<NSColor> { NSColor::secondaryLabelColor() }

    pub fn tertiary_label() -> Retained<NSColor> { NSColor::tertiaryLabelColor() }

    pub fn separator() -> Retained<NSColor> { NSColor::separatorColor() }

    pub fn control_accent() -> Retained<NSColor> { NSColor::controlAccentColor() }

    pub fn window_background() -> Retained<NSColor> { NSColor::windowBackgroundColor() }

    fn dynamic(make: impl Fn(bool) -> Retained<NSColor> + 'static) -> Retained<NSColor> {
        let provider = RcBlock::new(move |appearance: NonNull<NSAppearance>| {
            let dark = Self::is_dark_in(unsafe { appearance.as_ref() });
            Retained::autorelease_ptr(make(dark))
        });
        // The typed binding needs an objc2-app-kit feature nothing else here uses.
        unsafe {
            msg_send![NSColor::class(), colorWithName: None::<&NSString>, dynamicProvider: &*provider]
        }
    }

    fn dynamic_fill(alpha: f64) -> Retained<NSColor> {
        Self::dynamic(move |dark| {
            NSColor::colorWithWhite_alpha(if dark { 1.0 } else { 0.0 }, alpha)
        })
    }

    /// Detail-pane background for settings windows, following the appearance it draws in.
    pub fn settings_background() -> Retained<NSColor> {
        Self::dynamic(Self::settings_background_for)
    }

    pub fn system_fill() -> Retained<NSColor> {
        if objc2::available!(macos = 14.0) {
            NSColor::systemFillColor()
        } else {
            Self::dynamic_fill(0.10)
        }
    }

    pub fn secondary_system_fill() -> Retained<NSColor> {
        if objc2::available!(macos = 14.0) {
            NSColor::secondarySystemFillColor()
        } else {
            Self::dynamic_fill(0.08)
        }
    }

    pub fn tertiary_system_fill() -> Retained<NSColor> {
        if objc2::available!(macos = 14.0) {
            NSColor::tertiarySystemFillColor()
        } else {
            Self::dynamic_fill(0.05)
        }
    }

    pub fn quaternary_system_fill() -> Retained<NSColor> {
        if objc2::available!(macos = 14.0) {
            NSColor::quaternarySystemFillColor()
        } else {
            Self::dynamic_fill(0.03)
        }
    }

    pub fn under_page_background() -> Retained<NSColor> { NSColor::underPageBackgroundColor() }

    pub fn rgba(r: f64, g: f64, b: f64, a: f64) -> Retained<NSColor> {
        NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semantic_fills_and_dynamic_fallback_resolve_for_light_and_dark() {
        let _ = (
            Color::system_fill(),
            Color::secondary_system_fill(),
            Color::tertiary_system_fill(),
            Color::quaternary_system_fill(),
        );
        let fill = Color::dynamic_fill(0.05);
        for (name, expected_white) in [
            (unsafe { NSAppearanceNameAqua }, 0.0),
            (unsafe { NSAppearanceNameDarkAqua }, 1.0),
        ] {
            let appearance = NSAppearance::appearanceNamed(name).unwrap();
            let resolved = std::rc::Rc::new(std::cell::Cell::new((0.0, 0.0)));
            let out = resolved.clone();
            let fill_ref = fill.clone();
            appearance.performAsCurrentDrawingAppearance(&RcBlock::new(move || {
                let srgb = fill_ref
                    .colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())
                    .unwrap();
                out.set((srgb.redComponent(), srgb.alphaComponent()));
            }));
            let (white, alpha) = resolved.get();
            assert!((white - expected_white).abs() < 1e-6);
            assert!((alpha - 0.05).abs() < 1e-6);
        }
    }
}
