//! Drag across sampled curves to preview a preset, then release to commit.
use std::cell::{Cell, RefCell};

use objc2::rc::Retained;
use objc2::{AnyThread, DefinedClass, MainThreadOnly, Message, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilitySliderRole, NSAppearanceCustomization, NSAppearanceNameAqua,
    NSAppearanceNameDarkAqua, NSBezierPath, NSColor, NSControl, NSCursor, NSEvent, NSFocusRingType, NSGradient,
    NSGraphicsContext, NSHapticFeedbackManager, NSHapticFeedbackPattern,
    NSHapticFeedbackPerformanceTime, NSHapticFeedbackPerformer, NSLineCapStyle, NSLineJoinStyle,
    NSView,
};
use objc2_foundation::{NSArray, NSString};

use crate::ui::bridge::callback;
use crate::ui::view::{NativeControl, NativeView, track_hover};
use crate::ui::{CGPoint, CGRect, CGSize, Ui};

const STEPS: usize = 64;
const PLOT_INSET_X: f64 = 9.0;
const PLOT_INSET_Y: f64 = 8.0;

enum SnapPhase {
    Grab,
    Drag,
}

/// A named preset sampled once, at evenly spaced points including both endpoints.
pub struct CurveOption {
    title: String,
    samples: [f64; STEPS + 1],
}

impl CurveOption {
    pub fn new(title: impl Into<String>, sample: impl Fn(f64) -> f64) -> Self {
        Self {
            title: title.into(),
            samples: std::array::from_fn(|k| sample(k as f64 / STEPS as f64)),
        }
    }

    pub fn sample(&self, u: f64) -> f64 {
        let position = u.clamp(0.0, 1.0) * STEPS as f64;
        let i = (position as usize).min(STEPS - 1);
        self.samples[i] + (self.samples[i + 1] - self.samples[i]) * (position - i as f64)
    }

    pub fn title(&self) -> &str { &self.title }
}

fn nearest_curve(
    options: &[CurveOption],
    x: f64,
    y: f64,
    aspect: f64,
    current: usize,
    phase: SnapPhase,
) -> (usize, (f64, f64)) {
    let closest = |option: &CurveOption| {
        option
            .samples
            .iter()
            .enumerate()
            .map(|(k, &v)| {
                let u = k as f64 / STEPS as f64;
                (((u - x) * aspect).hypot(v - y), (u, v))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap()
    };
    let active = closest(&options[current]);
    let hysteresis = match phase {
        SnapPhase::Grab if active.0 <= 0.08 => return (current, active.1),
        SnapPhase::Grab => 0.0,
        SnapPhase::Drag => 0.012,
    };
    let mut best = active;
    let mut index = current;
    for (i, option) in options.iter().enumerate() {
        if i == current {
            continue;
        }
        let candidate = closest(option);
        if candidate.0 < best.0 {
            best = candidate;
            index = i;
        }
    }
    if active.0 <= best.0 + hysteresis {
        (current, active.1)
    } else {
        (index, best.1)
    }
}

type Handler = RefCell<Option<Box<dyn FnMut(usize)>>>;

fn emit(handler: &Handler, index: usize) {
    if let Some(mut f) = handler.take() {
        callback(|| f(index));
        handler.replace(Some(f));
    }
}

#[derive(Default)]
struct PickerState {
    options: Vec<CurveOption>,
    selected: Cell<usize>,
    drag_start: Cell<usize>,
    dragging: Cell<bool>,
    hovered: Cell<bool>,
    handle: Cell<Option<(f64, f64)>>,
    progress: Cell<Option<f64>>,
    preview: Handler,
    change: Handler,
}

define_class!(
    #[unsafe(super(NSControl))]
    #[thread_kind = MainThreadOnly]
    #[name = "CgsCurvePicker"]
    #[ivars = PickerState]
    struct CgsCurvePicker;

    impl CgsCurvePicker {
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool { self.isEnabled() }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn can_move_window(&self) -> bool { false }

        #[unsafe(method(setEnabled:))]
        fn set_enabled(&self, enabled: bool) {
            unsafe { let _: () = msg_send![super(self), setEnabled: enabled]; }
            if enabled {
                self.invalidate_cursor();
                NSView::setNeedsDisplay(self, true);
            } else {
                self.cancel_drag();
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if !self.isEnabled() { return; }
            let _keep_alive = self.retain();
            let state = self.ivars();
            state.drag_start.set(state.selected.get());
            state.dragging.set(true);
            self.invalidate_cursor();
            self.snap(event, SnapPhase::Grab);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            if !self.ivars().dragging.get() { return; }
            let _keep_alive = self.retain();
            self.snap(event, SnapPhase::Drag);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _: &NSEvent) {
            let state = self.ivars();
            if !state.dragging.replace(false) { return; }
            let _keep_alive = self.retain();
            self.end_drag();
            if state.selected.get() != state.drag_start.get() {
                emit(&state.change, state.selected.get());
            }
        }

        #[unsafe(method(resetCursorRects))]
        fn reset_cursor_rects(&self) {
            if self.isEnabled() {
                let cursor = if self.ivars().dragging.get() {
                    NSCursor::closedHandCursor()
                } else {
                    NSCursor::openHandCursor()
                };
                self.addCursorRect_cursor(self.bounds(), &cursor);
            }
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            let state = self.ivars();
            let current = state.selected.get();
            let next = match event.keyCode() {
                123 | 125 => current.saturating_sub(1),
                124 | 126 => (current + 1).min(state.options.len() - 1),
                _ => current,
            };
            if self.isEnabled() && !state.dragging.get() && next != current {
                let _keep_alive = self.retain();
                self.preview(next);
                emit(&state.change, next);
            } else {
                unsafe { let _: () = msg_send![super(self), keyDown: event]; }
            }
        }

        #[unsafe(method(mouseEntered:))]
        fn entered(&self, _: &NSEvent) {
            self.ivars().hovered.set(true);
            NSView::setNeedsDisplay(self, true);
        }

        #[unsafe(method(mouseExited:))]
        fn exited(&self, _: &NSEvent) {
            self.ivars().hovered.set(false);
            NSView::setNeedsDisplay(self, true);
        }

        #[unsafe(method(viewDidHide))]
        fn hidden(&self) {
            unsafe { let _: () = msg_send![super(self), viewDidHide]; }
            self.ivars().hovered.set(false);
            self.cancel_drag();
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            unsafe { let _: () = msg_send![super(self), viewDidChangeEffectiveAppearance]; }
            NSView::setNeedsDisplay(self, true);
        }

        #[unsafe(method(focusRingMaskBounds))]
        fn focus_bounds(&self) -> CGRect { self.inset(0.5, 0.5) }

        #[unsafe(method(drawFocusRingMask))]
        fn draw_focus(&self) { self.bezel().fill(); }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _: CGRect) { self.draw_picker(); }
    }
);

impl CgsCurvePicker {
    fn invalidate_cursor(&self) {
        if let Some(window) = self.window() {
            window.invalidateCursorRectsForView(self);
        }
    }

    fn end_drag(&self) {
        self.ivars().dragging.set(false);
        self.ivars().handle.set(None);
        self.invalidate_cursor();
        NSView::setNeedsDisplay(self, true);
    }

    fn cancel_drag(&self) {
        let state = self.ivars();
        let was_dragging = state.dragging.get();
        self.end_drag();
        let original = state.drag_start.get();
        if was_dragging && state.selected.get() != original {
            self.select(original);
            emit(&state.preview, original);
        }
    }

    fn select(&self, index: usize) {
        let state = self.ivars();
        state.selected.set(index);
        let title = NSString::from_str(state.options[index].title());
        unsafe { self.setAccessibilityValue(Some(&title)) };
        NSView::setNeedsDisplay(self, true);
    }

    fn preview(&self, index: usize) {
        self.select(index);
        NSHapticFeedbackManager::defaultPerformer().performFeedbackPattern_performanceTime(
            NSHapticFeedbackPattern::Alignment,
            NSHapticFeedbackPerformanceTime::Now,
        );
        emit(&self.ivars().preview, index);
    }

    fn snap(&self, event: &NSEvent, phase: SnapPhase) {
        let point = self.convertPoint_fromView(event.locationInWindow(), None);
        let plot = self.inset(PLOT_INSET_X, PLOT_INSET_Y);
        let normalize =
            |offset: f64, length: f64| (offset / length.max(f64::EPSILON)).clamp(0.0, 1.0);
        let aspect = (plot.size.width / plot.size.height.max(f64::EPSILON)).max(0.1);
        let state = self.ivars();
        let (index, point) = nearest_curve(
            &state.options,
            normalize(point.x - plot.origin.x, plot.size.width),
            normalize(point.y - plot.origin.y, plot.size.height),
            aspect,
            state.selected.get(),
            phase,
        );
        state.handle.set(Some(point));
        if index != state.selected.get() {
            self.preview(index);
        } else {
            NSView::setNeedsDisplay(self, true);
        }
    }

    fn inset(&self, dx: f64, dy: f64) -> CGRect {
        let bounds = self.bounds();
        CGRect::new(
            CGPoint::new(bounds.origin.x + dx, bounds.origin.y + dy),
            CGSize::new(
                (bounds.size.width - 2.0 * dx).max(0.0),
                (bounds.size.height - 2.0 * dy).max(0.0),
            ),
        )
    }

    fn bezel(&self) -> Retained<NSBezierPath> {
        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(self.inset(0.5, 0.5), 7.0, 7.0)
    }

    fn draw_picker(&self) {
        let state = self.ivars();
        let enabled = self.isEnabled();
        let dragging = state.dragging.get();
        let hovered = state.hovered.get();
        let accent = NSColor::controlAccentColor();
        let muted = NSColor::tertiaryLabelColor();
        let background = NSColor::controlBackgroundColor();
        let label = NSColor::labelColor();
        let names = NSArray::from_slice(&[
            unsafe { NSAppearanceNameAqua },
            unsafe { NSAppearanceNameDarkAqua },
        ]);
        let dark = self
            .effectiveAppearance()
            .bestMatchFromAppearancesWithNames(&names)
            .is_some_and(|name| &*name == unsafe { NSAppearanceNameDarkAqua });
        let mix = |base: &Retained<NSColor>, fraction, ink: &NSColor| {
            base.blendedColorWithFraction_ofColor(fraction, ink)
                .unwrap_or_else(|| base.clone())
        };
        let rest_fill = mix(&background, if dark { 0.08 } else { 0.035 }, &label);
        let fill = if dragging {
            mix(&rest_fill, if dark { 0.10 } else { 0.06 }, &accent)
        } else if hovered && enabled {
            mix(&background, if dark { 0.12 } else { 0.06 }, &label)
        } else {
            rest_fill
        };
        let bezel = self.bezel();
        fill.setFill();
        bezel.fill();
        NSGraphicsContext::saveGraphicsState_class();
        bezel.addClip();

        let plot = self.inset(PLOT_INSET_X, PLOT_INSET_Y);
        let point = |u: f64, v: f64| {
            CGPoint::new(
                plot.origin.x + plot.size.width * u,
                plot.origin.y + plot.size.height * v,
            )
        };
        let diagonal = NSBezierPath::bezierPath();
        diagonal.moveToPoint(point(0.0, 0.0));
        diagonal.lineToPoint(point(1.0, 1.0));
        diagonal.setLineWidth(0.75);
        label.colorWithAlphaComponent(if dark { 0.12 } else { 0.09 }).setStroke();
        diagonal.stroke();

        let trace = |path: &NSBezierPath, option: &CurveOption| {
            for (k, &v) in option.samples.iter().enumerate().skip(1) {
                path.lineToPoint(point(k as f64 / STEPS as f64, v));
            }
        };
        let stroke = |option: &CurveOption, width| {
            let path = NSBezierPath::bezierPath();
            path.setLineWidth(width);
            path.setLineCapStyle(NSLineCapStyle::Round);
            path.setLineJoinStyle(NSLineJoinStyle::Round);
            path.moveToPoint(point(0.0, option.samples[0]));
            trace(&path, option);
            path.stroke();
        };
        let selected = state.selected.get();
        if enabled && (dragging || hovered) {
            let (alpha, width) = if dragging {
                (if dark { 0.18 } else { 0.15 }, 0.85)
            } else {
                (if dark { 0.10 } else { 0.08 }, 0.75)
            };
            label.colorWithAlphaComponent(alpha).setStroke();
            for (i, option) in state.options.iter().enumerate() {
                if i != selected {
                    stroke(option, width);
                }
            }
        }
        let active = &state.options[selected];
        let curve = if enabled { &accent } else { &muted };
        let area = NSBezierPath::bezierPath();
        let bounds = self.bounds();
        area.moveToPoint(CGPoint::new(plot.origin.x, bounds.origin.y));
        area.lineToPoint(point(0.0, active.samples[0]));
        trace(&area, active);
        area.lineToPoint(CGPoint::new(plot.origin.x + plot.size.width, bounds.origin.y));
        area.closePath();
        let top = if enabled {
            if dragging { 0.22 } else { 0.14 }
        } else {
            0.04
        };
        if let Some(wash) = NSGradient::initWithStartingColor_endingColor(
            NSGradient::alloc(),
            &curve.colorWithAlphaComponent(top),
            &curve.colorWithAlphaComponent(0.0),
        ) {
            wash.drawInBezierPath_angle(&area, -90.0);
        }

        curve.setStroke();
        stroke(active, if dragging { 2.25 } else { 2.0 });
        let circle = |center: CGPoint, r: f64| {
            NSBezierPath::bezierPathWithOvalInRect(CGRect::new(
                CGPoint::new(center.x - r, center.y - r),
                CGSize::new(2.0 * r, 2.0 * r),
            ))
        };

        if enabled {
            let knob = |center, radius, width, fill: &NSColor, ring: &NSColor| {
                let path = circle(center, radius);
                fill.setFill();
                path.fill();
                ring.setStroke();
                path.setLineWidth(width);
                path.stroke();
            };
            if dragging {
                if let Some((u, v)) = state.handle.get() {
                    let center = point(u, v);
                    accent.colorWithAlphaComponent(0.16).setFill();
                    circle(center, 5.5).fill();
                    knob(center, 3.25, 1.75, &background, &accent);
                }
            } else if let Some(u) = state.progress.get() {
                knob(point(u, active.sample(u)), 2.75, 1.25, &accent, &background);
            }
        }
        NSGraphicsContext::restoreGraphicsState_class();

        let (border, width) = if dragging {
            (accent.colorWithAlphaComponent(0.55), 1.0)
        } else if hovered && enabled {
            (label.colorWithAlphaComponent(if dark { 0.24 } else { 0.17 }), 0.75)
        } else {
            (label.colorWithAlphaComponent(if dark { 0.18 } else { 0.11 }), 0.5)
        };
        border.setStroke();
        bezel.setLineWidth(width);
        bezel.stroke();
    }
}

/// A fixed-size AppKit control for choosing a curve by dragging or using arrow keys.
pub struct CurvePicker {
    native: Retained<CgsCurvePicker>,
}

impl CurvePicker {
    pub fn new(ui: &Ui, size: CGSize, options: Vec<CurveOption>) -> Self {
        assert!(!options.is_empty());
        assert!(
            size.width.is_finite()
                && size.width > 0.0
                && size.height.is_finite()
                && size.height > 0.0
        );
        let this = CgsCurvePicker::alloc(ui.mtm())
            .set_ivars(PickerState { options, ..Default::default() });
        let native: Retained<CgsCurvePicker> =
            unsafe { msg_send![super(this), initWithFrame: CGRect::new(CGPoint::ZERO, size)] };
        native.setFocusRingType(NSFocusRingType::Exterior);
        track_hover(&native);
        native.setAccessibilityElement(true);
        native.setAccessibilityRole(Some(unsafe { NSAccessibilitySliderRole }));
        native.select(0);
        let picker = Self { native };
        picker.width(size.width);
        picker.height(size.height);
        picker
    }

    pub fn on_preview(self, f: impl FnMut(usize) + 'static) -> Self {
        self.native.ivars().preview.replace(Some(Box::new(f)));
        self
    }

    pub fn on_change(self, f: impl FnMut(usize) + 'static) -> Self {
        self.native.ivars().change.replace(Some(Box::new(f)));
        self
    }

    pub fn set_selected(&self, index: usize) {
        let index = index.min(self.native.ivars().options.len() - 1);
        if self.native.ivars().dragging.get() {
            self.native.end_drag();
        }
        self.native.ivars().drag_start.set(index);
        if index != self.selected() {
            self.native.select(index);
        }
    }

    pub fn selected(&self) -> usize { self.native.ivars().selected.get() }

    pub fn set_progress(&self, progress: Option<f64>) {
        let progress = progress.filter(|p| p.is_finite()).map(|p| p.clamp(0.0, 1.0));
        if self.native.ivars().progress.replace(progress) != progress {
            NSView::setNeedsDisplay(&self.native, true);
        }
    }

    pub fn set_enabled(&self, enabled: bool) { self.native.setEnabled(enabled); }

    pub fn is_enabled(&self) -> bool { self.native.isEnabled() }
}

impl NativeView for CurvePicker {
    fn ns_view(&self) -> &NSView { &self.native }
}

impl NativeControl for CurvePicker {
    fn ns_control(&self) -> &NSControl { &self.native }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_interpolates_between_stored_points() {
        let option = CurveOption::new("Quadratic", |u| u * u);
        assert_eq!(option.title(), "Quadratic");
        assert_eq!(option.sample(-0.1), 0.0);
        assert_eq!(option.sample(1.1), 1.0);
        assert_eq!(option.sample(0.5), 0.25);
        assert_eq!(option.sample(0.5 / 64.0), 0.5 / (64.0 * 64.0));
    }

    #[test]
    fn snapping_uses_both_axes() {
        let options = [
            CurveOption::new("Flat", |_| 0.45),
            CurveOption::new("Linear", |u| u),
        ];
        // At x = 0.25 the flat line is closer vertically, but the diagonal wins in 2D.
        assert_eq!(
            nearest_curve(&options, 0.25, 0.36, 1.0, 0, SnapPhase::Grab),
            (1, (20.0 / 64.0, 20.0 / 64.0))
        );
        // On a wide plot, vertical distance matters less relative to horizontal distance.
        assert_eq!(nearest_curve(&options, 0.25, 0.36, 4.0, 0, SnapPhase::Grab).0, 0);
    }

    #[test]
    fn hysteresis_keeps_the_active_curve_and_its_handle() {
        let options = [
            CurveOption::new("Low", |_| 0.4),
            CurveOption::new("High", |_| 0.6),
        ];
        assert_eq!(nearest_curve(&options, 0.5, 0.505, 1.0, 0, SnapPhase::Drag), (0, (0.5, 0.4)));
        assert_eq!(nearest_curve(&options, 0.5, 0.507, 1.0, 0, SnapPhase::Drag), (1, (0.5, 0.6)));
        assert_eq!(nearest_curve(&options, 0.5, 0.505, 1.0, 0, SnapPhase::Grab).0, 1);
    }

    #[test]
    fn grab_tolerance_prefers_active_curve_within_threshold() {
        let options = [
            CurveOption::new("Low", |_| 0.4),
            CurveOption::new("High", |_| 0.5),
        ];
        assert_eq!(nearest_curve(&options, 0.5, 0.48, 1.0, 0, SnapPhase::Grab), (0, (0.5, 0.4)));
        assert_eq!(nearest_curve(&options, 0.5, 0.481, 1.0, 0, SnapPhase::Grab), (1, (0.5, 0.5)));
    }
}
