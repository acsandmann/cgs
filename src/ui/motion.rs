//! Short, interruptible feedback. AppKit owns layout and hit testing throughout.
use objc2::rc::Retained;
use objc2_app_kit::{NSAnimationContext, NSView, NSWorkspace};
use objc2_foundation::{NSNumber, ns_string};
use objc2_quartz_core::{
    CABasicAnimation, CALayer, CAMediaTiming, CAMediaTimingFunction, CATransaction,
};

pub(crate) const QUICK: f64 = 0.10;
pub(crate) const STANDARD: f64 = 0.20;

pub(crate) fn enabled(view: &NSView) -> bool {
    view.window().is_some_and(|window| window.isVisible())
        && !view.isHiddenOrHasHiddenAncestor()
        && !view.inLiveResize()
        && !NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

fn easing() -> Retained<CAMediaTimingFunction> {
    CAMediaTimingFunction::functionWithControlPoints(0.20, 0.0, 0.20, 1.0)
}

pub(crate) fn configure(context: &NSAnimationContext, duration: f64) {
    context.setDuration(duration);
    if duration > 0.0 {
        context.setTimingFunction(Some(&easing()));
    }
}

/// Animate only the presentation. The caller has already committed the final opacity.
fn fade(layer: &CALayer, from: f32, duration: f64) {
    let key = ns_string!("cgs.fade");
    if duration == 0.0 || from == layer.opacity() {
        layer.removeAnimationForKey(key);
        return;
    }
    let animation = CABasicAnimation::animationWithKeyPath(Some(ns_string!("opacity")));
    unsafe { animation.setFromValue(Some(&NSNumber::new_f32(from))) };
    animation.setDuration(duration);
    animation.setTimingFunction(Some(&easing()));
    layer.addAnimation_forKey(&animation, Some(key));
}

pub(crate) fn appear(view: &NSView, fraction: f32, duration: f64) {
    if let Some(layer) = view.layer() {
        fade(
            &layer,
            fraction * layer.opacity(),
            if enabled(view) { duration } else { 0.0 },
        );
    }
}

/// Update a CGS-owned highlight without changing layout or view visibility.
pub(crate) fn set_opacity(view: &NSView, layer: &CALayer, opacity: f32) {
    if layer.opacity() == opacity {
        return;
    }
    // Resume from the displayed opacity if the pointer reverses mid-fade.
    let animate = enabled(view);
    let from = if animate {
        unsafe { layer.presentationLayer() }.as_deref().unwrap_or(layer).opacity()
    } else {
        opacity
    };
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    layer.setOpacity(opacity);
    fade(layer, from, QUICK);
    CATransaction::commit();
}
