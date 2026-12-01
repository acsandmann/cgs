use std::ptr::{self, NonNull};

use objc2_core_foundation::{CFRetained, CFType, CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGContext;
use objc2_quartz_core::{CALayer, CATransaction};

use super::private::{G_CONNECTION, SLSFlushWindowContentRegion, SLWindowContextCreate};
pub fn render_layer_to_cgs_window(window_id: u32, size: CGSize, layer: &CALayer) {
    unsafe {
        let ctx: *mut CGContext =
            SLWindowContextCreate(*G_CONNECTION, window_id, ptr::null_mut() as *mut CFType);
        let Some(ctx) = NonNull::new(ctx) else {
            return;
        };
        let ctx = CFRetained::from_raw(ctx);
        let clear = CGRect::new(CGPoint::new(0.0, 0.0), size);
        CGContext::clear_rect(Some(&*ctx), clear);
        CGContext::save_g_state(Some(&*ctx));
        CGContext::translate_ctm(Some(&*ctx), 0.0, size.height);
        CGContext::scale_ctm(Some(&*ctx), 1.0, -1.0);
        layer.renderInContext(&*ctx);
        CGContext::restore_g_state(Some(&*ctx));
        CGContext::flush(Some(&*ctx));
        SLSFlushWindowContentRegion(*G_CONNECTION, window_id, ptr::null_mut());
    }
}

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


/// Owns a SkyLight compositor window with a Core Animation layer attached.
pub struct LayerWindow {
    window: super::CgsWindow,
    context: objc2::rc::Retained<objc2::runtime::AnyObject>,
}

impl LayerWindow {
    pub fn supported() -> bool {
        attachment().is_some() && objc2::runtime::AnyClass::get(c"CAContext").is_some()
    }

    pub fn new(frame: CGRect, layer: &CALayer) -> Result<Self, super::CgsWindowError> {
        Self::new_with_bridge(frame, layer, false)
    }

    /// Keep WMBridge enabled for ordering relative to managed application windows.
    pub fn new_managed(frame: CGRect, layer: &CALayer) -> Result<Self, super::CgsWindowError> {
        Self::new_with_bridge(frame, layer, true)
    }

    fn new_with_bridge(frame: CGRect, layer: &CALayer, managed: bool) -> Result<Self, super::CgsWindowError> {
        use objc2::{msg_send, rc::Retained, runtime::{AnyClass, AnyObject}};
        use objc2_core_graphics::CGError;
        let unavailable = || super::CgsWindowError::Window(CGError(1000));
        let attach = attachment().ok_or_else(unavailable)?;
        let class = AnyClass::get(c"CAContext").ok_or_else(unavailable)?;
        let connection = *super::G_CONNECTION;
        let context: Option<Retained<AnyObject>> = unsafe {
            msg_send![class, contextWithCGSConnection: connection as u32, options: Option::<&AnyObject>::None]
        };
        let native = Self {
            context: context.ok_or_else(unavailable)?,
            window: if managed {
                super::CgsWindow::compositor_with_options(frame, 0., 5, 1 << 18, 13)?
            } else {
                super::CgsWindow::compositor(frame, 0., 5, 1 << 18)?
            },
        };
        unsafe {
            let _: () = msg_send![&native.context, setLayer: layer];
            super::cg_ok(attach(connection, native.window.id(), &native.context))
                .map_err(super::CgsWindowError::Window)?;
        }
        native.window.set_opacity(false)?;
        native.window.disable_shadow();
        Ok(native)
    }

    pub fn window(&self) -> &super::CgsWindow { &self.window }
}

impl Drop for LayerWindow {
    fn drop(&mut self) {
        unsafe {
            let _: () = objc2::msg_send![&self.context, setLayer: Option::<&CALayer>::None];
            let _: () = objc2::msg_send![&self.context, invalidate];
        }
    }
}

type Attach = unsafe extern "C" fn(i32, u32, &objc2::runtime::AnyObject) -> objc2_core_graphics::CGError;

fn attachment() -> Option<Attach> {
    static ATTACH: std::sync::OnceLock<Option<Attach>> = std::sync::OnceLock::new();
    *ATTACH.get_or_init(|| unsafe {
        let symbol = libc::dlsym(libc::RTLD_DEFAULT, c"SLSSetWindowLayerContext".as_ptr());
        (!symbol.is_null()).then(|| std::mem::transmute::<*mut std::ffi::c_void, Attach>(symbol))
    })
}
