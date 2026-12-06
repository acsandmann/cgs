use std::ptr::{self, NonNull};

use objc2_core_foundation::{CFAllocator, CFDictionary, CFNumber, CFRetained, CFString, CFType};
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
        let source_size = [
            CVPixelBufferGetWidth(&source),
            CVPixelBufferGetHeight(&source),
        ];
        if CVPixelBufferGetPixelFormatType(&source) != kCVPixelFormatType_32BGRA
            || self.origin[0] + self.crop[0] > source_size[0]
            || self.origin[1] + self.crop[1] > source_size[1]
        {
            return None;
        }
        let destination =
            allocate(self.dimensions, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange)?;
        let bytes = CVPixelBufferGetIOSurface(Some(&destination))?.alloc_size();
        if bytes >= original_bytes {
            return None;
        }
        let input = self.crop_source(&source, source_size)?;
        let session = PixelTransfer::new()?;
        if unsafe { VTPixelTransferSessionTransferImage(&session.0, &input, &destination) } != 0 {
            return None;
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

    fn crop_source(
        self,
        source: &CVPixelBuffer,
        [width, height]: [usize; 2],
    ) -> Option<CFRetained<CVPixelBuffer>> {
        // Give the transfer its own attachments while sharing the captured pixels.
        let surface = CVPixelBufferGetIOSurface(Some(source))?;
        let mut input = ptr::null_mut();
        if unsafe {
            CVPixelBufferCreateWithIOSurface(None, &surface, None, NonNull::from(&mut input))
        } != kCVReturnSuccess
        {
            return None;
        }
        let input = unsafe { CFRetained::from_raw(NonNull::new(input)?) };
        let [x, y] = self.origin.map(|value| value as f64);
        let [crop_width, crop_height] = self.crop.map(|value| value as f64);
        // Aperture offsets are measured from the center, with positive y down.
        let values = [
            crop_width,
            crop_height,
            x + (crop_width - width as f64) / 2.,
            y + (crop_height - height as f64) / 2.,
        ]
        .map(CFNumber::new_f64);
        let keys = unsafe {
            [
                kCVImageBufferCleanApertureWidthKey,
                kCVImageBufferCleanApertureHeightKey,
                kCVImageBufferCleanApertureHorizontalOffsetKey,
                kCVImageBufferCleanApertureVerticalOffsetKey,
            ]
        };
        let aperture = CFDictionary::from_slices(&keys, &values.each_ref().map(|value| &**value));
        unsafe {
            input.set_attachment(
                kCVImageBufferCleanApertureKey,
                &aperture,
                CVAttachmentMode::ShouldNotPropagate,
            );
        }
        Some(input)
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

struct PixelTransfer(CFRetained<CFType>);

impl PixelTransfer {
    fn new() -> Option<Self> {
        let mut session = ptr::null_mut();
        if unsafe { VTPixelTransferSessionCreate(None, NonNull::from(&mut session)) } != 0 {
            return None;
        }
        let session = Self(unsafe { CFRetained::from_raw(NonNull::new(session)?) });
        for (key, value) in unsafe {
            [
                (
                    kVTPixelTransferPropertyKey_ScalingMode,
                    kVTScalingMode_CropSourceToCleanAperture,
                ),
                (
                    kVTPixelTransferPropertyKey_DestinationYCbCrMatrix,
                    kCVImageBufferYCbCrMatrix_ITU_R_709_2,
                ),
                (
                    kVTPixelTransferPropertyKey_DownsamplingMode,
                    kVTDownsamplingMode_Average,
                ),
            ]
        } {
            if unsafe { VTSessionSetProperty(&session.0, key, value) } != 0 {
                return None;
            }
        }
        Some(session)
    }
}

impl Drop for PixelTransfer {
    fn drop(&mut self) { unsafe { VTPixelTransferSessionInvalidate(&self.0) }; }
}

#[link(name = "VideoToolbox", kind = "framework")]
unsafe extern "C-unwind" {
    static kVTPixelTransferPropertyKey_ScalingMode: &'static CFString;
    static kVTScalingMode_CropSourceToCleanAperture: &'static CFString;
    static kVTPixelTransferPropertyKey_DestinationYCbCrMatrix: &'static CFString;
    static kVTPixelTransferPropertyKey_DownsamplingMode: &'static CFString;
    static kVTDownsamplingMode_Average: &'static CFString;

    fn VTPixelTransferSessionCreate(
        allocator: Option<&CFAllocator>,
        session: NonNull<*mut CFType>,
    ) -> i32;

    fn VTPixelTransferSessionInvalidate(session: &CFType);

    fn VTPixelTransferSessionTransferImage(
        session: &CFType,
        source: &CVPixelBuffer,
        destination: &CVPixelBuffer,
    ) -> i32;

    fn VTSessionSetProperty(session: &CFType, key: &CFString, value: &CFType) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;

    struct PixelLock<'a>(&'a CVPixelBuffer, CVPixelBufferLockFlags);

    impl<'a> PixelLock<'a> {
        fn new(buffer: &'a CVPixelBuffer, flags: CVPixelBufferLockFlags) -> Self {
            assert_eq!(
                unsafe { CVPixelBufferLockBaseAddress(buffer, flags) },
                kCVReturnSuccess
            );
            Self(buffer, flags)
        }
    }

    impl Drop for PixelLock<'_> {
        fn drop(&mut self) { unsafe { CVPixelBufferUnlockBaseAddress(self.0, self.1) }; }
    }

    #[test]
    fn compaction_keeps_the_visible_pixels_in_a_smaller_surface() {
        let buffer = allocate([512, 256], kCVPixelFormatType_32BGRA).unwrap();
        let bytes = CVPixelBufferGetIOSurface(Some(&buffer)).unwrap().alloc_size();
        {
            let _lock = PixelLock::new(&buffer, CVPixelBufferLockFlags::empty());
            let base = CVPixelBufferGetBaseAddress(&buffer).cast::<u8>();
            let stride = CVPixelBufferGetBytesPerRow(&buffer);
            for y in 0..256 {
                for x in 0..512 {
                    let color = if (64..320).contains(&x) && (32..160).contains(&y) {
                        [30, 100, 200, 255]
                    } else {
                        [0, 0, 0, 255]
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
            ([0.125, 0.125, 0.5, 0.5], [256, 128], [258, 130], [
                1. / 258.,
                1. / 130.,
                256. / 258.,
                128. / 130.,
            ]),
            ([0.125, 0.125, 0.5, 0.5], [128, 64], [130, 66], [
                1. / 258.,
                1. / 130.,
                256. / 258.,
                128. / 130.,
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
            let _lock = PixelLock::new(&image, CVPixelBufferLockFlags::ReadOnly);
            let [width, height] = expected_dimensions;
            let luma = CVPixelBufferGetBaseAddressOfPlane(&image, 0).cast::<u8>();
            let chroma = CVPixelBufferGetBaseAddressOfPlane(&image, 1).cast::<u8>();
            let luma_stride = CVPixelBufferGetBytesPerRowOfPlane(&image, 0);
            let chroma_stride = CVPixelBufferGetBytesPerRowOfPlane(&image, 1);
            let mut points = vec![(width / 2, height / 2)];
            if uv[0] > 0. {
                points.extend([(width / 8, height / 8), (width * 7 / 8, height * 7 / 8)]);
            }
            for (x, y) in points {
                let luma = unsafe { *luma.add(y * luma_stride + x) };
                let cbcr = unsafe { chroma.add(y / 2 * chroma_stride + x / 2 * 2) };
                // Full-range BT.709 for the source RGB value (200, 100, 30).
                assert!(luma.abs_diff(116) <= 1, "luma at ({x}, {y}) was {luma}");
                assert!(unsafe { *cbcr }.abs_diff(82) <= 1);
                assert!(unsafe { *cbcr.add(1) }.abs_diff(181) <= 1);
            }
        }
    }
}
