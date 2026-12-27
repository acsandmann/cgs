use std::cell::RefCell;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::*;
use objc2_foundation::{NSArray, NSString};

use super::button::action_button_bezel;
use crate::ui::{CGPoint, CGRect, CGSize, Ui};
use crate::ui::bridge::ActionTarget;
use crate::ui::view::{NativeControl, NativeView};

pub(crate) fn header_menu_style(button: &NSPopUpButton) {
    crate::ui::view::HoverHighlight::toolbar(button);
    button.setControlSize(NSControlSize::Regular);
    button.setBezelStyle(action_button_bezel());
    button.setFont(Some(&crate::ui::style::Font::body()));
    if let Some(menu) = button.menu() {
        unsafe {
            menu.setFont(Some(&crate::ui::style::Font::body()));
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum PopupStyle {
    #[default]
    Standard,
    Settings,
    Inline,
}

#[derive(Default)]
pub(crate) struct PopupState {
    style: std::cell::Cell<PopupStyle>,
    hovered: std::cell::Cell<bool>,
    pill: RefCell<Option<Retained<objc2_quartz_core::CALayer>>>,
}
define_class!(
    #[unsafe(super(NSPopUpButton))]
    #[thread_kind = MainThreadOnly]
    #[name = "CgsPopup"]
    #[ivars = PopupState]
    pub(crate) struct SettingsPopup;
    impl SettingsPopup {
        #[unsafe(method(intrinsicContentSize))]
        fn intrinsic_size(&self) -> crate::ui::CGSize {
            let mut size: crate::ui::CGSize = unsafe { msg_send![super(self), intrinsicContentSize] };
            match self.ivars().style.get() {
                PopupStyle::Settings => size.width += 12.0,
                PopupStyle::Inline => size.width += 18.0,
                PopupStyle::Standard => {},
            }
            size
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
        #[unsafe(method(setEnabled:))]
        fn set_enabled(&self, enabled: bool) {
            unsafe { let _: () = msg_send![super(self), setEnabled: enabled]; }
            self.hover(self.ivars().hovered.get());
        }
        #[unsafe(method(layout))]
        fn layout_popup(&self) {
            unsafe { let _: () = msg_send![super(self), layout]; }
            self.update_pill();
        }
        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            unsafe { let _: () = msg_send![super(self), viewDidChangeEffectiveAppearance]; }
            self.update_pill();
        }
        #[unsafe(method(drawRect:))]
        fn draw(&self, dirty: crate::ui::CGRect) {
            let style = self.ivars().style.get();
            if style != PopupStyle::Standard {
                let bounds = self.bounds();
                let inline = style == PopupStyle::Inline;
                let size = if inline { 16.0 } else { 20.0 };
                let rect = CGRect::new(
                    CGPoint::new(bounds.size.width - size, (bounds.size.height - size) / 2.0),
                    CGSize::new(size, size),
                );
                let alpha = if inline { 0.05 } else { 0.08 };
                NSColor::labelColor().colorWithAlphaComponent(alpha).setFill();
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, size / 2.0, size / 2.0).fill();
            }
            unsafe { let _: () = msg_send![super(self), drawRect: dirty]; }
            if style == PopupStyle::Inline {
                let bounds = self.bounds();
                let (x, y) = (bounds.size.width - 8.0, bounds.size.height / 2.0);
                let chevrons = NSBezierPath::bezierPath();
                for direction in [-1.0, 1.0] {
                    chevrons.moveToPoint(crate::ui::CGPoint::new(x - 2.5, y + direction * 1.5));
                    chevrons.lineToPoint(crate::ui::CGPoint::new(x, y + direction * 4.0));
                    chevrons.lineToPoint(crate::ui::CGPoint::new(x + 2.5, y + direction * 1.5));
                }
                chevrons.setLineWidth(1.3);
                chevrons.setLineCapStyle(NSLineCapStyle::Round);
                chevrons.setLineJoinStyle(NSLineJoinStyle::Round);
                NSColor::labelColor().colorWithAlphaComponent(if self.isEnabled() { 0.75 } else { 0.3 }).setStroke();
                chevrons.stroke();
            }
        }
    }
);
impl SettingsPopup {
    pub(crate) fn settings_style(&self) {
        if self.ivars().style.get() == PopupStyle::Standard {
            self.ivars().style.set(PopupStyle::Settings);
            self.setWantsLayer(true);
            if let Some(layer) = self.layer() {
                let pill = objc2_quartz_core::CALayer::layer();
                pill.setOpacity(0.0);
                layer.insertSublayer_atIndex(&pill, 0);
                self.ivars().pill.replace(Some(pill));
            }
            crate::ui::view::track_hover(self);
            self.setBordered(false);
            self.setControlSize(NSControlSize::Regular);
            self.invalidateIntrinsicContentSize();
        }
        self.update_pill();
    }

    fn update_pill(&self) {
        use objc2_quartz_core::CATransaction;

        let Some(pill) = self.ivars().pill.borrow().clone() else { return };
        let bounds = self.bounds().size;
        let (width, height) = match self.ivars().style.get() {
            PopupStyle::Standard => return,
            PopupStyle::Settings => (bounds.width, 20.0),
            PopupStyle::Inline => (16.0, 16.0),
        };
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        pill.setFrame(CGRect::new(
            CGPoint::new(bounds.width - width, (bounds.height - height) / 2.0),
            CGSize::new(width, height),
        ));
        pill.setCornerRadius(height / 2.0);
        self.effectiveAppearance().performAsCurrentDrawingAppearance(&block2::RcBlock::new(|| {
            pill.setBackgroundColor(Some(&NSColor::labelColor().colorWithAlphaComponent(0.085).CGColor()));
        }));
        CATransaction::commit();
    }

    fn hover(&self, hovered: bool) {
        self.ivars().hovered.set(hovered);
        if let Some(pill) = self.ivars().pill.borrow().as_ref() {
            let opacity = if hovered && self.isEnabled() { 1.0 } else { 0.0 };
            crate::ui::motion::set_opacity(self, pill, opacity);
        }
    }
}

pub struct Popup {
    native: Retained<NSPopUpButton>,
    target: Retained<ActionTarget>,
    menu: Option<crate::ui::menu::Menu>,
    /// Menu index of each choice when separators divide them; empty when they don't.
    positions: std::rc::Rc<std::cell::RefCell<Vec<isize>>>,
}
impl Popup {
    pub fn new(ui: &Ui) -> Self {
        let native: Retained<SettingsPopup> = unsafe {
            msg_send![
                super(SettingsPopup::alloc(ui.mtm()).set_ivars(Default::default())),
                init
            ]
        };
        let native = native.into_super();
        let target = ActionTarget::new(ui);
        target.attach(&native);
        Self {
            native,
            target,
            menu: None,
            positions: Default::default(),
        }
    }

    fn position(&self, index: usize) -> isize {
        self.positions.borrow().get(index).copied().unwrap_or(index as isize)
    }

    /// Native pull-down menu for secondary collection actions.
    pub fn actions(ui: &Ui, label: &str, menu: crate::ui::menu::Menu) -> Self {
        let header = crate::ui::menu::MenuItem::new(ui, "");
        header
            .ns_menu_item()
            .setImage(crate::ui::image::Symbol::named("ellipsis").as_deref());
        menu.ns_menu().insertItem_atIndex(header.ns_menu_item(), 0);
        Self::toolbar_menu(ui, label, menu)
    }

    /// Native pull-down menu for toolbar filters that have no placeholder row.
    pub fn toolbar_menu(ui: &Ui, label: &str, menu: crate::ui::menu::Menu) -> Self {
        let mut popup = Self::new(ui);
        popup.native.setPullsDown(true);
        if let Some(cell) =
            popup.native.cell().and_then(|cell| cell.downcast::<NSPopUpButtonCell>().ok())
        {
            cell.setArrowPosition(NSPopUpArrowPosition::NoArrow);
        }
        popup.native.setMenu(Some(menu.ns_menu()));
        popup.native.setControlSize(NSControlSize::Small);
        popup.accessibility_label(label);
        popup.menu = Some(menu);
        popup
    }

    /// Match the compact selectors in settings cards, including their hover treatment.
    pub fn settings_style(self) -> Self {
        if let Some(native) = self.native.downcast_ref::<SettingsPopup>() {
            native.settings_style();
        }
        self
    }

    /// Compact command parameter with a small, independently highlighted chevron.
    pub fn inline_style(self) -> Self {
        if let Some(native) = self.native.downcast_ref::<SettingsPopup>() {
            native.settings_style();
            native.ivars().style.set(PopupStyle::Inline);
            native.update_pill();
            native.setAlignment(NSTextAlignment::Left);
            if let Some(cell) = native.cell().and_then(|cell| cell.downcast::<NSPopUpButtonCell>().ok()) {
                cell.setArrowPosition(NSPopUpArrowPosition::NoArrow);
            }
            native.invalidateIntrinsicContentSize();
        }
        self
    }

    pub fn toolbar_style(self) -> Self {
        header_menu_style(&self.native);
        self
    }

    pub fn items(self, values: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        self.set_items(values);
        self
    }

    pub fn set_items(&self, values: impl IntoIterator<Item = impl AsRef<str>>) {
        self.set_sections([values]);
    }

    /// Choices in groups divided by native separators, such as a default above explicit
    /// values. Indices passed to and reported by the popup count choices only.
    pub fn sections(
        self,
        sections: impl IntoIterator<Item = impl IntoIterator<Item = impl AsRef<str>>>,
    ) -> Self {
        self.set_sections(sections);
        self
    }

    pub fn set_sections(
        &self,
        sections: impl IntoIterator<Item = impl IntoIterator<Item = impl AsRef<str>>>,
    ) {
        let mut titles = Vec::new();
        let mut positions = Vec::new();
        for section in sections {
            let start = titles.len();
            for value in section {
                if start > 0 && titles.len() == start {
                    titles.push(None);
                }
                positions.push(titles.len() as isize);
                titles.push(Some(value.as_ref().to_owned()));
            }
        }
        let separated = titles.len() != positions.len();
        let menu = self.native.menu().unwrap();
        let current = menu.itemArray();
        if current.len() == titles.len()
            && current.iter().zip(&titles).all(|(item, title)| match title {
                Some(title) => !item.isSeparatorItem() && item.title().to_string() == *title,
                None => item.isSeparatorItem(),
            })
        {
            return;
        }
        self.native.removeAllItems();
        for title in titles {
            let item = match title {
                // addItemWithTitle merges duplicate titles, which breaks index-based choices.
                Some(title) => unsafe {
                    NSMenuItem::initWithTitle_action_keyEquivalent(
                        NSMenuItem::alloc(self.native.mtm()),
                        &NSString::from_str(&title),
                        None,
                        &NSString::from_str(""),
                    )
                },
                None => NSMenuItem::separatorItem(self.native.mtm()),
            };
            menu.addItem(&item);
        }
        *self.positions.borrow_mut() = if separated { positions } else { Vec::new() };
    }

    /// Let AppKit render a native menu badge beside a choice.
    pub fn set_item_badge(&self, index: usize, label: Option<&str>) {
        use objc2::AnyThread;
        use objc2_foundation::NSObjectProtocol;
        let Some(item) = self.native.itemAtIndex(self.position(index)) else {
            return;
        };
        if !item.respondsToSelector(objc2::sel!(setBadge:)) {
            return;
        }
        if item
            .badge()
            .and_then(|badge| badge.stringValue())
            .map(|s| s.to_string())
            .as_deref()
            == label
        {
            return;
        }
        let badge = label.map(|label| {
            objc2_app_kit::NSMenuItemBadge::initWithString(
                objc2_app_kit::NSMenuItemBadge::alloc(),
                &NSString::from_str(label),
            )
        });
        item.setBadge(badge.as_deref());
    }

    pub fn set_selected(&self, index: usize) {
        let position = self.position(index);
        if self.native.indexOfSelectedItem() != position {
            self.native.selectItemAtIndex(position);
        }
    }

    pub fn selected(&self) -> Option<usize> {
        choice(&self.positions.borrow(), self.native.indexOfSelectedItem())
    }

    pub fn on_change(self, mut f: impl FnMut(usize) + 'static) -> Self {
        let positions = self.positions.clone();
        self.target.set(move |sender| {
            if let Some(control) = sender.downcast_ref::<NSPopUpButton>() {
                let index = {
                    let positions = positions.borrow();
                    choice(&positions, control.indexOfSelectedItem())
                };
                if let Some(index) = index {
                    f(index);
                }
            }
        });
        self
    }
}
/// The choice at a menu index, skipping separators.
fn choice(positions: &[isize], position: isize) -> Option<usize> {
    if positions.is_empty() {
        usize::try_from(position).ok()
    } else {
        positions.iter().position(|&p| p == position)
    }
}
native_control!(Popup, NSPopUpButton, ns_popup_button);

pub struct SegmentedControl {
    native: Retained<NSSegmentedControl>,
    target: Retained<ActionTarget>,
}
impl SegmentedControl {
    pub fn new(ui: &Ui, labels: &[&str]) -> Self {
        let native = NSSegmentedControl::new(ui.mtm());
        native.setSegmentCount(labels.len() as isize);
        for (index, label) in labels.iter().enumerate() {
            native.setLabel_forSegment(&NSString::from_str(label), index as isize);
        }
        let target = ActionTarget::new(ui);
        target.attach(&native);
        Self { native, target }
    }

    /// Text choices with optional SF Symbols alongside their labels.
    pub fn choices(ui: &Ui, segments: &[(&str, Option<&str>)]) -> Self {
        let labels: Vec<_> = segments.iter().map(|(label, _)| *label).collect();
        let control = Self::new(ui, &labels);
        control.native.setTrackingMode(NSSegmentSwitchTracking::SelectOne);
        // Capsule uses AppKit's rounded, neutral selection treatment.
        control.native.setSegmentStyle(NSSegmentStyle::Rounded);
        control.native.setControlSize(NSControlSize::Large);
        for (index, (label, symbol)) in segments.iter().enumerate() {
            if let Some(symbol) = symbol {
                let description = NSString::from_str(label);
                if let Some(image) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                    &NSString::from_str(symbol),
                    Some(&description),
                ) {
                    control.native.setImage_forSegment(Some(&image), index as isize);
                }
            }
        }
        control
    }

    pub fn selected(&self) -> Option<usize> { usize::try_from(self.native.selectedSegment()).ok() }

    /// Segments drawn as SF Symbols, each named by `label` for VoiceOver and help tags.
    /// A symbol missing on this system falls back to its label.
    pub fn symbols(ui: &Ui, segments: &[(&str, &str)]) -> Self {
        let control = Self::new(ui, &[]);
        let native = &control.native;
        native.setSegmentCount(segments.len() as isize);
        for (index, (symbol, label)) in segments.iter().enumerate() {
            let segment = index as isize;
            let label = NSString::from_str(label);
            match NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &NSString::from_str(symbol),
                Some(&label),
            ) {
                Some(image) => {
                    native.setImage_forSegment(Some(&image), segment);
                    native.setWidth_forSegment(32.0, segment);
                }
                None => native.setLabel_forSegment(&label, segment),
            }
            native.setToolTip_forSegment(Some(&label), segment);
        }
        control
    }

    pub fn set_selected(&self, index: usize) {
        if self.native.selectedSegment() != index as isize {
            self.native.setSelectedSegment(index as isize);
        }
    }

    pub fn on_change(self, mut f: impl FnMut(usize) + 'static) -> Self {
        self.target.set(move |sender| {
            if let Some(control) = sender.downcast_ref::<NSSegmentedControl>() {
                if let Ok(index) = usize::try_from(control.selectedSegment()) {
                    f(index);
                }
            }
        });
        self
    }
}
native_control!(SegmentedControl, NSSegmentedControl, ns_segmented_control);

pub struct ComboBox {
    native: Retained<NSComboBox>,
    target: Retained<ActionTarget>,
}
impl ComboBox {
    pub fn new(ui: &Ui) -> Self {
        let native = NSComboBox::new(ui.mtm());
        let target = ActionTarget::new(ui);
        target.attach(&native);
        Self { native, target }
    }

    pub fn items(self, values: &[&str]) -> Self {
        let strings: Vec<_> = values.iter().map(|v| NSString::from_str(v)).collect();
        let objects: Vec<&AnyObject> = strings.iter().map(|v| &**v as &AnyObject).collect();
        unsafe {
            self.native.addItemsWithObjectValues(&NSArray::from_slice(&objects));
        }
        self
    }

    pub fn set_value(&self, value: &str) {
        if self.native.stringValue().to_string() != value {
            self.native.setStringValue(&NSString::from_str(value));
        }
    }

    pub fn on_change(self, mut f: impl FnMut(String) + 'static) -> Self {
        self.target.set(move |sender| {
            if let Some(control) = sender.downcast_ref::<NSComboBox>() {
                f(control.stringValue().to_string());
            }
        });
        self
    }
}
native_control!(ComboBox, NSComboBox, ns_combo_box);

/// A native popup with selections and badges addressed by value.
pub struct ChoicePopup<T> {
    popup: Popup,
    choices: Rc<RefCell<Vec<T>>>,
}

impl<T: Clone + PartialEq + 'static> ChoicePopup<T> {
    pub fn new(
        ui: &Ui,
        choices: impl IntoIterator<Item = (impl AsRef<str>, T)>,
        mut change: impl FnMut(T) + 'static,
    ) -> Self {
        let values: Rc<RefCell<Vec<T>>> = Rc::default();
        let callbacks = values.clone();
        let popup = Popup::new(ui).on_change(move |index| {
            let value = callbacks.borrow().get(index).cloned();
            if let Some(value) = value {
                change(value);
            }
        });
        let control = Self { popup, choices: values };
        control.set_sections([choices]);
        control
    }

    pub fn set_sections<L: AsRef<str>>(
        &self,
        sections: impl IntoIterator<Item = impl IntoIterator<Item = (L, T)>>,
    ) {
        let selected = self.selected();
        let mut values = Vec::new();
        let labels: Vec<Vec<L>> = sections.into_iter().map(|section| {
            section.into_iter().map(|(label, value)| {
                values.push(value);
                label
            }).collect()
        }).collect();
        self.popup.set_sections(labels);
        *self.choices.borrow_mut() = values;
        if let Some(selected) = selected {
            self.select_or_first(&selected);
        }
    }

    pub fn selected(&self) -> Option<T> {
        self.choices.borrow().get(self.popup.selected()?).cloned()
    }

    pub fn set_selected(&self, value: Option<&T>) {
        if let Some(index) = value.and_then(|value| self.index(value)) {
            self.popup.set_selected(index);
        } else {
            self.popup.ns_popup_button().selectItem(None);
        }
    }

    pub fn select_or_first(&self, value: &T) {
        self.popup.set_selected(self.index(value).unwrap_or(0));
    }

    pub fn set_badge(&self, value: &T, label: Option<&str>) {
        if let Some(index) = self.index(value) {
            self.popup.set_item_badge(index, label);
        }
    }

    fn index(&self, value: &T) -> Option<usize> {
        self.choices.borrow().iter().position(|choice| choice == value)
    }
}

impl<T: 'static> NativeView for ChoicePopup<T> {
    fn ns_view(&self) -> &NSView { self.popup.ns_view() }
}

/// A choice that follows a contextual value until the user selects an override.
pub struct FollowingPopup<T> {
    content: crate::ui::layout::VStack,
    popup: Rc<Popup>,
    caption: Rc<crate::ui::text::Caption>,
    choices: Rc<[(&'static str, T)]>,
    badge: &'static str,
    describe: fn(&str) -> String,
}

impl<T: Clone + PartialEq + 'static> FollowingPopup<T> {
    pub fn new(
        ui: &Ui,
        title: &str,
        (source, badge, describe): (&'static str, &'static str, fn(&str) -> String),
        choices: Vec<(&'static str, T)>,
        mut change: impl FnMut(Option<T>) + 'static,
    ) -> Self {
        use crate::ui::layout::{HStack, Spacer, VStack};
        use crate::ui::text::Caption;

        let choices: Rc<[_]> = choices.into();
        let values = choices.clone();
        let popup = Rc::new(
            Popup::new(ui)
                .sections([vec![source], choices.iter().map(|(label, _)| *label).collect()])
                .on_change(move |index| {
                    change(index.checked_sub(1).and_then(|index| values.get(index)).map(|(_, value)| value.clone()));
                }),
        );
        popup.accessibility_label(title);
        let caption = Rc::new(Caption::new(ui, ""));
        caption.ns_text_field().setAlignment(NSTextAlignment::Right);
        let content = VStack::new(ui)
            .spacing(3.0)
            .push(HStack::new(ui).push(Spacer::new(ui)).push(popup.clone()))
            .push(caption.clone());
        Self { content, popup, caption, choices, badge, describe }
    }

    pub fn set_values(&self, current: Option<&T>, followed: &T) {
        let position = |value: &T| self.choices.iter().position(|(_, choice)| choice == value);
        let default = position(followed);
        for index in 0..self.choices.len() {
            self.popup.set_item_badge(index + 1, (default == Some(index)).then_some(self.badge));
        }
        self.popup.set_selected(current.and_then(position).map_or(0, |index| index + 1));
        let label = default.map_or("", |index| self.choices[index].0);
        self.caption.set_text(&(self.describe)(label));
        self.caption.set_hidden(current.is_some());
    }

    pub fn popup_view(&self) -> &NSView { self.popup.ns_view() }
}

impl<T: 'static> NativeView for FollowingPopup<T> {
    fn ns_view(&self) -> &NSView { self.content.ns_view() }
}
