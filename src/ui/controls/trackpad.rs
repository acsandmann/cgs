//! An illustrated trackpad that poses fingertips along a swipe. It draws only when its
//! pose changes; callers drive any animation.
use std::cell::Cell;

use objc2::rc::Retained;
use objc2::{AnyThread, DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityImageRole, NSBezierPath, NSColor, NSGradient,
    NSGradientDrawingOptions, NSGraphicsContext, NSView, NSWorkspace,
};

use crate::ui::style::Color;
use crate::ui::view::NativeView;
use crate::ui::{CGPoint, CGRect, CGSize, Ui};

/// The axis a swipe travels along: right or up, unless inverted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackpadAxis {
    Horizontal,
    Vertical,
}

/// A moment of an illustrated swipe.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackpadPose {
    pub axis: TrackpadAxis,
    pub fingers: usize,
    /// Swipe left or down instead.
    pub inverted: bool,
    /// How much of the trackpad the whole swipe crosses, up to `1.0`.
    pub travel: f64,
    /// How much of the swipe is done. The fingers dim as they rest at either end.
    pub progress: f64,
    /// Whether the gesture is on; otherwise its fingers are muted.
    pub enabled: bool,
}
impl Default for TrackpadPose {
    fn default() -> Self {
        Self {
            axis: TrackpadAxis::Horizontal,
            fingers: 3,
            inverted: false,
            travel: 1.0,
            progress: 0.0,
            enabled: true,
        }
    }
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "CgsTrackpadView"]
    #[ivars = Cell<TrackpadPose>]
    struct CgsTrackpadView;
    impl CgsTrackpadView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool { true }

        // Illustrations never intercept their enclosing native control’s clicks.
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _: CGPoint) -> *mut NSView { std::ptr::null_mut() }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            unsafe { let _: () = msg_send![super(self), viewDidChangeEffectiveAppearance]; }
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _: CGRect) { self.draw(); }
    }
);

impl CgsTrackpadView {
    fn draw(&self) {
        let CGSize { width, height } = self.bounds().size;
        let contrast = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldIncreaseContrast();
        let radius = height * 0.1;
        let size = CGSize::new((width - 1.0).max(0.0), (height - 1.0).max(0.0));
        let rect = CGRect::new(CGPoint::new(0.5, 0.5), size);
        let bezel = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, radius, radius);
        // A dark pad stays near black, so that the accent glows against it.
        let (surface, edge) = if Color::is_dark(self) {
            (Color::rgba(0.095, 0.098, 0.112, 1.0), 0.32)
        } else {
            (Color::rgba(1.0, 1.0, 1.0, 1.0), 0.22)
        };
        surface.setFill();
        bezel.fill();
        let edge = if contrast { 0.65 } else { edge };
        Color::label().colorWithAlphaComponent(edge).setStroke();
        bezel.setLineWidth(1.25);
        bezel.stroke();

        let pose = self.ivars().get();
        let count = pose.fingers.clamp(1, 5);
        let tip = width.min(height) * 0.07;
        let middle = (count - 1) as f64 / 2.0;
        let (row, arch) = (middle * tip * 2.6, middle.min(1.0) * tip * 0.8);
        // A unit step along the swipe, and how far the hand reaches to either side of it.
        let sign = if pose.inverted { -1.0 } else { 1.0 };
        let (dx, dy, extent, reach) = match pose.axis {
            TrackpadAxis::Horizontal => (sign, 0.0, width, row),
            TrackpadAxis::Vertical => (0.0, -sign, height, arch / 2.0),
        };
        let progress = pose.progress.clamp(0.0, 1.0);
        let span = (extent - 2.0 * (reach + 2.5 * tip)).max(0.0) * pose.travel.clamp(0.15, 1.0);
        let along = (progress - 0.5) * span;
        let (x, y) = (width / 2.0 + dx * along, height / 2.0 + dy * along);
        // Side by side in a shallow arch, like a hand.
        let tips = (0..count).map(|index| {
            let across = (index as f64 - middle) / middle.max(0.5);
            CGPoint::new(x + across * row, y + (across * across - 0.5) * arch)
        });
        let presence = (progress.min(1.0 - progress) / 0.15).min(1.0);
        let color = if pose.enabled {
            Color::control_accent()
        } else {
            Color::tertiary_label()
        };
        let shade = |alpha| color.colorWithAlphaComponent(color.alphaComponent() * alpha);

        let length = (progress * span).min(tip * 5.0);
        let trail = NSBezierPath::bezierPath();
        for CGPoint { x, y } in tips.clone() {
            let side = tip * 0.8;
            trail.moveToPoint(CGPoint::new(x - dx * length, y - dy * length));
            trail.lineToPoint(CGPoint::new(x - dy * side, y + dx * side));
            trail.lineToPoint(CGPoint::new(x + dy * side, y - dx * side));
            trail.closePath();
        }
        let (tail, head) = (shade(0.0), shade(0.4 * presence));
        // Muted fingers are translucent, so a trail would show through them.
        if pose.enabled
            && length > 0.0
            && let Some(fade) =
                NSGradient::initWithStartingColor_endingColor(NSGradient::alloc(), &tail, &head)
        {
            NSGraphicsContext::saveGraphicsState_class();
            trail.addClip();
            let at = |offset: f64| CGPoint::new(x + dx * offset, y + dy * offset);
            let (from, to) = (at(-reach - length), at(reach));
            fade.drawFromPoint_toPoint_options(from, to, NSGradientDrawingOptions::empty());
            NSGraphicsContext::restoreGraphicsState_class();
        }
        let dots = |radius: f64, lift: f64, color: &NSColor| {
            let dots = NSBezierPath::bezierPath();
            let size = CGSize::new(2.0 * radius, 2.0 * radius);
            for CGPoint { x, y } in tips.clone() {
                let corner = CGPoint::new(x - radius, y - lift - radius);
                dots.appendBezierPathWithOvalInRect(CGRect::new(corner, size));
            }
            color.setFill();
            dots.fill();
        };
        dots(tip * 1.6, 0.0, &shade(0.2 * presence));
        dots(tip, 0.0, &shade(0.5 + 0.5 * presence));
        if pose.enabled {
            // A brighter core and a highlight near the top, like light on glass.
            let glass = |alpha| NSColor::colorWithWhite_alpha(1.0, alpha * (0.4 + 0.6 * presence));
            dots(tip * 0.7, tip * 0.12, &glass(0.16));
            dots(tip * 0.3, tip * 0.38, &glass(0.55));
        }
    }

    fn describe(&self) {
        let pose = self.ivars().get();
        let direction = match (pose.axis, pose.inverted) {
            (TrackpadAxis::Horizontal, false) => "right",
            (TrackpadAxis::Horizontal, true) => "left",
            (TrackpadAxis::Vertical, false) => "up",
            (TrackpadAxis::Vertical, true) => "down",
        };
        let off = if pose.enabled { "" } else { ", off" };
        self.accessibility_label(&format!("{}-finger swipe {direction}{off}", pose.fingers));
    }
}
impl NativeView for CgsTrackpadView {
    fn ns_view(&self) -> &NSView { self }
}

/// A fixed-size trackpad illustrating one swipe gesture. Idle, it does no work.
pub struct TrackpadView(Retained<CgsTrackpadView>);
impl TrackpadView {
    pub fn new(ui: &Ui, size: CGSize) -> Self {
        let this = CgsTrackpadView::alloc(ui.mtm()).set_ivars(Cell::default());
        let native: Retained<CgsTrackpadView> =
            unsafe { msg_send![super(this), initWithFrame: CGRect::new(CGPoint::ZERO, size)] };
        native.setAccessibilityElement(true);
        native.setAccessibilityRole(Some(unsafe { NSAccessibilityImageRole }));
        native.describe();
        native.width(size.width);
        native.height(size.height);
        Self(native)
    }

    pub fn set_pose(&self, pose: TrackpadPose) {
        let old = self.0.ivars().replace(pose);
        if old != pose {
            self.0.setNeedsDisplay(true);
            if (TrackpadPose { progress: pose.progress, ..old }) != pose {
                self.0.describe();
            }
        }
    }
}
impl NativeView for TrackpadView {
    fn ns_view(&self) -> &NSView { &self.0 }
}
