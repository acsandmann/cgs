//! Core Animation layer utilities shared by AppKit and the compositor.

mod backdrop;

pub use backdrop::backdrop_blur;
#[cfg(feature = "switcher")]
pub(crate) use backdrop::blur_filters;
#[cfg(feature = "ui")]
pub(crate) use backdrop::{backdrop_scale, progressive_backdrop};
use objc2_quartz_core::{CALayer, CATransaction};

/// Nested layer changes commit together; only a scope requesting a flush flushes.
pub struct LayerTransaction {
    flush: bool,
}
impl LayerTransaction {
    pub fn disabled() -> Self {
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        Self { flush: false }
    }

    pub fn flush_on_commit(mut self) -> Self {
        self.flush = true;
        self
    }
}
impl Drop for LayerTransaction {
    fn drop(&mut self) {
        CATransaction::commit();
        if self.flush {
            CATransaction::flush();
        }
    }
}

pub fn with_disabled_actions<F, R>(f: F) -> R
where F: FnOnce() -> R {
    let _transaction = LayerTransaction::disabled();
    f()
}

pub fn release_layer_tree(root: &CALayer) {
    root.removeAllAnimations();
    unsafe {
        root.setContents(None);
    }
    unsafe {
        root.setMask(None);
    }
    if let Some(children) = unsafe { root.sublayers() } {
        // Core Animation may return a live array; snapshot before detaching siblings.
        let children: Vec<_> = children.iter().collect();
        for child in children {
            release_layer_tree(&child);
            child.removeFromSuperlayer();
        }
    }
}
