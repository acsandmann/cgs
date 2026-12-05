use std::ffi::c_void;
use std::ptr::{self, NonNull};

use objc2_core_foundation::{CFDictionary, CFRetained, CFType};
use objc2_core_media::{
    CMSampleBuffer, CMVideoFormatDescriptionCreateForImageBuffer, kCMTimingInfoInvalid,
};
use objc2_core_video::*;

use super::WarmPreviewSize;
use super::capture::Sample;

#[derive(Clone, Copy)]
pub(super) struct Compaction {
    origin: [usize; 2],
    crop: [usize; 2],
    pub dimensions: [usize; 2],
    pub uv: [f32; 4],
}

impl Compaction {
    pub fn new(buffer: (usize, usize), uv: [f32; 4], needed: WarmPreviewSize) -> Option<Self> {
        let extents = [buffer.0, buffer.1];
        let mut origin = [0; 2];
        let mut crop = [0; 2];
        let mut visible = [0.; 2];
        let mut remapped = [0.; 4];
        for axis in 0..2 {
            let size = extents[axis] as f64;
            let start = (f64::from(uv[axis]) * size).clamp(0., size);
            let end = (start + f64::from(uv[axis + 2]) * size).min(size);
            if !start.is_finite() || !end.is_finite() || start >= end {
                return None;
            }
            // Keep the adjacent texels at fractional edges for linear sampling.
            let left = (start - 0.5).floor().max(0.);
            let right = (end + 0.5).ceil().min(size);
            let span = right - left;
            origin[axis] = left as usize;
            crop[axis] = span as usize;
            visible[axis] = end - start;
            remapped[axis] = ((start - left) / span) as f32;
            remapped[axis + 2] = (visible[axis] / span) as f32;
        }
        let scale = (needed.width.max(1) as f64 / visible[0])
            .max(needed.height.max(1) as f64 / visible[1])
            .min(1.);
        let dimensions = crop.map(|size| (size as f64 * scale).ceil() as usize);
        // Skip small changes so row alignment and copy cost do not erase the gain.
        if dimensions[0] * dimensions[1] > buffer.0 * buffer.1 * 4 / 5 {
            return None;
        }
        Some(Self {
            origin,
            crop,
            dimensions,
            uv: remapped,
        })
    }

    pub fn copy(self, sample: &Sample, original_bytes: usize) -> Option<(Sample, usize)> {
        let source = unsafe { sample.0.image_buffer()? };
        if CVPixelBufferGetPixelFormatType(&source) != kCVPixelFormatType_32BGRA
            || self.origin[0] + self.crop[0] > CVPixelBufferGetWidth(&source)
            || self.origin[1] + self.crop[1] > CVPixelBufferGetHeight(&source)
        {
            return None;
        }
        let destination = allocate(self.dimensions)?;
        let bytes =
            CVPixelBufferGetBytesPerRow(&destination) * CVPixelBufferGetHeight(&destination);
        if bytes >= original_bytes {
            return None;
        }
        {
            let _source_lock = PixelLock::new(&source, CVPixelBufferLockFlags::ReadOnly)?;
            let _destination_lock = PixelLock::new(&destination, CVPixelBufferLockFlags::empty())?;
            let src = NonNull::new(CVPixelBufferGetBaseAddress(&source).cast::<u8>())?;
            let dst = NonNull::new(CVPixelBufferGetBaseAddress(&destination).cast::<u8>())?;
            let src_stride = CVPixelBufferGetBytesPerRow(&source);
            let dst_stride = CVPixelBufferGetBytesPerRow(&destination);
            // The crop is bounded by the retained BGRA sample's storage.
            let src = unsafe { src.as_ptr().add(self.origin[1] * src_stride + self.origin[0] * 4) };
            if self.dimensions == self.crop {
                for row in 0..self.crop[1] {
                    unsafe {
                        ptr::copy_nonoverlapping(
                            src.add(row * src_stride),
                            dst.as_ptr().add(row * dst_stride),
                            self.crop[0] * 4,
                        );
                    }
                }
            } else {
                let input = ImageBuffer::new(src, self.crop, src_stride);
                let output = ImageBuffer::new(dst.as_ptr(), self.dimensions, dst_stride);
                // This scaler treats each of the four channels independently.
                if unsafe {
                    vImageScale_ARGB8888(
                        &input,
                        &output,
                        ptr::null_mut(),
                        KV_IMAGE_HIGH_QUALITY_RESAMPLING | KV_IMAGE_DO_NOT_TILE,
                    )
                } != 0
                {
                    return None;
                }
            }
        }
        source.propagate_attachments(&destination);
        for key in unsafe {
            [
                kCVImageBufferCleanApertureKey,
                kCVImageBufferPreferredCleanApertureKey,
                kCVImageBufferDisplayDimensionsKey,
                kCVImageBufferPixelAspectRatioKey,
            ]
        } {
            destination.remove_attachment(key);
        }
        Some((wrap(&destination)?, bytes))
    }
}

fn allocate([width, height]: [usize; 2]) -> Option<CFRetained<CVPixelBuffer>> {
    let properties = CFDictionary::<CFType, CFType>::empty();
    let attributes =
        CFDictionary::from_slices(&[unsafe { kCVPixelBufferIOSurfacePropertiesKey }], &[
            &*properties,
        ]);
    let mut buffer = ptr::null_mut();
    let status = unsafe {
        CVPixelBufferCreate(
            None,
            width,
            height,
            kCVPixelFormatType_32BGRA,
            Some(attributes.as_opaque()),
            NonNull::from(&mut buffer),
        )
    };
    if status != kCVReturnSuccess {
        return None;
    }
    let buffer = unsafe { CFRetained::from_raw(NonNull::new(buffer)?) };
    CVPixelBufferGetIOSurface(Some(&buffer))?;
    Some(buffer)
}

fn wrap(image: &CVPixelBuffer) -> Option<Sample> {
    let mut format = ptr::null();
    if unsafe {
        CMVideoFormatDescriptionCreateForImageBuffer(None, image, NonNull::from(&mut format))
    } != 0
    {
        return None;
    }
    let format = unsafe { CFRetained::from_raw(NonNull::new(format.cast_mut())?) };
    let mut timing = unsafe { kCMTimingInfoInvalid };
    let mut sample = ptr::null_mut();
    let status = unsafe {
        CMSampleBuffer::create_ready_with_image_buffer(
            None,
            image,
            &format,
            NonNull::from(&mut timing),
            NonNull::from(&mut sample),
        )
    };
    if status != 0 {
        return None;
    }
    Some(Sample(unsafe { CFRetained::from_raw(NonNull::new(sample)?) }))
}

struct PixelLock<'a>(&'a CVPixelBuffer, CVPixelBufferLockFlags);

impl<'a> PixelLock<'a> {
    fn new(buffer: &'a CVPixelBuffer, flags: CVPixelBufferLockFlags) -> Option<Self> {
        if unsafe { CVPixelBufferLockBaseAddress(buffer, flags) } != kCVReturnSuccess {
            return None;
        }
        Some(Self(buffer, flags))
    }
}

impl Drop for PixelLock<'_> {
    fn drop(&mut self) { unsafe { CVPixelBufferUnlockBaseAddress(self.0, self.1) }; }
}

#[repr(C)]
struct ImageBuffer {
    data: *mut c_void,
    height: usize,
    width: usize,
    row_bytes: usize,
}

impl ImageBuffer {
    fn new(data: *mut u8, [width, height]: [usize; 2], row_bytes: usize) -> Self {
        Self {
            data: data.cast(),
            height,
            width,
            row_bytes,
        }
    }
}

const KV_IMAGE_DO_NOT_TILE: u32 = 1 << 4;
const KV_IMAGE_HIGH_QUALITY_RESAMPLING: u32 = 1 << 5;

#[link(name = "Accelerate", kind = "framework")]
unsafe extern "C" {
    fn vImageScale_ARGB8888(
        source: *const ImageBuffer,
        destination: *const ImageBuffer,
        temp_buffer: *mut c_void,
        flags: u32,
    ) -> isize;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compaction_keeps_the_visible_pixels_in_a_smaller_surface() {
        let buffer = allocate([512, 256]).unwrap();
        let bytes = CVPixelBufferGetBytesPerRow(&buffer) * CVPixelBufferGetHeight(&buffer);
        {
            let _lock = PixelLock::new(&buffer, CVPixelBufferLockFlags::empty()).unwrap();
            let base = CVPixelBufferGetBaseAddress(&buffer).cast::<u8>();
            let stride = CVPixelBufferGetBytesPerRow(&buffer);
            for y in 0..256 {
                for x in 0..512 {
                    let color = if (128..384).contains(&x) {
                        [30, 100, 200, 255]
                    } else {
                        [0; 4]
                    };
                    unsafe {
                        ptr::copy_nonoverlapping(color.as_ptr(), base.add(y * stride + x * 4), 4)
                    };
                }
            }
        }
        let source = wrap(&buffer).unwrap();

        for (needed, expected_width, expected_height, expected_pixels) in
            [(256, 258, 256, 256.), (128, 129, 128, 128.)]
        {
            let plan = Compaction::new((512, 256), [0.25, 0., 0.5, 1.], WarmPreviewSize {
                window_id: 1,
                process_id: 1,
                width: needed,
                height: needed,
            })
            .unwrap();
            let (sample, compacted_bytes) = plan.copy(&source, bytes).unwrap();
            let image = unsafe { sample.0.image_buffer() }.unwrap();
            assert!(CVPixelBufferGetIOSurface(Some(&image)).is_some());
            assert!(compacted_bytes < bytes);
            assert_eq!(CVPixelBufferGetWidth(&image), expected_width);
            assert_eq!(CVPixelBufferGetHeight(&image), expected_height);
            assert!((plan.uv[2] * expected_width as f32 - expected_pixels).abs() < 0.001);
            assert!((plan.uv[0] * expected_width as f32 - expected_pixels / 256.).abs() < 0.001);
            let _lock = PixelLock::new(&image, CVPixelBufferLockFlags::ReadOnly).unwrap();
            let base = CVPixelBufferGetBaseAddress(&image).cast::<u8>();
            let center =
                expected_height / 2 * CVPixelBufferGetBytesPerRow(&image) + expected_width / 2 * 4;
            assert_eq!(unsafe { std::slice::from_raw_parts(base.add(center), 4) }, [
                30, 100, 200, 255
            ]);
        }
    }
}
