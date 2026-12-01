use std::ptr::NonNull;

use objc2_core_foundation::{CFRetained, CFType, CGPoint, CGRect};
use objc2_core_graphics::CGError;
use objc2_quartz_core::CATransform3D;

use super::private::{
    G_CONNECTION, SLSTransactionCommit, SLSTransactionCreate, SLSTransactionMoveWindowWithGroup,
    SLSTransactionOrderWindow, SLSTransactionSetSurfaceBounds, SLSTransactionSetWindowAlpha,
    SLSTransactionSetWindowLevel, SLSTransactionSetWindowShape, SLSTransactionSetWindowSubLevel,
    SLSTransactionSetWindowTransform3D,
};
use super::window::{CFRegion, CgsWindow, CgsWindowError};

/// A batch of compositor geometry changes committed atomically to WindowServer.
#[must_use = "a WindowTransaction has no effect until it is committed"]
pub struct WindowTransaction {
    transaction: CFRetained<CFType>,
}

impl WindowTransaction {
    pub fn new() -> Result<Self, CgsWindowError> {
        let transaction = unsafe { SLSTransactionCreate(*G_CONNECTION) };
        let transaction =
            NonNull::new(transaction).ok_or(CgsWindowError::Surface(CGError(1000)))?;
        Ok(Self {
            transaction: unsafe { CFRetained::from_raw(transaction) },
        })
    }

    /// Queue both the window shape and its position in this transaction.
    pub fn set_rounded_frame(
        &self,
        window: &CgsWindow,
        frame: CGRect,
        corner_radius: f64,
    ) -> Result<(), CgsWindowError> {
        let region = CFRegion::from_rounded_rect(frame.size, corner_radius)
            .map_err(CgsWindowError::Region)?;
        unsafe {
            SLSTransactionSetWindowShape(
                self.as_ptr(),
                window.id(),
                frame.origin.x as f32,
                frame.origin.y as f32,
                region.as_ptr(),
            )
        };
        unsafe { SLSTransactionMoveWindowWithGroup(self.as_ptr(), window.id(), frame.origin) };
        Ok(())
    }

    pub fn move_window(&self, window: &CgsWindow, origin: CGPoint) {
        unsafe { SLSTransactionMoveWindowWithGroup(self.as_ptr(), window.id(), origin) };
    }

    /// Place the window's content through `transform`, a forward map from window points to
    /// screen points, both relative to the window origin. WindowServer applies perspective.
    pub fn set_transform(&self, window: &CgsWindow, transform: CATransform3D) {
        let inverse = transform.invert();
        unsafe { SLSTransactionSetWindowTransform3D(self.as_ptr(), window.id(), &inverse) };
    }

    pub fn set_alpha(&self, window: &CgsWindow, alpha: f32) {
        unsafe { SLSTransactionSetWindowAlpha(self.as_ptr(), window.id(), alpha) };
    }

    /// Order `window` directly above `relative` (both ordered in by the commit).
    pub fn order_above(&self, window: &CgsWindow, relative: &CgsWindow) {
        self.order_relative(window, relative.id(), false);
    }

    /// Queue ordering relative to another on-screen window in the same batch.
    pub fn order_relative(&self, window: &CgsWindow, relative: u32, below: bool) {
        unsafe { SLSTransactionOrderWindow(self.as_ptr(), window.id(), if below { -1 } else { 1 }, relative) };
    }

    pub fn set_level(&self, window: &CgsWindow, level: i32, sublevel: i32) -> Result<(), CgsWindowError> {
        unsafe {
            super::cg_ok(SLSTransactionSetWindowLevel(self.as_ptr(), window.id(), level))
                .and_then(|_| super::cg_ok(SLSTransactionSetWindowSubLevel(self.as_ptr(), window.id(), sublevel)))
                .map_err(CgsWindowError::Level)
        }
    }

    pub(crate) fn set_surface_bounds(&self, window_id: u32, surface_id: u32, bounds: CGRect) {
        unsafe { SLSTransactionSetSurfaceBounds(self.as_ptr(), window_id, surface_id, bounds) };
    }

    pub fn commit(self) { unsafe { SLSTransactionCommit(self.as_ptr(), 0) } }

    fn as_ptr(&self) -> *mut CFType { CFRetained::as_ptr(&self.transaction).as_ptr() }
}
