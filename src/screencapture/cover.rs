//! Order click-through wallpaper covers directly above parked windows on their
//! exact `(level, sublevel)` plane so live applications, higher-sublevel
//! overlays, floating windows, and Finder desktop icons remain visible and
//! interactive.
use std::collections::HashSet;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQoS, DispatchQueue, GlobalQueueIdentifier};
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_core_foundation::{
    CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColor, CGContext, CGImage, CGImageAlphaInfo,
    CGPreflightScreenCaptureAccess, CGRectMakeWithDictionaryRepresentation,
    CGWindowListCopyWindowInfo, CGWindowListOption, kCGDesktopWindowLevel,
    kCGFloatingWindowLevel, kCGNormalWindowLevel, kCGNullWindowID, kCGWindowBounds,
    kCGWindowLayer, kCGWindowNumber, kCGWindowOwnerPID,
};
use objc2_foundation::NSArray;
use objc2_quartz_core::CALayer;
use objc2_screen_capture_kit::{
    SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration, SCWindow,
};

use crate::compositor::{CgsWindow, CgsWindowError, WindowSurface, with_disabled_actions};

const SHADOW_MARGIN: f64 = 40.0;
const ICON_PADDING: f64 = 6.0;

// SkyLight window tag bits.
const CLEAR_TAGS: u64 = (1 << 0) | (1 << 1); // DOCUMENT | FLOATING
const SET_TAGS: u64 = (1 << 3) // DISABLE_SHADOW
    | (1 << 9)  // IGNORE_FOR_EVENTS
    | (1 << 15) // AVOIDS_ACTIVATION
    | (1 << 16) // PREVENTS_ACTIVATION
    | (1 << 18) // IGNORES_CYCLE
    | (1 << 21) // IGNORE_AS_FRONT_WINDOW
    | (1 << 38); // IGNORE_FOR_EXPOSE

fn rect_intersection(a: CGRect, b: CGRect) -> CGRect {
    let min_x = a.min().x.max(b.min().x);
    let max_x = a.max().x.min(b.max().x);
    let min_y = a.min().y.max(b.min().y);
    let max_y = a.max().y.min(b.max().y);
    CGRect::new(
        CGPoint::new(min_x, min_y),
        CGSize::new((max_x - min_x).max(0.), (max_y - min_y).max(0.)),
    )
}

fn rects_overlap(a: CGRect, b: CGRect) -> bool {
    a.min().x < b.max().x
        && a.max().x > b.min().x
        && a.min().y < b.max().y
        && a.max().y > b.min().y
}

fn rect_contains(outer: CGRect, inner: CGRect) -> bool {
    outer.min().x <= inner.min().x
        && outer.min().y <= inner.min().y
        && outer.max().x >= inner.max().x
        && outer.max().y >= inner.max().y
}

#[derive(Debug, Clone, Copy)]
struct StackedWindow {
    id: u32,
    level: i32,
    bounds: CGRect,
}

fn get_num(dict: &CFDictionary<CFString, CFType>, key: &'static CFString) -> Option<i64> {
    dict.get(key)?.downcast::<CFNumber>().ok()?.as_i64()
}

/// On-screen app-level windows in WindowServer's front-to-back `(level, sublevel, z)`
/// order, excluding this process, desktop layers, and floating/system windows.
fn app_window_stack() -> Vec<StackedWindow> {
    let own_pid = i64::from(std::process::id());
    let Some(list) =
        CGWindowListCopyWindowInfo(CGWindowListOption::OptionOnScreenOnly, kCGNullWindowID)
    else {
        return Vec::new();
    };
    let list: CFRetained<CFArray<CFDictionary<CFString, CFType>>> =
        unsafe { CFRetained::cast_unchecked(list) };
    list.iter()
        .filter_map(|entry| {
            let level = get_num(&entry, unsafe { kCGWindowLayer })? as i32;
            if !(kCGNormalWindowLevel..kCGFloatingWindowLevel).contains(&level)
                || get_num(&entry, unsafe { kCGWindowOwnerPID })? == own_pid
            {
                return None;
            }
            let id = get_num(&entry, unsafe { kCGWindowNumber })? as u32;
            let dict = entry.get(unsafe { kCGWindowBounds })?.downcast::<CFDictionary>().ok()?;
            let mut bounds = CGRect::ZERO;
            unsafe { CGRectMakeWithDictionaryRepresentation(Some(&dict), &mut bounds) }
                .then_some(StackedWindow { id, level, bounds })
        })
        .collect()
}

struct PaintedCover {
    surface: WindowSurface,
    root: Retained<CALayer>,
    window: CgsWindow,
    frame: CGRect,
    plane: Option<(i32, i32)>,
    ordered: bool,
}

// All access, including teardown, is serialized by the cover's mutex.
unsafe impl Send for PaintedCover {}

impl PaintedCover {
    fn new(frame: CGRect, scale: f64, image: &CGImage) -> Result<Self, CgsWindowError> {
        // new_compositor disables WMBridge, causing the window to stay above
        // normal apps even after a relative order. Use a regular window and
        // attach the same CA surface to it.
        let window = CgsWindow::new(frame)?;
        window.set_resolution(scale)?;
        window.set_opacity(true)?;
        window.clear_tags(CLEAR_TAGS)?;
        window.set_tags(SET_TAGS)?;
        window.disable_shadow();
        let bounds = CGRect::new(CGPoint::ZERO, frame.size);
        let root = CALayer::layer();
        root.setFrame(bounds);
        root.setContentsScale(scale);
        // WindowServer requires a solid backing even with an opaque CGImage so
        // parked windows behind it are reported as occluded. Install the image
        // before ordering in, so the backing is never shown.
        root.setOpaque(true);
        root.setBackgroundColor(Some(&CGColor::new_generic_gray(0.5, 1.)));
        let surface = WindowSurface::new_scaled(window.id(), bounds, &root, scale)?;
        let cover = Self {
            surface,
            root,
            window,
            frame,
            plane: None,
            ordered: false,
        };
        cover.paint(image);
        Ok(cover)
    }

    fn paint(&self, image: &CGImage) {
        with_disabled_actions(|| unsafe {
            self.root.setContents(Some(&*(image as *const CGImage as *const AnyObject)));
        });
        self.surface.flush();
    }

    fn set_plane(&self, (level, sublevel): (i32, i32)) -> Result<(), CgsWindowError> {
        self.window.set_level(level)?;
        if sublevel != 0 {
            self.window.set_sublevel(sublevel)?;
        }
        Ok(())
    }

    fn order_out(&mut self) {
        if self.ordered {
            let _ = self.window.order_out();
            self.ordered = false;
        }
    }

    fn place(&mut self, anchor: Option<(u32, i32)>) {
        let Some((id, level)) = anchor else {
            self.order_out();
            return;
        };
        let plane = (level, CgsWindow::from_existing(id).sublevel());
        if self.plane != Some(plane) {
            if let Err(_error) = self.set_plane(plane) {
                self.plane = None;
                self.order_out();
                #[cfg(feature = "tracing")]
                tracing::debug!(error = ?_error, ?plane, "Parking cover plane unavailable");
                return;
            }
            self.plane = Some(plane);
        }
        match self.window.order_above(Some(id)) {
            Ok(()) => self.ordered = true,
            Err(_error) => {
                // The relative window may have disappeared between query and order.
                self.order_out();
                #[cfg(feature = "tracing")]
                tracing::debug!(error = ?_error, "Parking anchor unavailable");
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Geometry {
    strip: CGRect,
    physical: CGRect,
    scale: f64,
}

impl Geometry {
    // Border renderers can park a separate, untracked window over the app.
    // Only ignore windows that cross this edge and reveal nothing outside
    // the original strip. The shadow margin is not part of that test.
    fn parked_sliver(self, frame: CGRect) -> bool {
        let crosses_edge = if self.strip.origin.x == self.physical.origin.x {
            frame.origin.x < self.physical.origin.x
        } else {
            frame.max().x > self.physical.max().x
        };
        let visible = rect_intersection(frame, self.physical);
        crosses_edge
            && visible.size.width * visible.size.height > 0.
            && rect_contains(self.strip, visible)
    }

    fn frame(self) -> CGRect {
        let strip = self.strip;
        rect_intersection(
            CGRect::new(
                CGPoint::new(strip.origin.x - SHADOW_MARGIN, strip.origin.y - SHADOW_MARGIN),
                CGSize::new(
                    strip.size.width + 2. * SHADOW_MARGIN,
                    strip.size.height + 2. * SHADOW_MARGIN,
                ),
            ),
            self.physical,
        )
    }

    fn clear_frame(self, icons: &CGImage) -> Option<CGRect> {
        let width = CGImage::width(Some(icons));
        let height = CGImage::height(Some(icons));
        let mut alpha = vec![0u8; width * height];
        // The bitmap context borrows the buffer only for this draw.
        let context = unsafe {
            CGBitmapContextCreate(
                alpha.as_mut_ptr().cast(),
                width,
                height,
                8,
                width,
                None,
                CGImageAlphaInfo::Only.0,
            )
        }?;
        let bounds = CGRect::new(CGPoint::ZERO, CGSize::new(width as f64, height as f64));
        CGContext::draw_image(Some(&context), bounds, Some(icons));
        drop(context);
        self.clear_rect(width, height, &alpha)
    }

    fn clear_rect(self, width: usize, height: usize, alpha: &[u8]) -> Option<CGRect> {
        let mut frame = self.frame();
        let origin_y = frame.origin.y;
        let left = self.strip.origin.x == self.physical.origin.x;
        let pad_px = (ICON_PADDING * self.scale).round() as usize;
        let strip_start = ((self.strip.origin.y - origin_y) * self.scale)
            .floor()
            .clamp(0.0, height as f64) as usize;
        let strip_end = ((self.strip.max().y - origin_y) * self.scale)
            .ceil()
            .clamp(strip_start as f64, height as f64) as usize;

        // Trim horizontally across rows overlapping the strip (plus highlight padding).
        let horiz_start = strip_start.saturating_sub(pad_px);
        let horiz_end = (strip_end + pad_px).min(height);
        let clear = alpha[horiz_start * width..horiz_end * width]
            .chunks_exact(width)
            .map(|row| {
                if left {
                    row.iter().take_while(|&&a| a == 0).count()
                } else {
                    row.iter().rev().take_while(|&&a| a == 0).count()
                }
            })
            .min()?;
        if clear < width {
            // Leave room for Finder to highlight an unselected item.
            let available = clear as f64 / self.scale - ICON_PADDING;
            if available < self.strip.size.width {
                return None;
            }
            if !left {
                frame.origin.x = self.physical.max().x - available;
            }
            frame.size.width = available;
        }

        // Trim top/bottom shadow margins if an icon sits above or below the strip.
        let check_cols =
            ((frame.size.width + ICON_PADDING) * self.scale).ceil().min(width as f64) as usize;
        let cols = if left { 0..check_cols } else { width - check_cols..width };
        let row_hits = |r: usize| {
            alpha[r * width + cols.start..r * width + cols.end].iter().any(|&a| a != 0)
        };
        if let Some(hit) = (0..horiz_start).rev().find(|&r| row_hits(r)) {
            let new_top = (origin_y + (hit + 1) as f64 / self.scale + ICON_PADDING)
                .min(self.strip.origin.y);
            frame.size.height = frame.max().y - new_top;
            frame.origin.y = new_top;
        }
        if let Some(hit) = (horiz_end..height).find(|&r| row_hits(r)) {
            let new_bottom =
                (origin_y + hit as f64 / self.scale - ICON_PADDING).max(self.strip.max().y);
            frame.size.height = new_bottom - frame.origin.y;
        }
        Some(frame)
    }

    fn local(self, mut frame: CGRect) -> CGRect {
        frame.origin.x -= self.physical.origin.x;
        frame.origin.y -= self.physical.origin.y;
        frame
    }
}

type Surface = Mutex<Option<PaintedCover>>;

/// A click-through wallpaper cover for a parked edge strip on a display.
pub struct OpaqueCover {
    geometry: Geometry,
    surface: Arc<Surface>,
}

impl OpaqueCover {
    pub fn new(strip: CGRect, display_bounds: CGRect, scale: f64) -> Self {
        Self {
            geometry: Geometry {
                strip,
                physical: display_bounds,
                scale,
            },
            surface: Arc::default(),
        }
    }

    pub fn matches(&self, strip: CGRect, display_bounds: CGRect, scale: f64) -> bool {
        self.geometry
            == Geometry {
                strip,
                physical: display_bounds,
                scale,
            }
    }

    fn request(&self, display_id: u32) -> Request {
        Request {
            display_id,
            geometry: self.geometry,
            surface: Arc::downgrade(&self.surface),
        }
    }
}

#[derive(Clone)]
struct Request {
    display_id: u32,
    geometry: Geometry,
    surface: Weak<Surface>,
}

#[derive(Clone, Default)]
struct Membership {
    parked: HashSet<u32>,
    managed: HashSet<u32>,
}

impl Membership {
    /// WindowServer enumerates windows front-to-back by descending
    /// `(level, sublevel, z)`. Scanning back-to-front stops at the backmost
    /// live blocker and returns the frontmost parked window (or parked border
    /// sharing its frame) behind it, or `None` if none lies there.
    fn anchor(&self, geometry: Geometry, stack: &[StackedWindow]) -> Option<(u32, i32)> {
        let parked_bounds: Vec<_> = stack
            .iter()
            .filter(|w| self.parked.contains(&w.id) && geometry.parked_sliver(w.bounds))
            .map(|w| w.bounds)
            .collect();
        if parked_bounds.is_empty() {
            return None;
        }

        let cover = geometry.frame();
        let mut anchor = None;
        for &w in stack.iter().rev() {
            if !rects_overlap(geometry.physical, w.bounds) {
                continue;
            }
            let tracked_parked = self.parked.contains(&w.id);
            if parked_bounds.contains(&w.bounds)
                && (tracked_parked || !self.managed.contains(&w.id))
            {
                anchor = Some((w.id, w.level));
            } else if (!tracked_parked && self.managed.contains(&w.id))
                || rects_overlap(cover, w.bounds)
            {
                break;
            }
        }
        anchor
    }
}

impl Request {
    fn position(&self, batch: &Batch, stack: &[StackedWindow]) {
        let Some(surface) = self.surface.upgrade() else { return };
        let mut guard = surface.lock().unwrap();
        if batch.current()
            && let Some(cover) = guard.as_mut()
        {
            cover.place(batch.members.anchor(self.geometry, stack));
        }
    }

    fn paint(&self, batch: &Batch, frame: CGRect, image: &CGImage) {
        let Some(surface) = self.surface.upgrade() else { return };
        let stack = app_window_stack();
        let mut current = surface.lock().unwrap();
        if !batch.current() {
            return;
        }
        let anchor = batch.members.anchor(self.geometry, &stack);
        if let Some(cover) = current.as_mut().filter(|c| c.frame == frame) {
            cover.paint(image);
            cover.place(anchor);
        } else {
            match PaintedCover::new(frame, self.geometry.scale, image) {
                Ok(mut cover) => {
                    cover.place(anchor);
                    *current = Some(cover);
                }
                Err(_error) => {
                    #[cfg(feature = "tracing")]
                    tracing::warn!(error = ?_error, "Could not configure parking cover");
                    *current = None;
                }
            }
        }
    }

    fn wallpaper(&self, batch: &Arc<Batch>, frame: CGRect, filter: &SCContentFilter) {
        let strip = self.clone();
        let batch = batch.clone();
        screenshot(filter, self.geometry, frame, move |image| {
            if !batch.current() {
                return;
            }
            if let Some(image) = image {
                strip.paint(&batch, frame, image);
            } else {
                strip.discard(&batch);
            }
        });
    }

    fn discard(&self, batch: &Batch) {
        if let Some(surface) = self.surface.upgrade() {
            let mut current = surface.lock().unwrap();
            if batch.current() {
                *current = None;
            }
        }
    }

    fn hide(&self) {
        if let Some(surface) = self.surface.upgrade()
            && let Some(cover) = surface.lock().unwrap().as_mut()
        {
            cover.place(None);
        }
    }
}

#[derive(Clone, Default)]
struct Batch {
    generation: Weak<()>,
    strips: Vec<Request>,
    members: Membership,
}

impl Batch {
    // Callbacks may retain the batch, but only the painter owns its lifetime token.
    fn current(&self) -> bool { self.generation.strong_count() != 0 }

    fn discard(&self) {
        for strip in &self.strips {
            strip.discard(self);
        }
    }
}

/// Debounces ScreenCaptureKit wallpaper/icon captures and maintains relative
/// z-ordering for a set of [`OpaqueCover`]s.
#[derive(Default)]
pub struct CoverPainter {
    generation: Arc<()>,
    batch: Arc<Batch>,
    order_pending: Arc<()>,
}

impl CoverPainter {
    pub fn cancel(&mut self) { *self = Self::default(); }

    pub fn schedule<'a>(
        &mut self,
        covers: impl IntoIterator<Item = (u32, &'a OpaqueCover)>,
        parked: HashSet<u32>,
        managed: HashSet<u32>,
    ) {
        let changed = self.batch.members.parked != parked;
        let strips: Vec<_> =
            covers.into_iter().map(|(display_id, cover)| cover.request(display_id)).collect();
        self.generation = Arc::new(());
        self.batch = Arc::new(Batch {
            generation: Arc::downgrade(&self.generation),
            strips,
            members: Membership { parked, managed },
        });
        if self.batch.strips.is_empty() {
            return;
        }
        if changed {
            // An old anchor may be returning to the active workspace. Remove
            // the cover before AX starts moving that window into view.
            for strip in &self.batch.strips {
                strip.hide();
            }
        }
        self.schedule_order();
        let unpainted = self.batch.strips.iter().any(|strip| {
            strip.surface.upgrade().is_some_and(|surface| surface.lock().unwrap().is_none())
        });
        self.capture_after(Duration::from_millis(if changed || unpainted { 40 } else { 200 }));
    }

    fn capture_after(&self, delay: Duration) {
        let batch = self.batch.clone();
        let _ = DispatchQueue::global_queue(GlobalQueueIdentifier::QualityOfService(
            DispatchQoS::Utility,
        ))
        .after(delay.try_into().unwrap(), move || capture(batch));
    }

    pub fn reorder(&mut self, id: u32) {
        // Ignore ordering notifications caused by our own covers.
        if !self.batch.strips.is_empty() && self.batch.members.managed.contains(&id) {
            self.schedule_order();
        }
    }

    fn schedule_order(&mut self) {
        self.order_pending = Arc::new(());
        let batch = self.batch.clone();
        let pending = Arc::downgrade(&self.order_pending);
        let _ = DispatchQueue::global_queue(GlobalQueueIdentifier::QualityOfService(
            DispatchQoS::UserInitiated,
        ))
        .after(Duration::from_millis(3).try_into().unwrap(), move || {
            if !batch.current() || pending.strong_count() == 0 {
                return;
            }
            let stack = app_window_stack();
            if pending.strong_count() == 0 {
                return;
            }
            for strip in &batch.strips {
                strip.position(&batch, &stack);
            }
        });
    }

    pub fn desktop_changed(&mut self) {
        if self.batch.strips.is_empty() {
            return;
        }
        // A file may have been dropped underneath the old cover. Retire its
        // pixels and outstanding captures before probing Finder again.
        self.generation = Arc::new(());
        let batch = Arc::make_mut(&mut self.batch);
        batch.generation = Arc::downgrade(&self.generation);
        batch.discard();
        self.capture_after(Duration::from_millis(40));
    }
}

// Finder's icons sit at kCGDesktopIconWindowLevel, below parked normal-level
// windows. Measure their actual alpha (including labels and selection) and
// leave those pixels uncovered. Only wallpaper is ever installed on the cover.
fn capture(batch: Arc<Batch>) {
    if !batch.current() {
        return;
    }
    if !CGPreflightScreenCaptureAccess() {
        batch.discard();
        return;
    }
    let discovery = RcBlock::new(move |content: *mut SCShareableContent, _| {
        if !batch.current() {
            return;
        }
        let Some(content) = (unsafe { content.as_ref() }) else {
            batch.discard();
            return;
        };
        let mut wallpaper = Vec::new();
        let mut icons = Vec::new();
        for window in unsafe { content.windows() }.iter() {
            let level = unsafe { window.windowLayer() };
            if level <= kCGDesktopWindowLevel as isize {
                wallpaper.push(window);
            } else if level < kCGNormalWindowLevel as isize {
                icons.push(window);
            }
        }
        if wallpaper.is_empty() {
            batch.discard();
            return;
        }
        let wallpaper = NSArray::from_retained_slice(&wallpaper);
        let icons = NSArray::from_retained_slice(&icons);
        let displays = unsafe { content.displays() };
        for strip in &batch.strips {
            let Some(display) =
                displays.iter().find(|d| unsafe { d.displayID() } == strip.display_id)
            else {
                strip.discard(&batch);
                continue;
            };
            let filter = |windows: &NSArray<SCWindow>| unsafe {
                let filter = SCContentFilter::initWithDisplay_includingWindows(
                    SCContentFilter::alloc(),
                    &display,
                    windows,
                );
                filter.setIncludeMenuBar(false);
                filter
            };
            let desktop = filter(&wallpaper);
            let frame = strip.geometry.frame();
            if icons.is_empty() {
                strip.wallpaper(&batch, frame, &desktop);
                continue;
            }
            let strip = strip.clone();
            let batch = batch.clone();
            screenshot(&filter(&icons), strip.geometry, frame, move |image| {
                if !batch.current() {
                    return;
                }
                if let Some(safe) = image.and_then(|image| strip.geometry.clear_frame(image)) {
                    strip.wallpaper(&batch, safe, &desktop);
                } else {
                    strip.discard(&batch);
                }
            });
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

fn screenshot(
    filter: &SCContentFilter,
    geometry: Geometry,
    frame: CGRect,
    ready: impl Fn(Option<&CGImage>) + 'static,
) {
    let width = (frame.size.width * geometry.scale).round() as usize;
    let height = (frame.size.height * geometry.scale).round() as usize;
    let cb = RcBlock::new(move |image: *mut CGImage, _| {
        ready(unsafe { image.as_ref() }.filter(|img| {
            CGImage::width(Some(img)) == width && CGImage::height(Some(img)) == height
        }));
    });
    unsafe {
        let config = SCStreamConfiguration::new();
        config.setSourceRect(geometry.local(frame));
        config.setWidth(width);
        config.setHeight(height);
        config.setShowsCursor(false);
        SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
            filter,
            &config,
            Some(&cb),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
    }

    fn win(id: u32, level: i32, bounds: CGRect) -> StackedWindow {
        StackedWindow { id, level, bounds }
    }

    #[test]
    fn pending_captures_do_not_outlive_their_layout_or_cover() {
        let mut painter = CoverPainter::default();
        painter.schedule([], [1].into_iter().collect(), HashSet::default());
        let batch = painter.batch.clone();
        assert!(batch.current());
        let cover = OpaqueCover::new(rect(999., 736., 1., 64.), rect(0., 0., 1000., 800.), 2.);
        let request = cover.request(1);
        assert!(request.surface.upgrade().is_some());
        painter.cancel();
        assert!(!batch.current());
        drop(cover);
        assert!(request.surface.upgrade().is_none());
    }

    #[test]
    fn shadow_stays_on_its_own_display_and_capture_is_display_local() {
        let physical = rect(-1000., -800., 1000., 800.);
        let right = Geometry {
            strip: rect(-2.5, -92.5, 2.5, 92.5),
            physical,
            scale: 2.,
        };
        let frame = right.frame();
        assert_eq!(frame, rect(-42.5, -132.5, 42.5, 132.5));
        assert_eq!(right.local(frame), rect(957.5, 667.5, 42.5, 132.5));
        let left = Geometry {
            strip: rect(-1000., -800., 1., 200.),
            ..right
        };
        assert_eq!(left.local(left.frame()), rect(0., 0., 41., 240.));
    }

    #[test]
    fn parked_border_is_excluded_without_clipping_the_shadow_cover() {
        let geometry = Geometry {
            strip: rect(1511., 918., 1., 64.),
            physical: rect(0., 0., 1512., 982.),
            scale: 2.,
        };
        let borders = [
            rect(1511., 930., 1512., 945.),
            rect(1511., 950., 756., 945.),
        ];
        assert!(borders.iter().all(|&frame| geometry.parked_sliver(frame)));
        assert_eq!(geometry.frame(), rect(1471., 878., 41., 104.));

        for live in [
            rect(1500., 930., 1512., 945.),
            rect(1511., 37., 756., 945.),
            rect(1511., 930., 1., 52.),
        ] {
            assert!(!geometry.parked_sliver(live));
        }
    }

    #[test]
    fn left_edge_border_is_only_a_sliver_on_the_parking_display() {
        let left = Geometry {
            strip: rect(-1000., -64., 1., 64.),
            physical: rect(-1000., -800., 1000., 800.),
            scale: 1.,
        };
        let border = rect(-1499., -52., 500., 420.);
        assert!(left.parked_sliver(border));
        assert_eq!(left.frame(), rect(-1000., -104., 41., 104.));
        let adjacent = Geometry {
            strip: rect(-1001., -64., 1., 64.),
            physical: rect(-2000., -800., 1000., 800.),
            scale: 1.,
        };
        assert!(!adjacent.parked_sliver(border));
    }

    fn right_edge() -> Geometry {
        Geometry {
            strip: rect(1511., 918., 1., 64.),
            physical: rect(0., 0., 1512., 982.),
            scale: 2.,
        }
    }

    fn membership() -> Membership {
        Membership {
            parked: [1, 2].into_iter().collect(),
            managed: [1, 2, 3, 4].into_iter().collect(),
        }
    }

    #[test]
    fn orders_above_the_frontmost_parked_border_behind_live_apps() {
        let edge = right_edge();
        let parked = rect(1511., 930., 1512., 945.);
        let live = rect(412., 37., 1100., 945.);
        let stack = [
            win(20, 0, live),
            win(3, 0, live),
            win(10, 0, parked),
            win(1, 0, parked),
            win(2, 0, parked),
        ];
        assert_eq!(membership().anchor(edge, &stack), Some((10, 0)));
        assert_eq!(membership().anchor(edge, &stack[3..]), Some((1, 0)));
        assert_eq!(membership().anchor(edge, &stack[..3]), None);
    }

    #[test]
    fn interleaved_stack_never_covers_live_windows_and_preserves_anchor_level() {
        let edge = right_edge();
        let parked = rect(1511., 930., 1512., 945.);
        let live = rect(412., 37., 1100., 945.);

        let stack = [
            win(1, 0, parked),
            win(3, 0, live),
            win(4, 0, live),
            win(2, 1, parked),
        ];
        assert_eq!(membership().anchor(edge, &stack), Some((2, 1)));

        assert_eq!(
            membership().anchor(edge, &[win(10, 0, parked), win(1, 0, parked)]),
            Some((10, 0))
        );
        assert_eq!(
            membership().anchor(
                edge,
                &[win(10, 0, parked), win(3, 0, live), win(1, 0, parked)],
            ),
            Some((1, 0))
        );

        assert_eq!(
            membership().anchor(edge, &[win(1, 0, parked), win(3, 0, parked)]),
            None
        );
        for id in [2, 99] {
            assert_eq!(
                membership().anchor(edge, &[win(1, 0, parked), win(id, 0, live)]),
                None
            );
        }
        assert_eq!(membership().anchor(edge, &[win(1, 0, live)]), None);
    }

    #[test]
    fn parking_on_another_edge_or_display_does_not_block_this_cover() {
        let edge = right_edge();
        let stack = [
            win(1, 0, rect(1511., 930., 1512., 945.)),
            win(2, 0, rect(-999., 930., 1000., 945.)),
            win(3, 0, rect(-1512., 37., 1512., 945.)),
        ];
        assert_eq!(membership().anchor(edge, &stack), Some((1, 0)));
    }

    #[test]
    fn leaves_finder_labels_and_selection_padding_exposed_on_both_edges() {
        let edge = right_edge();
        let mut alpha = vec![0; 82 * 208];
        assert_eq!(edge.clear_rect(82, 208, &alpha), Some(edge.frame()));

        alpha[82 * 20 + 70] = 255;
        assert_eq!(
            edge.clear_rect(82, 208, &alpha),
            Some(rect(1471., 894.5, 41., 87.5))
        );

        alpha[82 * 20 + 70] = 0;
        alpha[82 * 143 + 39] = 1;
        assert_eq!(
            edge.clear_rect(82, 208, &alpha),
            Some(rect(1497., 878., 15., 104.))
        );

        alpha[82 * 143 + 81] = 255;
        assert_eq!(edge.clear_rect(82, 208, &alpha), None);

        let left = Geometry {
            strip: rect(0., 918., 1., 64.),
            ..edge
        };
        assert_eq!(
            left.clear_rect(82, 208, &alpha),
            Some(rect(0., 878., 13.5, 104.))
        );
        alpha[82 * 143] = 255;
        assert_eq!(left.clear_rect(82, 208, &alpha), None);
    }
}
