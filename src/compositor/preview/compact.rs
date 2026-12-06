use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::LazyLock;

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
        // Each NV12 chroma sample spans a 2×2 luma block. Scale the whole crop to
        // even dimensions so its normalized texture coordinates still apply.
        let dimensions =
            crop.map(|size| ((size as f64 * scale).ceil() as usize).next_multiple_of(2));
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
        let destination =
            allocate(self.dimensions, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange)?;
        let bytes = CVPixelBufferGetIOSurface(Some(&destination))?.alloc_size();
        if bytes >= original_bytes {
            return None;
        }
        {
            let _source_lock = PixelLock::new(&source, CVPixelBufferLockFlags::ReadOnly)?;
            let _destination_lock = PixelLock::new(&destination, CVPixelBufferLockFlags::empty())?;
            let src = NonNull::new(CVPixelBufferGetBaseAddress(&source).cast::<u8>())?;
            let src_stride = CVPixelBufferGetBytesPerRow(&source);
            // The crop is bounded by the retained BGRA sample's storage.
            let src = unsafe { src.as_ptr().add(self.origin[1] * src_stride + self.origin[0] * 4) };
            let mut input = ImageBuffer::new(src, self.crop, src_stride);
            let mut scaled = Vec::<u8>::new();
            if self.dimensions != self.crop {
                let row_bytes = self.dimensions[0].checked_mul(4)?;
                // vImage initializes the scratch storage before the converter reads it.
                scaled.try_reserve_exact(row_bytes.checked_mul(self.dimensions[1])?).ok()?;
                let output = ImageBuffer::new(scaled.as_mut_ptr(), self.dimensions, row_bytes);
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
                input = output;
            }
            let luma = ImageBuffer::plane(&destination, 0)?;
            let chroma = ImageBuffer::plane(&destination, 1)?;
            let bgra_order = [3, 2, 1, 0];
            if unsafe {
                vImageConvert_ARGB8888To420Yp8_CbCr8(
                    &input,
                    &luma,
                    &chroma,
                    CONVERSION.as_ref()?,
                    bgra_order.as_ptr(),
                    KV_IMAGE_DO_NOT_TILE,
                )
            } != 0
            {
                return None;
            }
        }
        // Window captures use sRGB. Core Video also applies these tags to the
        // IOSurface so Core Animation can interpret its planes directly.
        for (key, value) in unsafe {
            [
                (
                    kCVImageBufferColorPrimariesKey,
                    kCVImageBufferColorPrimaries_ITU_R_709_2,
                ),
                (
                    kCVImageBufferTransferFunctionKey,
                    kCVImageBufferTransferFunction_sRGB,
                ),
                (
                    kCVImageBufferYCbCrMatrixKey,
                    kCVImageBufferYCbCrMatrix_ITU_R_709_2,
                ),
                (
                    kCVImageBufferChromaLocationTopFieldKey,
                    kCVImageBufferChromaLocation_Center,
                ),
            ]
        } {
            unsafe { destination.set_attachment(key, value, CVAttachmentMode::ShouldPropagate) };
        }
        Some((wrap(&destination)?, bytes))
    }
}

fn allocate([width, height]: [usize; 2], format: u32) -> Option<CFRetained<CVPixelBuffer>> {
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
            format,
            Some(attributes.as_opaque()),
            NonNull::from(&mut buffer),
        )
    };
    if status != kCVReturnSuccess {
        return None;
    }
    Some(unsafe { CFRetained::from_raw(NonNull::new(buffer)?) })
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

    fn plane(buffer: &CVPixelBuffer, index: usize) -> Option<Self> {
        let data = NonNull::new(CVPixelBufferGetBaseAddressOfPlane(buffer, index).cast::<u8>())?;
        let width = CVPixelBufferGetWidthOfPlane(buffer, index);
        let height = CVPixelBufferGetHeightOfPlane(buffer, index);
        Some(Self::new(
            data.as_ptr(),
            [width, height],
            CVPixelBufferGetBytesPerRowOfPlane(buffer, index),
        ))
    }
}

// vImage's opaque conversion type and full-range values from vImage_Types.h.
#[repr(C, align(16))]
struct Conversion([u8; 128]);

const KV_IMAGE_ARGB8888: u32 = 0;
const KV_IMAGE_420YP8_CBCR8: u32 = 4;
const KV_IMAGE_DO_NOT_TILE: u32 = 1 << 4;
const KV_IMAGE_HIGH_QUALITY_RESAMPLING: u32 = 1 << 5;

static CONVERSION: LazyLock<Option<Conversion>> = LazyLock::new(|| {
    let mut conversion = Conversion([0; 128]);
    let full_range = [0, 128, 255, 255, 255, 0, 255, 1];
    let status = unsafe {
        vImageConvert_ARGBToYpCbCr_GenerateConversion(
            kvImage_ARGBToYpCbCrMatrix_ITU_R_709_2,
            &full_range,
            &mut conversion,
            KV_IMAGE_ARGB8888,
            KV_IMAGE_420YP8_CBCR8,
            0,
        )
    };
    (status == 0).then_some(conversion)
});

#[link(name = "Accelerate", kind = "framework")]
unsafe extern "C" {
    static kvImage_ARGBToYpCbCrMatrix_ITU_R_709_2: *const c_void;

    fn vImageConvert_ARGBToYpCbCr_GenerateConversion(
        matrix: *const c_void,
        pixel_range: *const [i32; 8],
        conversion: *mut Conversion,
        source_type: u32,
        destination_type: u32,
        flags: u32,
    ) -> isize;

    fn vImageConvert_ARGB8888To420Yp8_CbCr8(
        source: *const ImageBuffer,
        luma: *const ImageBuffer,
        chroma: *const ImageBuffer,
        conversion: *const Conversion,
        permutation: *const u8,
        flags: u32,
    ) -> isize;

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
        let buffer = allocate([512, 256], kCVPixelFormatType_32BGRA).unwrap();
        let bytes = CVPixelBufferGetIOSurface(Some(&buffer)).unwrap().alloc_size();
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

        for (uv, needed, expected_dimensions, expected_uv) in [
            ([0., 0., 1., 1.], [512, 256], [512, 256], [0., 0., 1., 1.]),
            ([0.25, 0., 0.5, 1.], [256, 256], [258, 256], [
                1. / 258.,
                0.,
                256. / 258.,
                1.,
            ]),
            ([0.25, 0., 0.5, 1.], [128, 128], [130, 128], [
                1. / 258.,
                0.,
                256. / 258.,
                1.,
            ]),
        ] {
            let plan = Compaction::new((512, 256), uv, WarmPreviewSize {
                window_id: 1,
                process_id: 1,
                width: needed[0],
                height: needed[1],
            })
            .unwrap();
            let (sample, compacted_bytes) = plan.copy(&source, bytes).unwrap();
            let image = unsafe { sample.0.image_buffer() }.unwrap();
            assert_eq!(
                CVPixelBufferGetPixelFormatType(&image),
                kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
            );
            assert_eq!(CVPixelBufferGetPlaneCount(&image), 2);
            assert_eq!(
                compacted_bytes,
                CVPixelBufferGetIOSurface(Some(&image)).unwrap().alloc_size()
            );
            assert!(compacted_bytes <= bytes / 2);
            assert_eq!(
                [
                    CVPixelBufferGetWidth(&image),
                    CVPixelBufferGetHeight(&image)
                ],
                expected_dimensions
            );
            assert_eq!(plan.uv, expected_uv);
            let _lock = PixelLock::new(&image, CVPixelBufferLockFlags::ReadOnly).unwrap();
            let luma = ImageBuffer::plane(&image, 0).unwrap();
            let chroma = ImageBuffer::plane(&image, 1).unwrap();
            let y = unsafe {
                *luma.data.cast::<u8>().add(luma.height / 2 * luma.row_bytes + luma.width / 2)
            };
            let cbcr = unsafe {
                chroma
                    .data
                    .cast::<u8>()
                    .add(chroma.height / 2 * chroma.row_bytes + chroma.width / 2 * 2)
            };
            // Full-range BT.709 for the source RGB value (200, 100, 30).
            assert!(y.abs_diff(116) <= 1);
            assert!(unsafe { *cbcr }.abs_diff(82) <= 1);
            assert!(unsafe { *cbcr.add(1) }.abs_diff(181) <= 1);
        }
    }
}
