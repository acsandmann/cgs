//! Short, interruptible feedback. AppKit owns layout and hit testing throughout.
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use objc2::rc::Retained;
use objc2_app_kit::{NSAnimationContext, NSView, NSWorkspace};
use objc2_foundation::{NSNumber, NSString, NSRunLoop, NSRunLoopCommonModes, NSTimer, ns_string};
use objc2_quartz_core::{
    CABasicAnimation, CALayer, CAMediaTiming, CAMediaTimingFunction, CATransaction,
};

#[allow(deprecated)]
use objc2_quartz_core::{
    CATransform3D, CATransform3DIdentity, CATransform3DMakeScale, CATransform3DMakeTranslation,
};

use crate::ui::{CGPoint, Ui};
use crate::ui::bridge::ActionTarget;

pub(crate) const QUICK: f64 = 0.12;
pub(crate) const STANDARD: f64 = 0.20;

pub fn reduce_motion() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

pub fn view_visible(view: &NSView) -> bool {
    view.window().is_some_and(|window| window.isVisible()) && !view.isHiddenOrHasHiddenAncestor()
}

pub fn display_refresh_rate(view: &NSView) -> f64 {
    view.window()
        .and_then(|window| window.screen())
        .map(|screen| screen.maximumFramesPerSecond())
        .filter(|&rate| rate > 0)
        .unwrap_or(60) as f64
}

pub(crate) fn enabled(view: &NSView) -> bool {
    view_visible(view) && !view.inLiveResize() && !reduce_motion()
}

pub(crate) fn easing() -> Retained<CAMediaTimingFunction> {
    CAMediaTimingFunction::functionWithControlPoints(0.22, 1.0, 0.36, 1.0)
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
    let animate = enabled(view);
    if layer.opacity() == opacity {
        if !animate {
            layer.removeAnimationForKey(ns_string!("cgs.fade"));
        }
        return;
    }
    // Resume from the displayed opacity if the pointer reverses mid-fade.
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

pub(crate) fn settle(view: &NSView, from_opacity: f32, offset: CGPoint, duration: f64) {
    if let Some(layer) = view.layer() {
        let eff = if enabled(view) { duration } else { 0.0 };
        fade(&layer, from_opacity * layer.opacity(), eff);
        slide_layer(view, &layer, offset, duration);
    }
}

fn animate_value(
    layer: &CALayer,
    path: &NSString,
    key: &NSString,
    from: f64,
    to: f64,
    duration: f64,
    autoreverses: bool,
) {
    if duration <= 0.0 || from == to {
        layer.removeAnimationForKey(key);
        return;
    }
    let animation = CABasicAnimation::animationWithKeyPath(Some(path));
    unsafe {
        animation.setFromValue(Some(&NSNumber::new_f64(from)));
        animation.setToValue(Some(&NSNumber::new_f64(to)));
    }
    animation.setAutoreverses(autoreverses);
    animation.setDuration(duration);
    animation.setTimingFunction(Some(&easing()));
    layer.addAnimation_forKey(&animation, Some(key));
}

fn translate(
    layer: &CALayer,
    from: CGPoint,
    to: CGPoint,
    duration: f64,
    keys: [&NSString; 2],
) {
    animate_value(
        layer, ns_string!("transform.translation.x"), keys[0], from.x, to.x, duration, false,
    );
    animate_value(
        layer, ns_string!("transform.translation.y"), keys[1], from.y, to.y, duration, false,
    );
}

pub(crate) fn slide_layer(view: &NSView, layer: &CALayer, offset: CGPoint, duration: f64) {
    translate(
        layer, offset, CGPoint::ZERO, if enabled(view) { duration } else { 0.0 },
        [ns_string!("cgs.slide.x"), ns_string!("cgs.slide.y")],
    );
}

fn displayed_transform(layer: &CALayer, duration: f64) -> CATransform3D {
    if duration > 0.0 && let Some(live) = unsafe { layer.presentationLayer() } {
        return live.transform();
    }
    layer.transform()
}

pub(crate) fn nudge(view: &NSView, layer: &CALayer, offset: CGPoint, duration: f64) {
    let duration = if enabled(view) { duration } else { 0.0 };
    let from = displayed_transform(layer, duration);
    #[allow(deprecated)]
    let target = if offset == CGPoint::ZERO {
        unsafe { CATransform3DIdentity }
    } else {
        CATransform3DMakeTranslation(offset.x, offset.y, 0.0)
    };
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    layer.setTransform(target);
    translate(
        layer, CGPoint::new(from.m41, from.m42), offset, duration,
        [ns_string!("cgs.nudge.x"), ns_string!("cgs.nudge.y")],
    );
    CATransaction::commit();
}

pub(crate) fn set_scale(view: &NSView, layer: &CALayer, scale: f64, duration: f64) {
    let duration = if enabled(view) { duration } else { 0.0 };
    let from = displayed_transform(layer, duration).m11;
    #[allow(deprecated)]
    let target = if scale == 1.0 {
        unsafe { CATransform3DIdentity }
    } else {
        CATransform3DMakeScale(scale, scale, 1.0)
    };
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    layer.setTransform(target);
    animate_value(
        layer, ns_string!("transform.scale"), ns_string!("cgs.scale"), from, scale, duration, false,
    );
    CATransaction::commit();
}

pub(crate) fn pop(view: &NSView, layer: &CALayer, peak: f64, duration: f64) {
    let duration = if enabled(view) { duration / 2.0 } else { 0.0 };
    animate_value(
        layer, ns_string!("transform.scale"), ns_string!("cgs.pop"), 1.0, peak, duration, true,
    );
}

pub(crate) fn animate_border_width(view: &NSView, layer: &CALayer, width: f64, duration: f64) {
    let from = if enabled(view) {
        unsafe { layer.presentationLayer() }.as_deref().unwrap_or(layer).borderWidth()
    } else {
        width
    };
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    layer.setBorderWidth(width);
    animate_value(
        layer, ns_string!("borderWidth"), ns_string!("cgs.border"), from, width, duration, false,
    );
    CATransaction::commit();
}

type PendingTimer = RefCell<Option<(Retained<NSTimer>, Retained<ActionTarget>)>>;

/// A single pending frame on the main run loop, including tracking modes.
/// Each schedule allocates a fresh target so nested run-loop ticks stay re-entrant.
pub struct FrameTimer {
    ui: Ui,
    pending: Rc<PendingTimer>,
}

impl FrameTimer {
    pub fn new(ui: &Ui) -> Self {
        Self {
            ui: *ui,
            pending: Rc::new(RefCell::new(None)),
        }
    }

    pub fn schedule(&self, delay: Duration, f: impl FnOnce() + 'static) {
        self.cancel();
        let target = ActionTarget::new(&self.ui);
        let pending = Rc::downgrade(&self.pending);
        let target_ptr = Retained::as_ptr(&target);
        let mut f = Some(f);
        // NSTimer retains its target until invalidated.
        target.set(move |_| {
            if let Some(pending) = pending.upgrade() {
                let mut slot = pending.borrow_mut();
                if slot
                    .as_ref()
                    .is_some_and(|(_, current)| Retained::as_ptr(current) == target_ptr)
                    && let Some((timer, target)) = slot.take()
                {
                    timer.invalidate();
                    target.clear();
                }
            }
            if let Some(f) = f.take() {
                f();
            }
        });
        let timer = unsafe {
            NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                delay.as_secs_f64(),
                &target,
                objc2::sel!(invoke:),
                None,
                false,
            )
        };
        self.pending.borrow_mut().replace((timer.clone(), target));
        unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };
    }

    pub fn cancel(&self) {
        if let Some((timer, target)) = self.pending.borrow_mut().take() {
            timer.invalidate();
            target.clear();
        }
    }
}

impl Drop for FrameTimer {
    fn drop(&mut self) { self.cancel(); }
}

/// Observes changes to accessibility display preferences on the main thread until dropped.
pub struct AccessibilityObserver {
    target: Retained<ActionTarget>,
}

impl AccessibilityObserver {
    pub fn on_change(ui: &Ui, f: impl Fn() + 'static) -> Self {
        let target = ActionTarget::new(ui);
        target.set(move |_| f());
        unsafe {
            NSWorkspace::sharedWorkspace()
                .notificationCenter()
                .addObserver_selector_name_object(
                    &target,
                    objc2::sel!(invoke:),
                    Some(ns_string!(
                        "NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification"
                    )),
                    None,
                );
        }
        Self { target }
    }
}

impl Drop for AccessibilityObserver {
    fn drop(&mut self) {
        unsafe {
            NSWorkspace::sharedWorkspace()
                .notificationCenter()
                .removeObserver(&self.target);
        }
        self.target.clear();
    }
}
