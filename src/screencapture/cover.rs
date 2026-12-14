use std::collections::HashSet;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQoS, DispatchQueue, GlobalQueueIdentifier};
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGColor, CGImage, CGPreflightScreenCaptureAccess};
use objc2_foundation::NSArray;
use objc2_quartz_core::CALayer;
use objc2_screen_capture_kit::{
    SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration,
};

use crate::compositor::{
    CgsWindow, CgsWindowError, LayerTransaction, WindowSurface, WindowTransaction,
    with_disabled_actions,
};

struct CoverSurface {
    surface: WindowSurface,
    root: Retained<CALayer>,
    pixels: (usize, usize),
}

// Synchronized by Mutex; cleared in OpaqueCover::drop before CgsWindow drops.
unsafe impl Send for CoverSurface {}

type WeakSurface = Weak<Mutex<Option<CoverSurface>>>;

fn pixel_size(size: CGSize, scale: f64) -> (usize, usize) {
    (
        (size.width * scale).round().max(1.0) as usize,
        (size.height * scale).round().max(1.0) as usize,
    )
}

fn paint_surface(surface: &WeakSurface, pixels: (usize, usize), image: Option<&CGImage>) {
    let Some(cell) = surface.upgrade() else { return };
    let guard = cell.lock().unwrap();
    let Some(s) = guard.as_ref().filter(|s| s.pixels == pixels) else {
        return;
    };
    let _tx = LayerTransaction::disabled().flush_on_commit();
    unsafe {
        s.root
            .setContents(image.map(|img| &*(img as *const CGImage as *const AnyObject)));
    }
}

/// An opaque WindowServer cover window whose layer participates in occlusion
/// calculations and can be painted with the pixels behind excluded windows.
pub struct OpaqueCover {
    surface: Arc<Mutex<Option<CoverSurface>>>,
    window: CgsWindow,
    frame: CGRect,
    scale: f64,
}

unsafe impl Send for OpaqueCover {}

impl Drop for OpaqueCover {
    fn drop(&mut self) { *self.surface.lock().unwrap() = None; }
}

impl OpaqueCover {
    pub fn new(frame: CGRect, scale: f64, level: i32, tags: u64) -> Result<Self, CgsWindowError> {
        let window = CgsWindow::new_compositor(frame, 0.0)?;
        window.set_resolution(scale)?;
        window.set_opacity(true)?;
        window.set_level(level)?;
        window.set_tags(tags)?;
        window.disable_shadow();

        // Window opacity alone leaves this window out of occlusion calculations.
        // An opaque layer hosted by WindowServer makes the cover participate.
        let bounds = CGRect::new(CGPoint::ZERO, frame.size);
        let root = CALayer::layer();
        root.setFrame(bounds);
        root.setContentsScale(scale);
        root.setOpaque(true);
        root.setBackgroundColor(Some(&CGColor::new_generic_gray(0.0, 1.0)));
        let surface = WindowSurface::new_scaled(window.id(), bounds, &root, scale)?;
        surface.flush();
        window.order_above(None)?;
        let pixels = pixel_size(frame.size, scale);
        Ok(Self {
            surface: Arc::new(Mutex::new(Some(CoverSurface { surface, root, pixels }))),
            window,
            frame,
            scale,
        })
    }

    pub fn frame(&self) -> CGRect { self.frame }

    pub fn scale(&self) -> f64 { self.scale }

    pub fn set_frame(&mut self, frame: CGRect) -> Result<(), CgsWindowError> {
        if frame == self.frame {
            return Ok(());
        }
        let tx = WindowTransaction::new()?;
        if frame.size == self.frame.size {
            tx.move_window(&self.window, frame.origin);
        } else {
            let bounds = CGRect::new(CGPoint::ZERO, frame.size);
            tx.set_rounded_frame(&self.window, frame, 0.0)?;
            if let Some(s) = self.surface.lock().unwrap().as_mut() {
                s.surface.set_bounds_in(&tx, bounds);
                with_disabled_actions(|| s.root.setFrame(bounds));
                s.surface.flush();
                s.pixels = pixel_size(frame.size, self.scale);
            }
        }
        tx.commit();
        self.frame = frame;
        Ok(())
    }
}

/// Debounces ScreenCaptureKit region captures and paints them onto `OpaqueCover`s.
#[derive(Default)]
pub struct CoverPainter {
    generation: Arc<AtomicU64>,
}

impl Drop for CoverPainter {
    fn drop(&mut self) { self.cancel(); }
}

impl CoverPainter {
    pub fn cancel(&self) { self.generation.fetch_add(1, Ordering::Relaxed); }

    pub fn schedule<'a>(
        &self,
        delay: Duration,
        covers: impl IntoIterator<Item = (u32, CGRect, &'a OpaqueCover)>,
        excluded: HashSet<u32>,
        max_layer: isize,
    ) {
        let expected = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
        let strips: Vec<_> = covers
            .into_iter()
            .map(|(display, rect, c)| {
                (
                    display,
                    rect,
                    Arc::downgrade(&c.surface),
                    pixel_size(c.frame.size, c.scale),
                )
            })
            .collect();
        if strips.is_empty() {
            return;
        }
        let generation = self.generation.clone();
        let run = move || {
            if generation.load(Ordering::Relaxed) == expected {
                capture_strips(strips, excluded, max_layer, generation, expected);
            }
        };
        if delay.is_zero() {
            run();
        } else {
            let _ = DispatchQueue::global_queue(GlobalQueueIdentifier::QualityOfService(
                DispatchQoS::Utility,
            ))
            .after(delay.try_into().unwrap(), run);
        }
    }
}

fn capture_strips(
    strips: Vec<(u32, CGRect, WeakSurface, (usize, usize))>,
    excluded_ids: HashSet<u32>,
    max_layer: isize,
    generation: Arc<AtomicU64>,
    expected: u64,
) {
    if !CGPreflightScreenCaptureAccess() {
        for (_, _, surface, pixels) in strips {
            paint_surface(&surface, pixels, None);
        }
        return;
    }
    let discovery = RcBlock::new(move |content: *mut SCShareableContent, _| {
        if generation.load(Ordering::Relaxed) != expected {
            return;
        }
        let Some(content) = (unsafe { content.as_ref() }) else {
            for (_, _, surface, pixels) in &strips {
                paint_surface(surface, *pixels, None);
            }
            return;
        };
        let (displays, windows) = unsafe { (content.displays(), content.windows()) };
        let excluded: Vec<_> = windows
            .iter()
            .filter(|w| unsafe {
                w.windowLayer() >= max_layer || excluded_ids.contains(&w.windowID())
            })
            .collect();
        let excluded = NSArray::from_retained_slice(&excluded);
        for (display_id, rect, surface, pixels) in &strips {
            let Some(display) = displays.iter().find(|d| unsafe { d.displayID() } == *display_id)
            else {
                paint_surface(surface, *pixels, None);
                continue;
            };
            let (w, h) = *pixels;
            let (surface, generation) = (surface.clone(), generation.clone());
            let cb = RcBlock::new(move |image: *mut CGImage, _| {
                if generation.load(Ordering::Relaxed) != expected {
                    return;
                }
                let image = NonNull::new(image).map(|p| unsafe { p.as_ref() }).filter(|img| {
                    CGImage::width(Some(img)) == w && CGImage::height(Some(img)) == h
                });
                paint_surface(&surface, (w, h), image);
            });
            unsafe {
                let filter = SCContentFilter::initWithDisplay_excludingWindows(
                    SCContentFilter::alloc(),
                    &display,
                    &excluded,
                );
                filter.setIncludeMenuBar(false);
                let config = SCStreamConfiguration::new();
                config.setSourceRect(*rect);
                config.setWidth(w);
                config.setHeight(h);
                config.setShowsCursor(false);
                SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
                    &filter,
                    &config,
                    Some(&cb),
                );
            }
        }
    });
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            false,
            true,
            &discovery,
        );
    }
}
