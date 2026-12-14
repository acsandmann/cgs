//! SkyLight windows and connections. The compositor feature adds layer-backed
//! windows, surfaces and transactions.

mod private;
mod window;
pub use private::G_CONNECTION;
pub use window::{CgsWindow, CgsWindowError};

#[cfg(feature = "compositor")]
mod layer;
#[cfg(feature = "compositor")]
mod surface;
#[cfg(feature = "compositor")]
mod transaction;

#[cfg(feature = "compositor")]
pub use crate::layers::{LayerTransaction, backdrop_blur, release_layer_tree, with_disabled_actions};
#[cfg(feature = "compositor")]
pub use layer::{LayerWindow, render_layer_to_cgs_window};
#[cfg(feature = "compositor")]
pub use surface::WindowSurface;
#[cfg(feature = "compositor")]
pub use transaction::WindowTransaction;

fn cg_ok(error: objc2_core_graphics::CGError) -> Result<(), objc2_core_graphics::CGError> {
    if error == objc2_core_graphics::CGError::Success {
        Ok(())
    } else {
        Err(error)
    }
}

pub fn main_connection() -> i32 { unsafe { private::SLSMainConnectionID() } }
