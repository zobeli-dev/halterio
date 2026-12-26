//! Hardware H.264 decoding with VideoToolbox (macOS). Pictures come out as
//! IOSurface-backed NV12 pixel buffers that GPUI paints as they are
//! (`Window::paint_surface`): no CPU colour conversion and no texture upload,
//! as WebCodecs does for t3code's device viewer. A rotated simulator is
//! turned upright by VideoToolbox's pixel rotation (macOS 13 and later).

use std::ffi::c_void;
use std::ptr;
use std::sync::{Mutex, OnceLock};

use core_foundation::base::{CFRelease, CFType, CFTypeRef, TCFType as _, kCFAllocatorDefault};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef, CFMutableDictionary};
use core_foundation::number::CFNumber;
use core_foundation::string::{CFString, CFStringRef};
use core_video::image_buffer::CVImageBufferRef;
use core_video::pixel_buffer::{
    CVPixelBuffer, CVPixelBufferRef, kCVPixelBufferHeightKey, kCVPixelBufferIOSurfacePropertiesKey,
    kCVPixelBufferMetalCompatibilityKey, kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
};

use super::stream::Rotation;

type OSStatus = i32;
type CFAllocatorRef = *const c_void;
type CMFormatDescriptionRef = *mut c_void;
type CMBlockBufferRef = *mut c_void;
type CMSampleBufferRef = *mut c_void;
type VTDecompressionSessionRef = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}

type OutputCallback = extern "C" fn(
    refcon: *mut c_void,
    frame_refcon: *mut c_void,
    status: OSStatus,
    info_flags: u32,
    image: CVImageBufferRef,
    pts: CMTime,
    duration: CMTime,
);

#[repr(C)]
struct OutputCallbackRecord {
    callback: OutputCallback,
    refcon: *mut c_void,
}

#[link(name = "CoreMedia", kind = "framework")]
unsafe extern "C" {
    static kCFAllocatorNull: CFAllocatorRef;
    fn CMVideoFormatDescriptionCreateFromH264ParameterSets(
        allocator: CFAllocatorRef,
        count: usize,
        pointers: *const *const u8,
        sizes: *const usize,
        nal_length_size: i32,
        out: *mut CMFormatDescriptionRef,
    ) -> OSStatus;
    fn CMBlockBufferCreateWithMemoryBlock(
        allocator: CFAllocatorRef,
        memory: *mut c_void,
        block_length: usize,
        block_allocator: CFAllocatorRef,
        custom_source: *const c_void,
        offset: usize,
        data_length: usize,
        flags: u32,
        out: *mut CMBlockBufferRef,
    ) -> OSStatus;
    fn CMSampleBufferCreateReady(
        allocator: CFAllocatorRef,
        data: CMBlockBufferRef,
        format: CMFormatDescriptionRef,
        samples: isize,
        timings: isize,
        timing: *const c_void,
        sizes_count: isize,
        sizes: *const usize,
        out: *mut CMSampleBufferRef,
    ) -> OSStatus;
}

#[link(name = "VideoToolbox", kind = "framework")]
unsafe extern "C" {
    static kVTDecompressionPropertyKey_RealTime: CFStringRef;
    fn VTDecompressionSessionCreate(
        allocator: CFAllocatorRef,
        format: CMFormatDescriptionRef,
        decoder_specification: *const c_void,
        image_attributes: *const c_void,
        callback: *const OutputCallbackRecord,
        out: *mut VTDecompressionSessionRef,
    ) -> OSStatus;
    fn VTDecompressionSessionDecodeFrame(
        session: VTDecompressionSessionRef,
        sample: CMSampleBufferRef,
        flags: u32,
        frame_refcon: *mut c_void,
        info_out: *mut u32,
    ) -> OSStatus;
    fn VTDecompressionSessionWaitForAsynchronousFrames(
        session: VTDecompressionSessionRef,
    ) -> OSStatus;
    fn VTDecompressionSessionInvalidate(session: VTDecompressionSessionRef);
    fn VTSessionSetProperty(session: *mut c_void, key: CFStringRef, value: CFTypeRef) -> OSStatus;
}

/// What the decoder hands out, always in an IOSurface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    /// NV12 full range: what GPUI's surface pass reads.
    Nv12,
    /// What a Core Animation layer shows as its contents.
    Bgra,
}

impl PixelFormat {
    fn os_type(self) -> u32 {
        match self {
            PixelFormat::Nv12 => kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
            PixelFormat::Bgra => core_video::pixel_buffer::kCVPixelFormatType_32BGRA,
        }
    }

    fn of(picture: &Picture) -> Self {
        if picture.0.get_pixel_format() == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange {
            PixelFormat::Nv12
        } else {
            PixelFormat::Bgra
        }
    }
}

/// Pixel buffer attributes for `format`, Metal-compatible, in an IOSurface.
fn surface_attributes(
    format: PixelFormat,
    size: Option<(u32, u32)>,
) -> CFMutableDictionary<CFType, CFType> {
    let mut attributes = CFMutableDictionary::new();
    // SAFETY: CoreVideo's key constants are static CFStrings.
    unsafe {
        let key = |key: CFStringRef| CFString::wrap_under_get_rule(key).as_CFType();
        attributes.set(
            key(kCVPixelBufferPixelFormatTypeKey),
            CFNumber::from(format.os_type() as i32).as_CFType(),
        );
        attributes.set(
            key(kCVPixelBufferIOSurfacePropertiesKey),
            CFDictionary::<CFString, CFString>::from_CFType_pairs(&[]).as_CFType(),
        );
        attributes.set(
            key(kCVPixelBufferMetalCompatibilityKey),
            CFBoolean::true_value().as_CFType(),
        );
        if let Some((width, height)) = size {
            attributes.set(
                key(kCVPixelBufferWidthKey),
                CFNumber::from(width as i32).as_CFType(),
            );
            attributes.set(
                key(kCVPixelBufferHeightKey),
                CFNumber::from(height as i32).as_CFType(),
            );
        }
    }
    attributes
}

/// A decoded picture, painted with `Window::paint_surface`.
#[derive(Clone)]
pub struct Picture(pub CVPixelBuffer);

// SAFETY: a CoreVideo buffer is reference counted with atomic CF retain and
// release, and nothing writes to a picture once the decoder hands it out.
unsafe impl Send for Picture {}
unsafe impl Sync for Picture {}

impl Picture {
    pub fn width(&self) -> u32 {
        self.0.get_width() as u32
    }

    pub fn height(&self) -> u32 {
        self.0.get_height() as u32
    }
}

/// The SPS and PPS units and NAL length size of an `avcC` record.
pub struct Avcc {
    pub parameter_sets: Vec<Vec<u8>>,
    pub nal_length_size: i32,
}

/// Parse an `AVCDecoderConfigurationRecord`.
pub fn parse_avcc(record: &[u8]) -> Option<Avcc> {
    if record.len() < 7 || record[0] != 1 {
        return None;
    }
    let nal_length_size = i32::from(record[4] & 3) + 1;
    let mut parameter_sets = Vec::new();
    let mut at = 5;
    let mut read_sets = |count: usize, at: &mut usize| -> Option<()> {
        for _ in 0..count {
            let len = usize::from(u16::from_be_bytes([
                *record.get(*at)?,
                *record.get(*at + 1)?,
            ]));
            *at += 2;
            parameter_sets.push(record.get(*at..*at + len)?.to_vec());
            *at += len;
        }
        Some(())
    };
    let sps = usize::from(record[at] & 0x1f);
    at += 1;
    read_sets(sps, &mut at)?;
    let pps = usize::from(*record.get(at)?);
    at += 1;
    read_sets(pps, &mut at)?;
    (sps > 0 && pps > 0).then_some(Avcc {
        parameter_sets,
        nal_length_size,
    })
}

/// One VideoToolbox session for one stream description. Decoding is
/// synchronous: each `decode` returns the picture it produced.
pub struct Decoder {
    session: VTDecompressionSessionRef,
    format: CMFormatDescriptionRef,
    /// Written by the output callback; boxed so its address stays put.
    output: Box<Mutex<Option<Picture>>>,
}

extern "C" fn on_output(
    refcon: *mut c_void,
    _frame_refcon: *mut c_void,
    status: OSStatus,
    _info_flags: u32,
    image: CVImageBufferRef,
    _pts: CMTime,
    _duration: CMTime,
) {
    if status != 0 || image.is_null() {
        return;
    }
    // SAFETY: `refcon` is the decoder's boxed slot, alive for the session;
    // the image is valid for the call, and the get rule retains it.
    let slot = unsafe { &*(refcon as *const Mutex<Option<Picture>>) };
    let buffer = unsafe { CVPixelBuffer::wrap_under_get_rule(image as _) };
    if let Ok(mut slot) = slot.lock() {
        *slot = Some(Picture(buffer));
    }
}

impl Decoder {
    pub fn new(avcc: &Avcc, pixels: PixelFormat) -> Result<Self, String> {
        let pointers: Vec<*const u8> = avcc.parameter_sets.iter().map(|s| s.as_ptr()).collect();
        let sizes: Vec<usize> = avcc.parameter_sets.iter().map(Vec::len).collect();
        let mut format: CMFormatDescriptionRef = ptr::null_mut();
        // SAFETY: the pointers and sizes describe live parameter sets.
        let status = unsafe {
            CMVideoFormatDescriptionCreateFromH264ParameterSets(
                kCFAllocatorDefault as _,
                pointers.len(),
                pointers.as_ptr(),
                sizes.as_ptr(),
                avcc.nal_length_size,
                &mut format,
            )
        };
        if status != 0 {
            return Err(format!("unreadable H.264 parameter sets ({status})"));
        }

        let attributes = surface_attributes(pixels, None);

        let output = Box::new(Mutex::new(None));
        let record = OutputCallbackRecord {
            callback: on_output,
            refcon: &*output as *const Mutex<Option<Picture>> as *mut c_void,
        };
        let mut session: VTDecompressionSessionRef = ptr::null_mut();
        // SAFETY: `format` and `attributes` are valid; VideoToolbox copies
        // the callback record.
        let status = unsafe {
            VTDecompressionSessionCreate(
                kCFAllocatorDefault as _,
                format,
                ptr::null(),
                attributes.as_concrete_TypeRef() as *const c_void,
                &record,
                &mut session,
            )
        };
        if status != 0 {
            // SAFETY: created above and not shared.
            unsafe { CFRelease(format as CFTypeRef) };
            return Err(format!("VideoToolbox could not start ({status})"));
        }
        // SAFETY: a live session and a static key.
        unsafe {
            VTSessionSetProperty(
                session,
                kVTDecompressionPropertyKey_RealTime,
                CFBoolean::true_value().as_CFTypeRef(),
            );
        }
        Ok(Decoder {
            session,
            format,
            output,
        })
    }

    /// Decode one AVCC sample (length-prefixed NAL units).
    pub fn decode(&mut self, sample: &[u8]) -> Result<Option<Picture>, String> {
        let mut block: CMBlockBufferRef = ptr::null_mut();
        // SAFETY: the block borrows `sample` (kCFAllocatorNull frees nothing)
        // and lives only until the synchronous decode below returns.
        let status = unsafe {
            CMBlockBufferCreateWithMemoryBlock(
                kCFAllocatorDefault as _,
                sample.as_ptr() as *mut c_void,
                sample.len(),
                kCFAllocatorNull,
                ptr::null(),
                0,
                sample.len(),
                0,
                &mut block,
            )
        };
        if status != 0 {
            return Err(format!("could not wrap an H.264 sample ({status})"));
        }
        let mut buffer: CMSampleBufferRef = ptr::null_mut();
        let size = sample.len();
        // SAFETY: `block` and `format` are live.
        let status = unsafe {
            CMSampleBufferCreateReady(
                kCFAllocatorDefault as _,
                block,
                self.format,
                1,
                0,
                ptr::null(),
                1,
                &size,
                &mut buffer,
            )
        };
        // SAFETY: the sample buffer holds its own reference to the block.
        unsafe { CFRelease(block as CFTypeRef) };
        if status != 0 {
            return Err(format!("could not frame an H.264 sample ({status})"));
        }
        let mut info = 0;
        // SAFETY: a live session and sample; no asynchronous flag, so the
        // output callback runs before this returns.
        let status = unsafe {
            let status = VTDecompressionSessionDecodeFrame(
                self.session,
                buffer,
                0,
                ptr::null_mut(),
                &mut info,
            );
            VTDecompressionSessionWaitForAsynchronousFrames(self.session);
            CFRelease(buffer as CFTypeRef);
            status
        };
        if status != 0 {
            return Err(format!("VideoToolbox could not decode a frame ({status})"));
        }
        Ok(self.output.lock().ok().and_then(|mut slot| slot.take()))
    }
}

type VTPixelRotationSessionRef = *mut c_void;
type CVPixelBufferPoolRef = *mut c_void;

unsafe extern "C" {
    fn CVPixelBufferPoolCreate(
        allocator: CFAllocatorRef,
        pool_attributes: CFDictionaryRef,
        buffer_attributes: CFDictionaryRef,
        out: *mut CVPixelBufferPoolRef,
    ) -> i32;
    fn CVPixelBufferPoolCreatePixelBuffer(
        allocator: CFAllocatorRef,
        pool: CVPixelBufferPoolRef,
        out: *mut CVPixelBufferRef,
    ) -> i32;
}

/// VideoToolbox's pixel rotation, looked up at run time: it is macOS 13+
/// and Halterio runs on 12.
type RotationCreate =
    unsafe extern "C" fn(CFAllocatorRef, *mut VTPixelRotationSessionRef) -> OSStatus;
type RotationRotate =
    unsafe extern "C" fn(VTPixelRotationSessionRef, CVPixelBufferRef, CVPixelBufferRef) -> OSStatus;
type RotationInvalidate = unsafe extern "C" fn(VTPixelRotationSessionRef);

struct RotationApi {
    create: RotationCreate,
    rotate: RotationRotate,
    invalidate: RotationInvalidate,
    key: CFStringRef,
    clockwise: CFStringRef,
    counter_clockwise: CFStringRef,
    half: CFStringRef,
}

// SAFETY: function pointers and static CFStrings from VideoToolbox.
unsafe impl Send for RotationApi {}
unsafe impl Sync for RotationApi {}

fn rotation_api() -> Option<&'static RotationApi> {
    static API: OnceLock<Option<RotationApi>> = OnceLock::new();
    API.get_or_init(|| {
        // SAFETY: VideoToolbox is linked; each symbol is the documented
        // function or `CFStringRef` constant of that name.
        unsafe {
            let symbol = |name: &std::ffi::CStr| {
                let found = libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr());
                (!found.is_null()).then_some(found)
            };
            let constant = |name: &std::ffi::CStr| symbol(name).map(|p| *(p as *const CFStringRef));
            Some(RotationApi {
                create: std::mem::transmute::<*mut c_void, RotationCreate>(symbol(
                    c"VTPixelRotationSessionCreate",
                )?),
                rotate: std::mem::transmute::<*mut c_void, RotationRotate>(symbol(
                    c"VTPixelRotationSessionRotateImage",
                )?),
                invalidate: std::mem::transmute::<*mut c_void, RotationInvalidate>(symbol(
                    c"VTPixelRotationSessionInvalidate",
                )?),
                key: constant(c"kVTPixelRotationPropertyKey_Rotation")?,
                clockwise: constant(c"kVTRotation_CW90")?,
                counter_clockwise: constant(c"kVTRotation_CCW90")?,
                half: constant(c"kVTRotation_180")?,
            })
        }
    })
    .as_ref()
}

/// Turns pictures upright in hardware, into NV12 surfaces from a pool.
pub struct Rotator {
    api: &'static RotationApi,
    session: VTPixelRotationSessionRef,
    rotation: Rotation,
    pool: Option<((u32, u32, PixelFormat), CVPixelBufferPoolRef)>,
}

impl Rotator {
    /// `None` before macOS 13.
    pub fn new() -> Option<Self> {
        let api = rotation_api()?;
        let mut session = ptr::null_mut();
        // SAFETY: a valid out pointer.
        let status = unsafe { (api.create)(kCFAllocatorDefault as _, &mut session) };
        (status == 0).then_some(Rotator {
            api,
            session,
            rotation: Rotation::None,
            pool: None,
        })
    }

    pub fn rotate(&mut self, picture: &Picture, rotation: Rotation) -> Result<Picture, String> {
        let value = match rotation {
            Rotation::None => return Ok(picture.clone()),
            Rotation::Clockwise => self.api.clockwise,
            Rotation::CounterClockwise => self.api.counter_clockwise,
            Rotation::Half => self.api.half,
        };
        if self.rotation != rotation {
            // SAFETY: a live session, its rotation key and a CFString value.
            let status = unsafe { VTSessionSetProperty(self.session, self.api.key, value as _) };
            if status != 0 {
                return Err(format!("could not set the rotation ({status})"));
            }
            self.rotation = rotation;
        }
        let (width, height) = (picture.width(), picture.height());
        let size = match rotation {
            Rotation::Clockwise | Rotation::CounterClockwise => (height, width),
            _ => (width, height),
        };
        let key = (size.0, size.1, PixelFormat::of(picture));
        if self.pool.as_ref().is_none_or(|(at, _)| *at != key) {
            self.release_pool();
            let attributes = surface_attributes(PixelFormat::of(picture), Some(size));
            let mut pool = ptr::null_mut();
            // SAFETY: valid attributes and out pointer.
            let status = unsafe {
                CVPixelBufferPoolCreate(
                    kCFAllocatorDefault as _,
                    ptr::null(),
                    attributes.as_concrete_TypeRef(),
                    &mut pool,
                )
            };
            if status != 0 {
                return Err(format!("could not allocate rotated frames ({status})"));
            }
            self.pool = Some((key, pool));
        }
        let pool = self
            .pool
            .as_ref()
            .map_or(ptr::null_mut(), |(_, pool)| *pool);
        let mut out: CVPixelBufferRef = ptr::null_mut();
        // SAFETY: a live pool; the new buffer is ours (create rule).
        let status =
            unsafe { CVPixelBufferPoolCreatePixelBuffer(kCFAllocatorDefault as _, pool, &mut out) };
        if status != 0 {
            return Err(format!("could not allocate a rotated frame ({status})"));
        }
        let rotated = unsafe { CVPixelBuffer::wrap_under_create_rule(out) };
        // SAFETY: a live session and two live pixel buffers.
        let status = unsafe {
            (self.api.rotate)(
                self.session,
                picture.0.as_concrete_TypeRef(),
                rotated.as_concrete_TypeRef(),
            )
        };
        if status != 0 {
            return Err(format!("could not rotate a frame ({status})"));
        }
        Ok(Picture(rotated))
    }

    fn release_pool(&mut self) {
        if let Some((_, pool)) = self.pool.take() {
            // SAFETY: created by `CVPixelBufferPoolCreate` and owned here.
            unsafe { CFRelease(pool as CFTypeRef) };
        }
    }
}

impl Drop for Rotator {
    fn drop(&mut self) {
        self.release_pool();
        // SAFETY: invalidate, then release the session created in `new`.
        unsafe {
            (self.api.invalidate)(self.session);
            CFRelease(self.session as CFTypeRef);
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: invalidating first stops callbacks into `output`.
        unsafe {
            VTDecompressionSessionInvalidate(self.session);
            CFRelease(self.session as CFTypeRef);
            CFRelease(self.format as CFTypeRef);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avcc_records_yield_sps_and_pps() {
        let record = [
            1, 0x64, 0, 0x1f, 0xff, 0xe1, 0, 3, 0x67, 0x64, 0x1f, 1, 0, 2, 0x68, 0xee,
        ];
        let avcc = parse_avcc(&record).unwrap();
        assert_eq!(avcc.nal_length_size, 4);
        assert_eq!(
            avcc.parameter_sets,
            vec![vec![0x67, 0x64, 0x1f], vec![0x68, 0xee]]
        );
        assert!(parse_avcc(&record[..9]).is_none());
    }

    /// Annex B NAL units, without their start codes.
    fn nal_units(stream: &[u8]) -> Vec<&[u8]> {
        let mut starts = Vec::new();
        let mut i = 0;
        while i + 3 <= stream.len() {
            if stream[i..].starts_with(&[0, 0, 1]) {
                starts.push(i + 3);
                i += 3;
            } else {
                i += 1;
            }
        }
        starts
            .iter()
            .enumerate()
            .map(|(n, &start)| {
                let mut end = starts.get(n + 1).map_or(stream.len(), |next| next - 3);
                while end > start && stream[end - 1] == 0 {
                    end -= 1;
                }
                &stream[start..end]
            })
            .collect()
    }

    /// What serve-sim sends, built from an OpenH264 keyframe: an avcC record
    /// and one AVCC sample, decoded by VideoToolbox into the NV12 surface
    /// GPUI paints.
    #[test]
    fn videotoolbox_decodes_avcc_samples_into_nv12_surfaces() {
        use openh264::formats::{RgbSliceU8, YUVBuffer};
        let (width, height) = (128usize, 96usize);
        let rgb: Vec<u8> = (0..width * height)
            .flat_map(|i| [(i % 256) as u8, (i / width) as u8, 128])
            .collect();
        let yuv = YUVBuffer::from_rgb8_source(RgbSliceU8::new(&rgb, (width, height)));
        let mut encoder = openh264::encoder::Encoder::new().unwrap();
        let stream = encoder.encode(&yuv).unwrap().to_vec();

        let units = nal_units(&stream);
        let kind = |unit: &[u8]| unit[0] & 0x1f;
        let sps = units.iter().find(|u| kind(u) == 7).unwrap();
        let pps = units.iter().find(|u| kind(u) == 8).unwrap();
        let mut record = vec![1, sps[1], sps[2], sps[3], 0xff, 0xe1];
        record.extend((sps.len() as u16).to_be_bytes());
        record.extend_from_slice(sps);
        record.push(1);
        record.extend((pps.len() as u16).to_be_bytes());
        record.extend_from_slice(pps);
        let mut sample = Vec::new();
        for unit in units.iter().filter(|u| !matches!(kind(u), 7 | 8)) {
            sample.extend((unit.len() as u32).to_be_bytes());
            sample.extend_from_slice(unit);
        }

        let mut decoder = Decoder::new(&parse_avcc(&record).unwrap(), PixelFormat::Nv12).unwrap();
        let picture = decoder.decode(&sample).unwrap().expect("a decoded picture");
        assert_eq!((picture.width(), picture.height()), (128, 96));
        assert_eq!(
            picture.0.get_pixel_format(),
            kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
        );

        // A landscape simulator: the portrait picture turned on its side.
        let mut rotator = Rotator::new().expect("macOS 13 pixel rotation");
        let turned = rotator.rotate(&picture, Rotation::Clockwise).unwrap();
        assert_eq!((turned.width(), turned.height()), (96, 128));
        assert_eq!(
            turned.0.get_pixel_format(),
            kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
        );
        let half = rotator.rotate(&picture, Rotation::Half).unwrap();
        assert_eq!((half.width(), half.height()), (128, 96));

        // The native layer's BGRA, decoded and turned the same way.
        let mut decoder = Decoder::new(&parse_avcc(&record).unwrap(), PixelFormat::Bgra).unwrap();
        let picture = decoder.decode(&sample).unwrap().expect("a BGRA picture");
        assert_eq!(
            picture.0.get_pixel_format(),
            core_video::pixel_buffer::kCVPixelFormatType_32BGRA
        );
        let turned = rotator
            .rotate(&picture, Rotation::CounterClockwise)
            .unwrap();
        assert_eq!((turned.width(), turned.height()), (96, 128));
        assert_eq!(
            turned.0.get_pixel_format(),
            core_video::pixel_buffer::kCVPixelFormatType_32BGRA
        );
    }
}
