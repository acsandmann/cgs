//! Native macOS building blocks. Enable only the features your application uses.
//! See the README for the feature and module map.

#[cfg(feature = "window-server")]
pub mod compositor;
#[cfg(feature = "layers")]
pub mod layers;
#[cfg(any(feature = "cover", feature = "screencapture"))]
pub mod screencapture;
#[cfg(feature = "service")]
pub mod service;
#[cfg(feature = "switcher")]
pub mod switcher;
#[cfg(feature = "ui")]
pub mod ui;
#[cfg(feature = "updates")]
pub mod updates;

#[cfg(any(feature = "layers", feature = "window-server"))]
pub use objc2_core_foundation::{CGPoint, CGRect, CGSize};
