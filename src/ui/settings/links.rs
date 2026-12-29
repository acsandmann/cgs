use objc2_app_kit::{NSAccessibility, NSView};
use objc2_foundation::NSString;

use crate::ui::Ui;
use crate::ui::collection::SettingsList;
use crate::ui::view::NativeView;

/// A destination on another settings page, with its current state as a trailing summary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsLink {
    pub title: String,
    /// An SF Symbol name.
    pub symbol: String,
    pub summary: String,
}

/// A card of cross-page links. One click opens a row, and the enclosing page scrolls.
pub struct SettingsLinkList(SettingsList<SettingsLink>);
impl SettingsLinkList {
    /// `on_open` receives the index of the opened link.
    pub fn new(ui: &Ui, accessibility_label: &str, on_open: impl FnMut(usize) + 'static) -> Self {
        let title = |link: &SettingsLink| link.title.clone();
        let list = SettingsList::new(ui, title, |link| link.summary.clone())
            .navigation()
            .trailing_summary()
            .full_length()
            .symbols(|link| link.symbol.clone())
            .on_open(on_open);
        let label = NSString::from_str(accessibility_label);
        list.ns_table_view().setAccessibilityLabel(Some(&label));
        Self(list)
    }

    /// Render flush inside an enclosing settings card without a nested border.
    pub fn set_embedded(&self) { self.0.set_embedded(); }

    /// Replace the links, unless they already match.
    pub fn set_links(&self, links: &[SettingsLink]) { self.0.set_rows_if_changed(links.to_vec()); }
}
impl NativeView for SettingsLinkList {
    fn ns_view(&self) -> &NSView { self.0.ns_view() }
}
