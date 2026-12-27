//! Native AppKit views, controls, windows, menus and settings.

mod bridge;
pub mod motion;

pub mod app;
pub mod collection;
pub mod controls;
pub mod drawing;
pub mod feedback;
pub mod image;
pub mod input;
pub mod layout;
pub mod menu;
pub mod navigation;
pub mod settings;
pub mod style;
pub mod tabs;
pub mod text;
#[cfg(feature = "updates")]
pub mod updates;
pub mod view;
pub mod window;

pub use objc2::MainThreadMarker;
pub use objc2::rc::Weak;
pub use objc2_core_foundation::{CGPoint, CGRect, CGSize};
pub use objc2_foundation::NSEdgeInsets as Insets;

#[derive(Clone, Copy)]
pub struct Ui {
    mtm: MainThreadMarker,
}
impl Ui {
    pub fn new(mtm: MainThreadMarker) -> Self { Self { mtm } }

    pub fn mtm(&self) -> MainThreadMarker { self.mtm }
}
