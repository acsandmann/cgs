use objc2::rc::Retained;
use objc2_app_kit::*;
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextGetBytesPerRow, CGBitmapContextGetData, CGColorSpace,
    CGContext, CGImageAlphaInfo,
};
use objc2_foundation::NSString;

use crate::ui::{CGPoint, CGRect, CGSize, Ui};
use crate::ui::view::NativeView;

pub struct Symbol;
impl Symbol {
    pub fn named(name: &str) -> Option<Retained<NSImage>> {
        NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)
    }

    /// Consistent symbol metrics for toolbar menus and header buttons.
    pub fn header(name: &str) -> Option<Retained<NSImage>> {
        let configuration =
            NSImageSymbolConfiguration::configurationWithPointSize_weight(12.0, unsafe {
                NSFontWeightRegular
            });
        Self::named(name)?.imageWithSymbolConfiguration(&configuration)
    }
}
impl Symbol {
    /// Where to draw `symbol` so that its visible shape fills `content` at most, centered in
    /// `canvas`. AppKit positions symbols by alignment rects, which are often off-center.
    pub fn centered(symbol: &NSImage, canvas: CGSize, content: CGSize) -> Option<CGRect> {
        let (size, ink) = (symbol.size(), Self::ink_bounds(symbol)?);
        let scale =
            (content.width / ink.size.width).min(content.height / ink.size.height).min(1.0);
        Some(CGRect::new(
            CGPoint::new(
                canvas.width / 2.0 - (ink.origin.x + ink.size.width / 2.0) * scale,
                canvas.height / 2.0 - (ink.origin.y + ink.size.height / 2.0) * scale,
            ),
            CGSize::new(size.width * scale, size.height * scale),
        ))
    }

    /// The bounds of the pixels that a symbol draws, to half a point.
    fn ink_bounds(symbol: &NSImage) -> Option<CGRect> {
        let s = symbol.size();
        let (w, h) = ((s.width * 2.0).ceil() as usize, (s.height * 2.0).ceil() as usize);
        if w == 0 || h == 0 {
            return None;
        }
        let cs = CGColorSpace::new_device_rgb()?;
        let cg = unsafe {
            CGBitmapContextCreate(
                std::ptr::null_mut(),
                w,
                h,
                8,
                0,
                Some(&cs),
                CGImageAlphaInfo::PremultipliedLast.0,
            )
        }?;
        CGContext::clear_rect(
            Some(&cg),
            CGRect::new(CGPoint::ZERO, CGSize::new(w as f64, h as f64)),
        );
        CGContext::scale_ctm(Some(&cg), 2.0, 2.0);
        NSGraphicsContext::saveGraphicsState_class();
        NSGraphicsContext::setCurrentContext(Some(
            &NSGraphicsContext::graphicsContextWithCGContext_flipped(&cg, false),
        ));
        symbol.drawInRect_fromRect_operation_fraction(
            CGRect::new(CGPoint::ZERO, s),
            CGRect::ZERO,
            NSCompositingOperation::SourceOver,
            1.0,
        );
        NSGraphicsContext::restoreGraphicsState_class();
        let stride = CGBitmapContextGetBytesPerRow(Some(&cg));
        let data = std::ptr::NonNull::new(CGBitmapContextGetData(Some(&cg)).cast::<u8>())?;
        let bytes = unsafe { std::slice::from_raw_parts(data.as_ptr(), stride * h) };
        let (mut l, mut t, mut r, mut b) = (w, h, 0, 0);
        for (y, row) in bytes.chunks_exact(stride).enumerate() {
            for (x, px) in row[..w * 4].chunks_exact(4).enumerate() {
                if px[3] > u8::MAX / 5 {
                    (l, t, r, b) = (l.min(x), t.min(y), r.max(x + 1), b.max(y + 1));
                }
            }
        }
        (l < r && t < b).then(|| {
            CGRect::new(
                CGPoint::new(l as f64 / 2.0, (h - b) as f64 / 2.0),
                CGSize::new((r - l) as f64 / 2.0, (b - t) as f64 / 2.0),
            )
        })
    }
}
pub struct ImageView(Retained<NSImageView>);
impl ImageView {
    pub fn new(ui: &Ui, image: &NSImage) -> Self {
        let native = NSImageView::new(ui.mtm());
        native.setImage(Some(image));
        Self(native)
    }

    pub fn symbol(ui: &Ui, name: &str) -> Option<Self> {
        Symbol::named(name).map(|image| Self::new(ui, &image))
    }

    pub fn ns_image_view(&self) -> &NSImageView { &self.0 }
}
impl NativeView for ImageView {
    fn ns_view(&self) -> &NSView { &self.0 }
}

/// A native image, such as an application icon or SF Symbol.
pub type Image = Retained<NSImage>;

pub fn image_from_bytes(bytes: &[u8]) -> Option<Image> {
    use objc2::AnyThread;
    let data = objc2_foundation::NSData::with_bytes(bytes);
    NSImage::initWithData(NSImage::alloc(), &data)
}
