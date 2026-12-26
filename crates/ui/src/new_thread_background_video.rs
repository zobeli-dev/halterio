//! Video wallpapers on macOS: AVFoundation reads the file and the system
//! decoder (hardware for H.264 and HEVC) hands back BGRA frames already scaled
//! to the wallpaper's size, so the CPU only copies pixels. No audio is read.

use crate::new_thread_background_motion::Pixels;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_av_foundation::{
    AVAssetReader, AVAssetReaderStatus, AVAssetReaderTrackOutput, AVAssetTrack, AVMediaTypeVideo,
    AVURLAsset,
};
use objc2_core_foundation::{CFString, CGAffineTransform};
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::{
    CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight,
    CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferUnlockBaseAddress, kCVPixelBufferHeightKey, kCVPixelBufferPixelFormatTypeKey,
    kCVPixelBufferWidthKey, kCVPixelFormatType_32BGRA, kCVReturnSuccess,
};
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};
use std::path::Path;
use std::time::Duration;

/// Fallback frame time when the track states no frame rate.
const DEFAULT_FRAME: Duration = Duration::from_nanos(1_000_000_000 / 30);

/// The track's display rotation, in quarter turns clockwise.
fn quarter_turns(transform: CGAffineTransform) -> u8 {
    let angle = transform.b.atan2(transform.a).to_degrees().round() as i32;
    (angle.rem_euclid(360) / 90) as u8
}

struct Reader {
    reader: Retained<AVAssetReader>,
    output: Retained<AVAssetReaderTrackOutput>,
    turns: u8,
    /// The track's nominal frame time, for the last frame of a pass.
    frame: Duration,
}

fn cf_key(key: &CFString) -> &NSString {
    // CFString and NSString are toll-free bridged.
    unsafe { &*(key as *const CFString).cast::<NSString>() }
}

fn open(path: &Path, max_edge: u32) -> Result<Reader, String> {
    unsafe {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        let asset = AVURLAsset::URLAssetWithURL_options(&url, None);
        let media = AVMediaTypeVideo.ok_or("AVFoundation has no video media type")?;
        #[allow(deprecated)]
        let tracks = asset.tracksWithMediaType(media);
        let track: Retained<AVAssetTrack> = tracks
            .firstObject()
            .ok_or("This video has no picture track.")?;
        let natural = track.naturalSize();
        let turns = quarter_turns(track.preferredTransform());
        let rate = track.nominalFrameRate();
        let frame = if rate.is_finite() && rate > 0.0 {
            Duration::from_secs_f64(1.0 / rate as f64)
        } else {
            DEFAULT_FRAME
        };
        // Ask the decoder for frames that already fit the wallpaper's size.
        let (width, height) = (natural.width.abs(), natural.height.abs());
        let scale = (max_edge as f64 / width.max(height).max(1.0)).min(1.0);
        let even = |side: f64| (((side * scale) / 2.0).round() * 2.0).max(2.0);
        let format = NSNumber::new_u32(kCVPixelFormatType_32BGRA);
        let out_width = NSNumber::new_f64(even(width));
        let out_height = NSNumber::new_f64(even(height));
        let settings = NSDictionary::<NSString, AnyObject>::from_slices(
            &[
                cf_key(kCVPixelBufferPixelFormatTypeKey),
                cf_key(kCVPixelBufferWidthKey),
                cf_key(kCVPixelBufferHeightKey),
            ],
            &[format.as_ref(), out_width.as_ref(), out_height.as_ref()],
        );
        let output = AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(
            &track,
            Some(&settings),
        );
        // Frames are copied out at once; sharing the decoder's buffers saves
        // a copy per frame.
        output.setAlwaysCopiesSampleData(false);
        let reader = AVAssetReader::assetReaderWithAsset_error(&asset)
            .map_err(|error| error.localizedDescription().to_string())?;
        reader.addOutput(&output);
        if !reader.startReading() {
            return Err(reader
                .error()
                .map(|error| error.localizedDescription().to_string())
                .unwrap_or_else(|| "This video can’t be read.".into()));
        }
        Ok(Reader {
            reader,
            output,
            turns,
            frame,
        })
    }
}

impl Reader {
    fn next(&self) -> Option<Retained<CMSampleBuffer>> {
        unsafe { self.output.copyNextSampleBuffer() }
    }

    fn failed(&self) -> Option<String> {
        unsafe {
            (self.reader.status() == AVAssetReaderStatus::Failed).then(|| {
                self.reader
                    .error()
                    .map(|error| error.localizedDescription().to_string())
                    .unwrap_or_else(|| "This video can’t be read.".into())
            })
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        unsafe { self.reader.cancelReading() };
    }
}

/// Decoded samples carry no duration of their own; a frame lasts until the
/// next one's presentation time.
fn presentation_seconds(sample: &CMSampleBuffer) -> Option<f64> {
    let seconds = unsafe { sample.presentation_time_stamp().seconds() };
    seconds.is_finite().then_some(seconds)
}

/// Copy a sample's BGRA rows into an upright frame, keeping BGRA order.
fn bgra(sample: &CMSampleBuffer, turns: u8) -> Option<image::RgbaImage> {
    let buffer = unsafe { sample.image_buffer() }?;
    let lock = CVPixelBufferLockFlags::ReadOnly;
    if unsafe { CVPixelBufferLockBaseAddress(&buffer, lock) } != kCVReturnSuccess {
        return None;
    }
    let width = CVPixelBufferGetWidth(&buffer);
    let height = CVPixelBufferGetHeight(&buffer);
    let stride = CVPixelBufferGetBytesPerRow(&buffer);
    let base = CVPixelBufferGetBaseAddress(&buffer).cast::<u8>();
    let frame = (!base.is_null() && width > 0 && height > 0).then(|| {
        let row_bytes = width * 4;
        let mut pixels = vec![0u8; row_bytes * height];
        for (row, line) in pixels.chunks_exact_mut(row_bytes).enumerate() {
            line.copy_from_slice(unsafe {
                std::slice::from_raw_parts(base.add(row * stride), row_bytes)
            });
        }
        pixels
    });
    unsafe { CVPixelBufferUnlockBaseAddress(&buffer, lock) };
    let frame = image::RgbaImage::from_raw(width as u32, height as u32, frame?)?;
    Some(match turns {
        1 => image::imageops::rotate90(&frame),
        2 => image::imageops::rotate180(&frame),
        3 => image::imageops::rotate270(&frame),
        _ => frame,
    })
}

/// One pass through the video: `frame` gets each picture and how long it
/// shows, until it returns false. Frames that would play faster than
/// `min_frame` are skipped before they are copied, their time going to the
/// next one shown.
pub(crate) fn for_each_frame(
    path: &Path,
    max_edge: u32,
    min_frame: Duration,
    frame: &mut dyn FnMut(Pixels, Duration) -> bool,
) -> Result<(), String> {
    let reader = open(path, max_edge)?;
    let mut carry = Duration::ZERO;
    let mut shown = 0usize;
    let mut emit = |sample: &CMSampleBuffer, length: Duration| -> bool {
        let length = length + std::mem::take(&mut carry);
        if length < min_frame {
            carry = length;
            return true;
        }
        let Some(image) = bgra(sample, reader.turns) else {
            return true;
        };
        shown += 1;
        frame(Pixels { image, bgra: true }, length)
    };
    let mut pending: Option<(Retained<CMSampleBuffer>, Option<f64>)> = None;
    let mut last_gap = reader.frame;
    while let Some(sample) = reader.next() {
        let at = presentation_seconds(&sample);
        if let Some((previous, previous_at)) = pending.replace((sample, at)) {
            let gap = match (previous_at, at) {
                (Some(start), Some(end)) if end > start => Duration::from_secs_f64(end - start),
                _ => reader.frame,
            };
            last_gap = gap;
            if !emit(&previous, gap) {
                return Ok(());
            }
        }
    }
    if let Some((last, _)) = pending
        && !emit(&last, last_gap)
    {
        return Ok(());
    }
    match reader.failed() {
        Some(error) if shown == 0 => Err(error),
        _ if shown == 0 => Err("This video has no frames.".into()),
        _ => Ok(()),
    }
}

/// The video's first picture, upright and scaled to `max_edge`.
pub(crate) fn first_frame(path: &Path, max_edge: u32) -> Result<image::RgbaImage, String> {
    let reader = open(path, max_edge)?;
    while let Some(sample) = reader.next() {
        if let Some(image) = bgra(&sample, reader.turns) {
            return Ok(Pixels { image, bgra: true }.into_rgba());
        }
    }
    Err(reader
        .failed()
        .unwrap_or_else(|| "This video has no frames.".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name)
    }

    #[test]
    fn reads_every_frame_with_its_timing() {
        let mut frames = Vec::new();
        for_each_frame(
            &fixture("wallpaper-clip.mp4"),
            1280,
            Duration::from_millis(33),
            &mut |frame, delay| {
                frames.push((frame.image.dimensions(), delay));
                true
            },
        )
        .unwrap();
        assert_eq!(frames.len(), 12);
        assert!(frames.iter().all(|(size, _)| *size == (96, 54)));
        let total: Duration = frames.iter().map(|(_, delay)| *delay).sum();
        assert!((total.as_secs_f64() - 0.5).abs() < 0.01, "{total:?}");
    }

    #[test]
    fn frames_faster_than_the_cap_are_skipped_before_copying() {
        let mut delays = Vec::new();
        // 24 fps under a 50 ms cap: every other frame, each twice as long.
        for_each_frame(
            &fixture("wallpaper-clip.mp4"),
            1280,
            Duration::from_millis(50),
            &mut |_, delay| {
                delays.push(delay);
                true
            },
        )
        .unwrap();
        assert_eq!(delays.len(), 6);
        assert!(delays.iter().all(|delay| delay.as_millis() == 83));
    }

    #[test]
    fn the_decoder_scales_and_rotation_is_applied() {
        let small = first_frame(&fixture("wallpaper-clip.mp4"), 48).unwrap();
        assert_eq!(small.dimensions(), (48, 28));
        let portrait = first_frame(&fixture("wallpaper-portrait.mp4"), 1280).unwrap();
        assert_eq!(portrait.dimensions(), (54, 96));
        // The same stream flagged to display 90° counter-clockwise (an
        // ffmpeg `display_rotation 90`): upright is the plain frame turned
        // that way.
        let plain = first_frame(&fixture("wallpaper-clip.mp4"), 1280).unwrap();
        assert_eq!(portrait, image::imageops::rotate270(&plain));
    }

    #[test]
    fn a_file_that_is_not_a_video_is_an_error() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("broken.mp4");
        std::fs::write(&path, b"not a video").unwrap();
        assert!(first_frame(&path, 1280).is_err());
    }

    #[test]
    fn display_rotation_maps_to_quarter_turns() {
        let turn = |a: f64, b: f64| {
            quarter_turns(CGAffineTransform {
                a,
                b,
                c: -b,
                d: a,
                tx: 0.0,
                ty: 0.0,
            })
        };
        assert_eq!(turn(1.0, 0.0), 0);
        assert_eq!(turn(0.0, 1.0), 1);
        assert_eq!(turn(-1.0, 0.0), 2);
        assert_eq!(turn(0.0, -1.0), 3);
    }
}
