use std::cell::Cell;

use objc2::rc::Retained;
use objc2::{AnyThread, DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSAppearanceCustomization, NSColor, NSEvent, NSTrackingArea,
    NSTrackingAreaOptions, NSView,
};

use super::{NativeView, pin};
use crate::ui::style::Color;
use crate::ui::{CGRect, Ui, motion};

/// AppKit retains the area and keeps its bounds in sync with the visible rect.
pub(crate) fn track_hover(view: &NSView) {
    let options = NSTrackingAreaOptions::MouseEnteredAndExited
        | NSTrackingAreaOptions::ActiveInKeyWindow
        | NSTrackingAreaOptions::InVisibleRect;
    let area = unsafe {
        NSTrackingArea::initWithRect_options_owner_userInfo(
            NSTrackingArea::alloc(),
            CGRect::ZERO,
            options,
            Some(view),
            None,
        )
    };
    view.addTrackingArea(&area);
}

#[derive(Default)]
pub(crate) struct HighlightState {
    hovered: Cell<bool>,
    selected: Cell<bool>,
    toolbar: bool,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "CgsHoverHighlight"]
    #[ivars = HighlightState]
    pub(crate) struct HoverHighlight;
    impl HoverHighlight {
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _: crate::ui::CGPoint) -> *mut NSView { std::ptr::null_mut() }
        #[unsafe(method(wantsUpdateLayer))]
        fn wants_update_layer(&self) -> bool { true }
        #[unsafe(method(updateLayer))]
        fn update_layer(&self) {
            let Some(layer) = self.layer() else { return };
            self.effectiveAppearance().performAsCurrentDrawingAppearance(&block2::RcBlock::new(|| {
                let fill = if self.ivars().toolbar {
                    NSColor::systemFillColor()
                } else {
                    Color::settings_highlight(Color::is_dark(self))
                };
                layer.setBackgroundColor(Some(&fill.CGColor()));
            }));
        }
        #[unsafe(method(mouseEntered:))]
        fn entered(&self, _: &NSEvent) { self.hover(true); }
        #[unsafe(method(mouseExited:))]
        fn exited(&self, _: &NSEvent) { self.hover(false); }
        #[unsafe(method(viewDidHide))]
        fn hidden(&self) {
            unsafe { let _: () = msg_send![super(self), viewDidHide]; }
            self.hover(false);
        }
    }
);

impl HoverHighlight {
    /// Match the circular glass button or capsule, including on systems without interactive glass.
    pub(crate) fn toolbar(button: &objc2_app_kit::NSButton) {
        if button.subviews().iter().any(|view| view.downcast_ref::<Self>().is_some()) {
            return;
        }
        Self::add(button, crate::ui::layout::uniform_insets(1.0), true);
    }

    /// Install before the content so the row keeps its original hit target and focus ring.
    pub(crate) fn install(parent: &NSView, insets: crate::ui::Insets) {
        Self::add(parent, insets, false);
    }

    fn add(parent: &NSView, insets: crate::ui::Insets, toolbar: bool) {
        let view: Retained<Self> = unsafe {
            msg_send![
                super(Self::alloc(parent.mtm()).set_ivars(HighlightState { toolbar, ..Default::default() })),
                init
            ]
        };
        view.setAccessibilityElement(false);
        view.setWantsLayer(true);
        if let Some(layer) = view.layer() {
            layer.setCornerRadius(if toolbar { 18.0 } else { 9.0 });
            layer.setOpacity(0.0);
        }
        track_hover(&view);
        parent.addSubview(&view);
        pin(parent, &view, insets);
    }

    pub(crate) fn select(&self, selected: bool) -> bool {
        if self.ivars().selected.replace(selected) == selected {
            return false;
        }
        self.refresh();
        true
    }

    fn hover(&self, hovered: bool) {
        if hovered
            && unsafe { self.superview() }.is_some_and(|parent| {
                parent
                    .downcast_ref::<objc2_app_kit::NSControl>()
                    .is_some_and(|control| !control.isEnabled())
            })
        {
            return;
        }
        if self.ivars().hovered.replace(hovered) != hovered {
            self.refresh();
        }
    }

    fn refresh(&self) {
        let state = self.ivars();
        let opacity = if state.selected.get() {
            1.0
        } else if state.hovered.get() {
            0.55
        } else {
            0.0
        };
        if let Some(layer) = self.layer() {
            motion::set_opacity(self, &layer, opacity);
        }
    }
}

struct HoverContent {
    content: Box<dyn NativeView>,
    action: Retained<NSView>,
}
define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "CgsHoverReveal"]
    #[ivars = HoverContent]
    struct HoverNativeView;
    impl HoverNativeView {
        #[unsafe(method(mouseEntered:))]
        fn entered(&self, _: &NSEvent) {
            let action = &self.ivars().action;
            if action.isHidden() {
                action.setHidden(false);
                motion::appear(action, 0.0, motion::QUICK);
            }
        }
        #[unsafe(method(mouseExited:))]
        fn exited(&self, _: &NSEvent) { self.ivars().action.setHidden(true); }
        #[unsafe(method(viewDidHide))]
        fn hidden(&self) {
            unsafe { let _: () = msg_send![super(self), viewDidHide]; }
            self.ivars().action.setHidden(true);
        }
    }
);

/// Reveal a secondary row action on hover. Give the action a fixed-size container
/// inside the content to keep layout stable while the action itself is hidden.
pub struct HoverReveal(Retained<HoverNativeView>);
impl HoverReveal {
    pub fn new(ui: &Ui, content: impl NativeView, action: Retained<NSView>) -> Self {
        action.setHidden(true);
        let native: Retained<HoverNativeView> = unsafe {
            msg_send![
                super(HoverNativeView::alloc(ui.mtm()).set_ivars(HoverContent {
                    content: Box::new(content),
                    action,
                })),
                init
            ]
        };
        track_hover(&native);
        let content = native.ivars().content.ns_view();
        native.addSubview(content);
        pin(&native, content, crate::ui::layout::uniform_insets(0.0));
        Self(native)
    }
}
impl NativeView for HoverReveal {
    fn ns_view(&self) -> &NSView { &self.0 }
}
