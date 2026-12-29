use std::cell::OnceCell;

use objc2::rc::{Retained, Weak};
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::*;
use objc2_foundation::{NSRectEdge, NSString};

use crate::ui::image::Symbol;
use crate::ui::motion::{self, FrameTimer};
use crate::ui::text::WrappingLabel;
use crate::ui::view::{NativeView, View};
use crate::ui::window::Popover;
use crate::ui::{Insets, Ui};

struct HelpState {
    text: String,
    popover: OnceCell<Popover>,
    hover_timer: FrameTimer,
}
define_class!(
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    #[name = "CgSettingsInfoButton"]
    #[ivars = HelpState]
    struct HelpButton;
    impl HelpButton {
        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            if !self.isEnabled() { return; }
            self.setContentTintColor(Some(&NSColor::controlAccentColor()));
            if let Some(layer) = self.layer() {
                motion::set_scale(self, &layer, 1.08, motion::QUICK);
            }
            let weak = Weak::new(self);
            self.ivars().hover_timer.schedule(std::time::Duration::from_millis(120), move || {
                if let Some(button) = weak.load() {
                    if button.isEnabled() && motion::view_visible(&button) {
                        button.show_help();
                    } else {
                        button.close_help();
                    }
                }
            });
        }
        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) { self.close_help(); }
        #[unsafe(method(viewDidHide))]
        fn hidden(&self) {
            unsafe { let _: () = msg_send![super(self), viewDidHide]; }
            self.close_help();
        }
        #[unsafe(method(viewWillMoveToWindow:))]
        fn move_to_window(&self, window: Option<&NSWindow>) {
            self.close_help();
            unsafe { let _: () = msg_send![super(self), viewWillMoveToWindow: window]; }
        }
    }
);
impl HelpButton {
    fn close_help(&self) {
        self.ivars().hover_timer.cancel();
        self.setContentTintColor(Some(&NSColor::tertiaryLabelColor()));
        if let Some(layer) = self.layer() {
            motion::set_scale(self, &layer, 1.0, motion::QUICK);
        }
        if let Some(popover) = self.ivars().popover.get() {
            popover.close();
        }
    }

    fn show_help(&self) {
        if !self.isEnabled() || self.window().is_none() {
            return;
        }
        let popover = self.ivars().popover.get_or_init(|| {
            let ui = Ui::new(self.mtm());
            let label = WrappingLabel::new(&ui, &self.ivars().text);
            label.ns_text_field().setPreferredMaxLayoutWidth(260.0);
            label.width(260.0);
            let content = View::new(&ui).content(label, Insets {
                top: 12.0,
                left: 14.0,
                bottom: 12.0,
                right: 14.0,
            });
            let size = content.ns_view().fittingSize();
            let popover = Popover::new(&ui, content);
            popover
                .ns_popover()
                .setContentSize(crate::ui::CGSize::new(288.0, size.height.max(44.0)));
            popover
        });
        if !popover.ns_popover().isShown() {
            popover.ns_popover().setAnimates(motion::enabled(self));
            popover.ns_popover().showRelativeToRect_ofView_preferredEdge(
                self.bounds(),
                self,
                NSRectEdge::MaxX,
            );
            NSHapticFeedbackManager::defaultPerformer().performFeedbackPattern_performanceTime(
                NSHapticFeedbackPattern::LevelChange,
                NSHapticFeedbackPerformanceTime::DrawCompleted,
            );
        }
    }
}

/// Small native info button with a lazily created hover/click description popover.
/// Hover waits briefly in the key window. A click shows help immediately.
pub struct InfoButton {
    native: Retained<HelpButton>,
    _target: Retained<crate::ui::bridge::ActionTarget>,
}
impl InfoButton {
    pub fn new(ui: &Ui, title: &str, text: &str) -> Self {
        let this = HelpButton::alloc(ui.mtm()).set_ivars(HelpState {
            text: text.to_owned(),
            popover: OnceCell::new(),
            hover_timer: FrameTimer::new(ui),
        });
        let native: Retained<HelpButton> = unsafe { msg_send![super(this), init] };
        native.setWantsLayer(true);
        crate::ui::view::track_hover(&native);
        native.setTitle(&NSString::from_str(""));
        native.setBordered(false);
        native.setButtonType(NSButtonType::MomentaryPushIn);
        native.setImagePosition(NSCellImagePosition::ImageOnly);
        native.setImage(Symbol::named("info.circle.fill").as_deref());
        native.setContentTintColor(Some(&NSColor::tertiaryLabelColor()));
        native.setAccessibilityLabel(Some(&NSString::from_str(&format!("About {title}"))));
        native.setAccessibilityHelp(Some(&NSString::from_str(text)));
        let target = crate::ui::bridge::ActionTarget::new(ui);
        target.attach(&*native);
        let weak = Weak::new(&*native);
        target.set(move |_| {
            if let Some(button) = weak.load() {
                button.ivars().hover_timer.cancel();
                button.show_help();
            }
        });
        let this = Self { native, _target: target };
        this.width(16.0);
        this.height(16.0);
        this
    }
}
impl NativeView for InfoButton {
    fn ns_view(&self) -> &NSView { &self.native }
}
impl Drop for InfoButton {
    fn drop(&mut self) {
        self.native.close_help();
        unsafe {
            self.native.setTarget(None);
            self.native.setAction(None);
        }
    }
}
