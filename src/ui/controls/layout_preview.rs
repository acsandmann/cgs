use std::cell::{Cell, RefCell};
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSAnimationContext, NSAppearanceCustomization, NSColor, NSEvent, NSView,
    NSWorkspace,
};
use objc2_quartz_core::{CALayer, CATransaction};

use crate::ui::drawing::LayerHost;
use crate::ui::motion;
use crate::ui::view::NativeView;
use crate::ui::{CGPoint, CGRect, CGSize, Ui};

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "CgsLayoutPreview"]
    #[ivars = PreviewState]
    struct PreviewView;
    impl PreviewView {
        // Illustrations never intercept their enclosing native control’s clicks.
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _point: CGPoint) -> *mut NSView { std::ptr::null_mut() }
        #[unsafe(method(mouseEntered:))]
        fn entered(&self, _: &NSEvent) { self.set_hovered(true); }
        #[unsafe(method(mouseExited:))]
        fn exited(&self, _: &NSEvent) { self.set_hovered(false); }
        #[unsafe(method(viewDidHide))]
        fn hidden(&self) {
            unsafe { let _: () = msg_send![super(self), viewDidHide]; }
            self.set_hovered(false);
        }
        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            unsafe { let _: () = msg_send![super(self), viewDidChangeEffectiveAppearance]; }
            self.update_palette();
        }
    }
);

impl NativeView for PreviewView {
    fn ns_view(&self) -> &NSView { self }
}

#[derive(Default)]
struct PreviewState {
    selected: Cell<bool>,
    hovered: Cell<bool>,
    illustration: bool,
    /// An accent ring just outside the canvas, shown while selected.
    ring: Option<Retained<CALayer>>,
}

impl PreviewView {
    fn set_hovered(&self, hovered: bool) {
        if self.ivars().hovered.replace(hovered) != hovered {
            self.update_ring();
        }
    }

    fn update_ring(&self) {
        let state = self.ivars();
        let Some(ring) = &state.ring else { return };
        let opacity = if state.selected.get() {
            1.0
        } else if state.hovered.get() {
            0.32
        } else {
            0.0
        };
        motion::set_opacity(self, ring, opacity);
    }

    fn update_palette(&self) {
        let Some(layer) = self.layer() else { return };
        // Resolve semantic colors using this view’s appearance before assigning CGColors.
        self.effectiveAppearance().performAsCurrentDrawingAppearance(&RcBlock::new(|| {
            // A neutral desktop, and windows as solid cards with a
            // defined edge, so overlapping windows layer cleanly at thumbnail size.
            // Selection tints the desktop, and rings selectable previews with the accent.
            let selected = self.ivars().selected.get();
            let surface = NSColor::controlBackgroundColor();
            let accent = NSColor::controlAccentColor();
            let label = NSColor::labelColor();
            let mix = |color: &NSColor, fraction: f64, ink: &NSColor| {
                color
                    .blendedColorWithFraction_ofColor(fraction, ink)
                    .unwrap_or_else(|| ink.colorWithAlphaComponent(fraction))
            };
            // Light text means a dark appearance, including its high-contrast variant.
            let dark = label
                .colorUsingColorSpace(&objc2_app_kit::NSColorSpace::sRGBColorSpace())
                .is_some_and(|color| color.redComponent() > 0.5);
            // A quiet neutral desktop; selection adds only a hint of the accent.
            let background = if selected {
                mix(&surface, if dark { 0.22 } else { 0.12 }, &accent)
            } else {
                mix(&surface, if dark { 0.06 } else { 0.07 }, &label)
            };
            let tile = if dark {
                mix(&surface, 0.22, &label)
            } else {
                NSColor::controlBackgroundColor()
            };
            let tile = if selected {
                mix(&tile, 0.08, &accent)
            } else {
                tile
            };
            let stroke = mix(&background, if dark { 0.25 } else { 0.18 }, &label);
            CATransaction::begin();
            CATransaction::setDisableActions(true);
            layer.setBackgroundColor(Some(
                &if self.ivars().illustration {
                    NSColor::clearColor()
                } else {
                    background.clone()
                }
                .CGColor(),
            ));
            // Freestanding previews show the screen’s edge, even where windows reach it;
            // choices in a gallery sit on their tile instead.
            layer.setBorderColor(Some(&stroke.CGColor()));
            layer.setBorderWidth(if self.ivars().ring.is_none() && !self.ivars().illustration {
                1.0
            } else {
                0.0
            });
            if let Some(ring) = &self.ivars().ring {
                ring.setBorderColor(Some(&accent.CGColor()));
            }
            for view in self.subviews() {
                if let Some(layer) = view.layer() {
                    let paper = if self.ivars().illustration {
                        if dark {
                            mix(&NSColor::windowBackgroundColor(), 0.10, &label)
                        } else {
                            NSColor::controlBackgroundColor()
                        }
                    } else {
                        tile.clone()
                    };
                    layer.setBackgroundColor(Some(&paper.CGColor()));
                    layer.setBorderColor(Some(
                        &if self.ivars().illustration {
                            label.colorWithAlphaComponent(
                                if NSWorkspace::sharedWorkspace()
                                    .accessibilityDisplayShouldIncreaseContrast()
                                {
                                    0.5
                                } else {
                                    0.16
                                },
                            )
                        } else {
                            stroke.clone()
                        }
                        .CGColor(),
                    ));
                    if self.ivars().illustration {
                        // Chrome layers resize with their window during native frame animation.
                        // Illustration window layers contain only the five CALayers below.
                        if let Some(parts) = unsafe { layer.sublayers() } {
                            parts.objectAtIndex(0).setBackgroundColor(Some(
                                &mix(&paper, if dark { 0.06 } else { 0.035 }, &label).CGColor(),
                            ));
                            parts.objectAtIndex(1).setBackgroundColor(Some(
                                &label.colorWithAlphaComponent(0.08).CGColor(),
                            ));
                            for (i, color) in [
                                NSColor::systemRedColor(),
                                NSColor::systemYellowColor(),
                                NSColor::systemGreenColor(),
                            ]
                            .iter()
                            .enumerate()
                            {
                                parts.objectAtIndex(i + 2).setBackgroundColor(Some(
                                    &color.colorWithAlphaComponent(0.8).CGColor(),
                                ));
                            }
                        }
                    }
                }
            }
            CATransaction::commit();
        }));
    }
}

/// A window in a layout illustration. Stable IDs preserve native views across
/// rearrangements. Frames use canvas points and a top-left origin; slice order
/// determines back-to-front stacking, so overlapping layouts work too.
#[derive(Clone, Copy, Debug)]
pub struct PreviewWindow {
    pub id: u64,
    pub frame: CGRect,
}
impl PreviewWindow {
    pub fn new(id: u64, frame: CGRect) -> Self { Self { id, frame } }
}

/// Native animation policy for a preview update. Reduce Motion always wins.
#[derive(Clone, Copy, Debug)]
pub enum PreviewAnimation {
    Immediate,
    Animated(Duration),
}
impl Default for PreviewAnimation {
    fn default() -> Self { Self::Animated(Duration::from_millis(160)) }
}

// Recompute from absolute dimensions. Autoresizing masks accumulate rounding
// errors over fractional steps. Keep the same order as update_palette.
fn layout_chrome(layer: &CALayer, size: CGSize) {
    let Some(parts) = (unsafe { layer.sublayers() }) else { return };
    let (w, h) = (size.width, size.height);
    parts.objectAtIndex(0).setFrame(CGRect::new(
        CGPoint::new(6.0, 6.0),
        CGSize::new((w - 12.0).max(0.0), (h - 27.0).max(0.0)),
    ));
    parts.objectAtIndex(1).setFrame(CGRect::new(
        CGPoint::new(0.0, (h - 20.0).max(0.0)),
        CGSize::new(w, 0.5),
    ));
    for i in 0..3 {
        parts.objectAtIndex(i + 2).setFrame(CGRect::new(
            CGPoint::new(8.0 + i as f64 * 7.0, (h - 12.0).max(0.0)),
            CGSize::new(4.0, 4.0),
        ));
    }
}

struct WindowView {
    id: u64,
    view: LayerHost,
    frame: CGRect,
}

/// An appearance-aware layout canvas with neutral windows and a restrained screen outline.
/// Window geometry animates natively.
/// No capture, timers, shadows, or background rendering run while it is idle.
/// Callers supply layout geometry; this component owns all rendering and motion.
pub struct LayoutPreview {
    host: Retained<PreviewView>,
    ui: Ui,
    size: CGSize,
    windows: RefCell<Vec<WindowView>>,
    initialized: Cell<bool>,
    animated: Cell<bool>,
}
impl LayoutPreview {
    pub const RING_OUTSET: f64 = 4.0;

    /// Mark the inspected choice using the system accent without changing its geometry.
    /// Selectable previews also show a native accent ring around the canvas.
    pub fn set_selected(&self, selected: bool) {
        if self.host.ivars().selected.replace(selected) != selected {
            self.host.update_ring();
            self.host.update_palette();
        }
    }

    pub fn new(ui: &Ui, size: CGSize) -> Self { Self::with_state(ui, size, false, false) }

    /// Freestanding miniature windows with native chrome on a transparent canvas.
    /// Shares stable window identity, native animation, appearance and Reduce Motion
    /// behavior with ordinary desktop previews; no work runs while it is idle.
    pub fn illustration(ui: &Ui, size: CGSize) -> Self { Self::with_state(ui, size, false, true) }

    /// A preview for a choice among several, which rings itself with the accent color
    /// while selected, like thumbnails in System Settings. The ring sits outside the
    /// canvas, so leave `RING_OUTSET` points around it.
    pub fn selectable(ui: &Ui, size: CGSize) -> Self { Self::with_state(ui, size, true, false) }

    fn with_state(ui: &Ui, size: CGSize, selectable: bool, illustration: bool) -> Self {
        assert!(
            size.width.is_finite()
                && size.width > 0.0
                && size.height.is_finite()
                && size.height > 0.0
        );
        let radius = (size.height * 0.1).min(9.0);
        let root = CALayer::layer();
        root.setCornerRadius(radius);
        root.setBorderWidth(1.0);
        // A ring outside the bounds can't be clipped; selectable choices keep their
        // sample windows inside the canvas instead.
        root.setMasksToBounds(!selectable && !illustration);
        let ring = selectable.then(|| {
            let ring = CALayer::layer();
            let outset = Self::RING_OUTSET;
            ring.setFrame(CGRect::new(
                CGPoint::new(-outset, -outset),
                CGSize::new(size.width + 2.0 * outset, size.height + 2.0 * outset),
            ));
            ring.setCornerRadius(radius + outset);
            ring.setBorderWidth(2.5);
            ring.setOpacity(0.0);
            root.addSublayer(&ring);
            ring
        });
        let state = PreviewState {
            selected: Cell::new(false),
            hovered: Cell::new(false),
            illustration,
            ring,
        };
        let host: Retained<PreviewView> =
            unsafe { msg_send![super(PreviewView::alloc(ui.mtm()).set_ivars(state)), init] };
        if selectable {
            crate::ui::view::track_hover(&host);
        }
        host.setAccessibilityElement(true);
        host.setAccessibilityRole(Some(unsafe { objc2_app_kit::NSAccessibilityImageRole }));
        host.setWantsLayer(true);
        host.setLayer(Some(&root));
        host.update_palette();
        host.width(size.width);
        host.height(size.height);
        Self {
            host,
            ui: *ui,
            size,
            windows: RefCell::new(Vec::new()),
            initialized: Cell::new(false),
            animated: Cell::new(false),
        }
    }

    pub fn canvas_size(&self) -> CGSize { self.size }

    /// Apply an entire layout in one animation transaction. Newly added windows
    /// appear at their supplied frame; retained windows move and resize together.
    /// The first layout is immediate. Identical geometry causes no animation.
    pub fn set_windows(&self, layout: &[PreviewWindow], animation: PreviewAnimation) {
        assert!(
            layout.iter().enumerate().all(|(i, w)| layout[..i].iter().all(|p| p.id != w.id)),
            "preview window IDs must be unique"
        );
        let mut windows = self.windows.borrow_mut();
        let same_order = windows.iter().map(|w| w.id).eq(layout.iter().map(|w| w.id));
        let duration = match animation {
            PreviewAnimation::Animated(duration)
                if self.initialized.get() && motion::enabled(&self.host) =>
            {
                duration.as_secs_f64()
            }
            _ => 0.0,
        };
        let interrupting = duration == 0.0 && self.animated.replace(false);
        if !interrupting && same_order && windows.iter().zip(layout).all(|(a, b)| a.frame == b.frame)
        {
            return;
        }
        windows.retain(|window| {
            if layout.iter().any(|w| w.id == window.id) {
                true
            } else {
                window.view.ns_view().removeFromSuperview();
                false
            }
        });
        NSAnimationContext::beginGrouping();
        motion::configure(&NSAnimationContext::currentContext(), duration);
        let mut added = false;
        for (position, window) in layout.iter().enumerate() {
            let frame = CGRect::new(
                CGPoint::new(
                    window.frame.origin.x,
                    self.size.height - window.frame.origin.y - window.frame.size.height,
                ),
                window.frame.size,
            );
            let index = if same_order {
                Some(position)
            } else {
                windows.iter().position(|w| w.id == window.id)
            };
            let existing = index.is_some();
            let index = index.unwrap_or_else(|| {
                added = true;
                let layer = CALayer::layer();
                layer.setCornerRadius(if self.host.ivars().illustration {
                    7.0
                } else {
                    3.0
                });
                layer.setBorderWidth(if self.host.ivars().illustration {
                    0.75
                } else {
                    1.0
                });
                layer.setMasksToBounds(!self.host.ivars().illustration);
                let view = LayerHost::new(&self.ui, &layer);
                view.ns_view().setTranslatesAutoresizingMaskIntoConstraints(true);
                view.ns_view().setFrame(frame);
                if self.host.ivars().illustration {
                    layer.setBounds(CGRect::new(CGPoint::ZERO, frame.size));
                    layer.setShadowColor(Some(&NSColor::blackColor().CGColor()));
                    layer.setShadowOpacity(0.12);
                    layer.setShadowRadius(7.0);
                    layer.setShadowOffset(CGSize::new(0.0, -3.0));
                    for radius in [3.0, 0.0, 2.0, 2.0, 2.0] {
                        let part = CALayer::layer();
                        part.setCornerRadius(radius);
                        layer.addSublayer(&part);
                    }
                    layout_chrome(&layer, frame.size);
                }
                self.host.addSubview(view.ns_view());
                windows.push(WindowView {
                    id: window.id,
                    view,
                    frame: window.frame,
                });
                windows.len() - 1
            });
            // Keep the model in stacking order too, so a repeated layout is a no-op.
            windows.swap(position, index);
            let pane = &mut windows[position];
            if !interrupting && same_order && pane.frame == window.frame {
                continue;
            }
            pane.view
                .ns_view()
                .setHidden(frame.size.width <= 0.0 || frame.size.height <= 0.0);
            if existing && (interrupting || pane.frame != window.frame) {
                let view = pane.view.ns_view();
                if duration > 0.0 {
                    self.animated.set(true);
                    unsafe {
                        let animator: Retained<objc2::runtime::AnyObject> = msg_send![view, animator];
                        let _: () = msg_send![&*animator, setFrame: frame];
                    }
                    CATransaction::begin();
                    CATransaction::setAnimationDuration(duration);
                    CATransaction::setAnimationTimingFunction(Some(&motion::easing()));
                } else {
                    CATransaction::begin();
                    CATransaction::setDisableActions(true);
                    if interrupting && let Some(layer) = view.layer() {
                        layer.removeAllAnimations();
                        if self.host.ivars().illustration
                            && let Some(parts) = unsafe { layer.sublayers() }
                        {
                            for i in 0..parts.len() {
                                parts.objectAtIndex(i).removeAllAnimations();
                            }
                        }
                    }
                    view.setFrame(frame);
                }
                if self.host.ivars().illustration && let Some(layer) = view.layer() {
                    layout_chrome(&layer, frame.size);
                }
                CATransaction::commit();
            }
            pane.frame = window.frame;
            if existing && !same_order {
                // Move to the front in supplied order without recreating the view.
                pane.view.ns_view().removeFromSuperview();
                self.host.addSubview(pane.view.ns_view());
            }
        }
        NSAnimationContext::endGrouping();
        if added {
            self.host.update_palette();
        }
        self.initialized.set(true);
    }

    /// Convenience for layouts whose window identity is their slice index.
    pub fn set_panes(&self, frames: &[CGRect]) {
        let windows: Vec<_> = frames
            .iter()
            .enumerate()
            .map(|(id, frame)| PreviewWindow::new(id as u64, *frame))
            .collect();
        self.set_windows(&windows, PreviewAnimation::default());
    }
}
impl NativeView for LayoutPreview {
    fn ns_view(&self) -> &objc2_app_kit::NSView { &self.host }
}
