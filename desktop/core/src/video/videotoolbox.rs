//! Decoding with macOS's VideoToolbox, on the hardware where it can.

use std::ffi::c_void;
use std::ptr::{self, NonNull};

use objc2_core_foundation::{
    CFBoolean, CFData, CFDictionary, CFNumber, CFRetained, CFString, CFType,
};
use objc2_core_media::{
    CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMSampleTimingInfo, CMTime,
    CMVideoFormatDescription, CMVideoFormatDescriptionCreate, kCMBlockBufferAssureMemoryNowFlag,
    kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms, kCMTimeInvalid,
    kCMVideoCodecType_H264, kCMVideoCodecType_HEVC,
};
use objc2_core_video::{
    CVImageBuffer, CVPixelBuffer, kCVPixelBufferIOSurfacePropertiesKey,
    kCVPixelBufferMetalCompatibilityKey, kCVPixelBufferPixelFormatTypeKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
};
use objc2_video_toolbox::{
    VTDecodeFrameFlags, VTDecodeInfoFlags, VTDecompressionOutputCallbackRecord,
    VTDecompressionSession,
};

use super::{Codec, Decoder, Frame, Image, Picture};

/// A decoded picture's buffer.
#[derive(Clone)]
pub struct Buffer(CFRetained<CVPixelBuffer>);

// SAFETY: Core Video buffers are reference counted atomically, and nothing writes to
// one after the decoder hands it over.
unsafe impl Send for Buffer {}
// SAFETY: as above; every use only reads.
unsafe impl Sync for Buffer {}

impl Buffer {
    pub fn pixels(&self) -> CFRetained<CVPixelBuffer> {
        self.0.clone()
    }
}

pub struct System {
    session: CFRetained<VTDecompressionSession>,
    format: CFRetained<CMVideoFormatDescription>,
}

fn check(what: &str, status: i32) -> Result<(), String> {
    if status == 0 {
        Ok(())
    } else {
        Err(format!("{what} failed ({status})"))
    }
}

/// Takes over a Create function's result.
///
/// # Safety
/// `object` must be null or a +1 reference.
unsafe fn created<T: objc2_core_foundation::Type>(object: *mut T) -> Result<CFRetained<T>, String> {
    let object = NonNull::new(object).ok_or("the system returned nothing")?;
    // SAFETY: the caller hands over the reference.
    Ok(unsafe { CFRetained::from_raw(object) })
}

/// Gets each picture during `decode_frame`, whose `Vec` it goes into.
unsafe extern "C-unwind" fn decoded(
    _: *mut c_void,
    frames: *mut c_void,
    status: i32,
    _: VTDecodeInfoFlags,
    image: *mut CVImageBuffer,
    time: CMTime,
    _: CMTime,
) {
    let Some(image) = NonNull::new(image).filter(|_| status == 0) else {
        return;
    };
    // SAFETY: `frames` is the `Vec` `decode` passes, alive until it returns, and
    // synchronous decoding calls back on the same thread before then.
    let frames = unsafe { &mut *frames.cast::<Vec<Frame>>() };
    // SAFETY: a decoded image is a live pixel buffer; this keeps a reference to it.
    let image = unsafe { CFRetained::retain(image) };
    // SAFETY: reading a time has no other requirements.
    let time = unsafe { time.seconds() };
    frames.push(Frame {
        time,
        image: Image::Native(Buffer(image)),
    });
}

impl System {
    pub fn new(picture: &Picture) -> Result<Self, String> {
        let (codec, atom) = match picture.codec {
            Codec::H264 => (kCMVideoCodecType_H264, "avcC"),
            Codec::Hevc => (kCMVideoCodecType_HEVC, "hvcC"),
        };
        let atoms = CFDictionary::<CFString, CFData>::from_slices(
            &[&*CFString::from_static_str(atom)],
            &[&*CFData::from_bytes(&picture.config)],
        );
        // SAFETY: a constant of the framework.
        let atoms_key = unsafe { kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms };
        let extensions = CFDictionary::<CFString, CFDictionary<CFString, CFData>>::from_slices(
            &[atoms_key],
            &[&*atoms],
        );
        let mut format: *const CMFormatDescription = ptr::null();
        // SAFETY: the dictionary outlives the call and `format` is a place to write to.
        let status = unsafe {
            CMVideoFormatDescriptionCreate(
                None,
                codec,
                picture.width as i32,
                picture.height as i32,
                Some(extensions.as_opaque()),
                NonNull::from(&mut format),
            )
        };
        check("reading the video's settings", status)?;
        // SAFETY: a Create function's result.
        let format = unsafe { created(format.cast_mut()) }?;

        let pixels = CFNumber::new_i32(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange as i32);
        let nothing = CFDictionary::<CFString, CFType>::empty();
        // SAFETY: constants of the framework.
        let keys = unsafe {
            [
                kCVPixelBufferPixelFormatTypeKey,
                kCVPixelBufferIOSurfacePropertiesKey,
                kCVPixelBufferMetalCompatibilityKey,
            ]
        };
        let values: [&CFType; 3] = [&pixels, &nothing, CFBoolean::new(true)];
        let wanted = CFDictionary::<CFString, CFType>::from_slices(&keys, &values);
        let callback = VTDecompressionOutputCallbackRecord {
            decompressionOutputCallback: Some(decoded),
            decompressionOutputRefCon: ptr::null_mut(),
        };
        let mut session: *mut VTDecompressionSession = ptr::null_mut();
        // SAFETY: everything passed outlives the call, and the callback matches how
        // `decode` uses the session.
        let status = unsafe {
            VTDecompressionSession::create(
                None,
                &format,
                None,
                Some(wanted.as_opaque()),
                &callback,
                NonNull::from(&mut session),
            )
        };
        check("starting the video decoder", status)?;
        // SAFETY: a Create function's result.
        let session = unsafe { created(session) }?;
        Ok(Self { session, format })
    }

    fn sample(&self, data: &[u8], time: f64) -> Result<CFRetained<CMSampleBuffer>, String> {
        let mut block: *mut CMBlockBuffer = ptr::null_mut();
        // SAFETY: with no memory given, the buffer allocates `data.len()` bytes itself.
        let status = unsafe {
            CMBlockBuffer::create_with_memory_block(
                None,
                ptr::null_mut(),
                data.len(),
                None,
                ptr::null(),
                0,
                data.len(),
                kCMBlockBufferAssureMemoryNowFlag,
                NonNull::from(&mut block),
            )
        };
        check("keeping a video frame", status)?;
        // SAFETY: a Create function's result.
        let block = unsafe { created(block) }?;
        // SAFETY: copies `data.len()` bytes into a buffer of that size.
        let status = unsafe {
            CMBlockBuffer::replace_data_bytes(NonNull::from(data).cast(), &block, 0, data.len())
        };
        check("copying a video frame", status)?;
        // SAFETY: making a time and reading a constant have no requirements.
        let timing = unsafe {
            CMSampleTimingInfo {
                duration: kCMTimeInvalid,
                presentationTimeStamp: CMTime::with_seconds(time, 90_000),
                decodeTimeStamp: kCMTimeInvalid,
            }
        };
        let size = data.len();
        let mut sample: *mut CMSampleBuffer = ptr::null_mut();
        // SAFETY: one sample with one timing and one size, all alive for the call.
        let status = unsafe {
            CMSampleBuffer::create_ready(
                None,
                Some(&block),
                Some(&self.format),
                1,
                1,
                &timing,
                1,
                &size,
                NonNull::from(&mut sample),
            )
        };
        check("preparing a video frame", status)?;
        // SAFETY: a Create function's result.
        unsafe { created(sample) }
    }
}

impl Decoder for System {
    fn decode(&mut self, data: &[u8], time: f64) -> Result<Vec<Frame>, String> {
        if data.is_empty() {
            return Ok(Vec::new());
        }
        let sample = self.sample(data, time)?;
        let mut frames: Vec<Frame> = Vec::new();
        // SAFETY: without the asynchronous flag the callback has run, for this frame,
        // by the time this returns, so `frames` outlives its use.
        let status = unsafe {
            self.session.decode_frame(
                &sample,
                VTDecodeFrameFlags(0),
                ptr::from_mut(&mut frames).cast(),
                ptr::null_mut(),
            )
        };
        check("decoding a video frame", status)?;
        Ok(frames)
    }

    fn reset(&mut self) {}
}

impl Drop for System {
    fn drop(&mut self) {
        // SAFETY: nothing uses the session after this.
        unsafe { self.session.invalidate() };
    }
}
