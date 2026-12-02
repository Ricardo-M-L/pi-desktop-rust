//! Own Camera2 resources on the capture thread. Callbacks carry an integer generation,
//! so a late disconnect can never dereference a closed scanner or affect its replacement.
use acamera_metadata_tag as Tag;
use anyhow::{Context, Result, bail, ensure};
use ndk::media::image_reader::{ImageFormat, ImageReader};
use ndk_sys::*;
use std::{
    ffi::{CStr, CString, c_void},
    mem::MaybeUninit,
    ptr::null_mut,
    slice,
};

#[link(name = "camera2ndk")]
unsafe extern "C" {}

fn check(status: camera_status_t) -> Result<()> {
    ensure!(status.0 == 0, "Camera2 error {}", status.0);
    Ok(())
}
struct Metadata(*mut ACameraMetadata);
impl Drop for Metadata {
    fn drop(&mut self) {
        unsafe { ACameraMetadata_free(self.0) }
    }
}
impl Metadata {
    fn entry(&self, tag: Tag) -> Option<ACameraMetadata_const_entry> {
        let mut entry = MaybeUninit::uninit();
        unsafe {
            check(ACameraMetadata_getConstEntry(
                self.0,
                tag.0,
                entry.as_mut_ptr(),
            ))
            .ok()?;
            Some(entry.assume_init())
        }
    }
    fn ints(&self, tag: Tag) -> &[i32] {
        let Some(entry) = self.entry(tag) else {
            return &[];
        };
        if entry.type_ != 1 || entry.count == 0 {
            return &[];
        }
        unsafe { slice::from_raw_parts(entry.data.i32_, entry.count as usize) }
    }
    fn byte(&self, tag: Tag) -> Option<u8> {
        let entry = self.entry(tag)?;
        (entry.type_ == 0 && entry.count > 0).then(|| unsafe { *entry.data.u8_ })
    }
}
struct Profile {
    id: CString,
    front: bool,
    orientation: i32,
    width: i32,
    height: i32,
    fps: Option<[i32; 2]>,
}
struct Manager(*mut ACameraManager);
impl Drop for Manager {
    fn drop(&mut self) {
        unsafe { ACameraManager_delete(self.0) }
    }
}
struct Ids(*mut ACameraIdList);
impl Drop for Ids {
    fn drop(&mut self) {
        unsafe { ACameraManager_deleteCameraIdList(self.0) }
    }
}
impl Manager {
    fn profile(&self) -> Result<Profile> {
        let mut ids = null_mut();
        unsafe {
            check(ACameraManager_getCameraIdList(self.0, &mut ids))?;
        }
        let ids = Ids(ids);
        let list = unsafe { &*ids.0 };
        let mut best = None;
        for index in 0..list.numCameras {
            let id = unsafe { *list.cameraIds.add(index as usize) };
            let mut meta = null_mut();
            if unsafe { ACameraManager_getCameraCharacteristics(self.0, id, &mut meta) }.0 != 0 {
                continue;
            }
            let meta = Metadata(meta);
            let sizes = meta.ints(Tag::ACAMERA_SCALER_AVAILABLE_STREAM_CONFIGURATIONS);
            let Some(size) = sizes
                .chunks_exact(4)
                .filter(|s| {
                    s[0] == 35
                        && s[3] == 0
                        && s[1] > 0
                        && s[2] > 0
                        && s[1] <= 4096
                        && s[2] <= 4096
                        && s[1] * s[2] <= 2_100_000
                })
                .min_by_key(|s| (s[1] - 640).abs() + (s[2] - 480).abs())
            else {
                continue;
            };
            let fps = meta
                .ints(Tag::ACAMERA_CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES)
                .chunks_exact(2)
                .filter(|s| s[0] > 0 && s[1] >= 15)
                .min_by_key(|s| ((s[1] - 15).abs(), (s[0] - 15).abs()))
                .map(|s| [s[0], s[1]]);
            let facing = meta.byte(Tag::ACAMERA_LENS_FACING);
            let profile = Profile {
                id: unsafe { CStr::from_ptr(id) }.to_owned(),
                front: facing == Some(0),
                orientation: meta
                    .ints(Tag::ACAMERA_SENSOR_ORIENTATION)
                    .first()
                    .copied()
                    .unwrap_or(0),
                width: size[1],
                height: size[2],
                fps,
            };
            if facing == Some(1) {
                return Ok(profile);
            }
            if best.is_none() {
                best = Some(profile)
            }
        }
        best.context("No camera offers a compatible preview")
    }
}

unsafe extern "C" fn disconnected(id: *mut c_void, _: *mut ACameraDevice) {
    super::android::camera_failed(id as usize);
}
unsafe extern "C" fn failure(id: *mut c_void, device: *mut ACameraDevice, _: i32) {
    unsafe { disconnected(id, device) }
}
unsafe extern "C" fn state(_: *mut c_void, _: *mut ACameraCaptureSession) {}

pub(super) struct Camera {
    pub reader: ImageReader,
    pub orientation: i32,
    pub front: bool,
    device: *mut ACameraDevice,
    session: *mut ACameraCaptureSession,
    request: *mut ACaptureRequest,
    target: *mut ACameraOutputTarget,
    outputs: *mut ACaptureSessionOutputContainer,
    output: *mut ACaptureSessionOutput,
    _manager: Manager,
}
impl Camera {
    pub fn open(id: usize) -> Result<Self> {
        let raw = unsafe { ACameraManager_create() };
        if raw.is_null() {
            bail!("Camera service unavailable")
        }
        let manager = Manager(raw);
        let profile = manager.profile()?;
        let reader = ImageReader::new(profile.width, profile.height, ImageFormat::YUV_420_888, 3)?;
        let window = reader.window()?;
        let win = window.ptr().as_ptr();
        let mut camera = Self {
            reader,
            orientation: profile.orientation,
            front: profile.front,
            device: null_mut(),
            session: null_mut(),
            request: null_mut(),
            target: null_mut(),
            outputs: null_mut(),
            output: null_mut(),
            _manager: manager,
        };
        let mut device_cb = ACameraDevice_StateCallbacks {
            context: id as *mut c_void,
            onDisconnected: Some(disconnected),
            onError: Some(failure),
        };
        let session_cb = ACameraCaptureSession_stateCallbacks {
            context: null_mut(),
            onClosed: Some(state),
            onReady: Some(state),
            onActive: Some(state),
        };
        unsafe {
            check(ACameraManager_openCamera(
                raw,
                profile.id.as_ptr(),
                &mut device_cb,
                &mut camera.device,
            ))?;
            check(ACameraDevice_createCaptureRequest(
                camera.device,
                ACameraDevice_request_template::TEMPLATE_PREVIEW,
                &mut camera.request,
            ))?;
            if let Some(fps) = profile.fps {
                ACaptureRequest_setEntry_i32(
                    camera.request,
                    Tag::ACAMERA_CONTROL_AE_TARGET_FPS_RANGE.0,
                    2,
                    fps.as_ptr(),
                );
            }
            check(ACameraOutputTarget_create(win, &mut camera.target))?;
            check(ACaptureRequest_addTarget(camera.request, camera.target))?;
            check(ACaptureSessionOutputContainer_create(&mut camera.outputs))?;
            check(ACaptureSessionOutput_create(win, &mut camera.output))?;
            check(ACaptureSessionOutputContainer_add(
                camera.outputs,
                camera.output,
            ))?;
            check(ACameraDevice_createCaptureSession(
                camera.device,
                camera.outputs,
                &session_cb,
                &mut camera.session,
            ))?;
            check(ACameraCaptureSession_setRepeatingRequest(
                camera.session,
                null_mut(),
                1,
                &mut camera.request,
                null_mut(),
            ))?;
        }
        Ok(camera)
    }
}
impl Drop for Camera {
    fn drop(&mut self) {
        unsafe {
            if !self.session.is_null() {
                ACameraCaptureSession_close(self.session);
            }
            if !self.device.is_null() {
                ACameraDevice_close(self.device);
            }
            if !self.request.is_null() {
                ACaptureRequest_free(self.request);
            }
            if !self.target.is_null() {
                ACameraOutputTarget_free(self.target);
            }
            if !self.outputs.is_null() {
                ACaptureSessionOutputContainer_free(self.outputs);
            }
            if !self.output.is_null() {
                ACaptureSessionOutput_free(self.output);
            }
        }
    }
}
