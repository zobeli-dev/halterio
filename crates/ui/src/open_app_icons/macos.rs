//! Installed app icons on macOS, as PNG bytes, from NSWorkspace.
use core_foundation::base::TCFType;
use core_foundation::string::CFString;
use objc::rc::autoreleasepool;
use objc::runtime::Object;
use objc::{class, msg_send, sel, sel_impl};

pub(crate) fn icon_for_bundle(bundle: &str) -> Option<Vec<u8>> {
    autoreleasepool(|| unsafe {
        let workspace: *mut Object = msg_send![class!(NSWorkspace), sharedWorkspace];
        let bundle = CFString::new(bundle);
        let url: *mut Object = msg_send![workspace, URLForApplicationWithBundleIdentifier: bundle.as_concrete_TypeRef()];
        if url.is_null() {
            return None;
        }
        let path: *mut Object = msg_send![url, path];
        let icon: *mut Object = msg_send![workspace, iconForFile: path];
        nsimage_png(icon)
    })
}

/// The icon of the app bundle (or any file) at `path`, as PNG bytes.
pub(crate) fn icon_for_path(path: &str) -> Option<Vec<u8>> {
    autoreleasepool(|| unsafe {
        let workspace: *mut Object = msg_send![class!(NSWorkspace), sharedWorkspace];
        let path = CFString::new(path);
        let icon: *mut Object = msg_send![workspace, iconForFile: path.as_concrete_TypeRef()];
        nsimage_png(icon)
    })
}

unsafe fn nsimage_png(image: *mut Object) -> Option<Vec<u8>> {
    if image.is_null() {
        return None;
    }
    let tiff: *mut Object = unsafe { msg_send![image, TIFFRepresentation] };
    if tiff.is_null() {
        return None;
    }
    let rep: *mut Object = unsafe { msg_send![class!(NSBitmapImageRep), imageRepWithData: tiff] };
    if rep.is_null() {
        return None;
    }
    let properties: *mut Object = unsafe { msg_send![class!(NSDictionary), dictionary] };
    let data: *mut Object =
        unsafe { msg_send![rep, representationUsingType: 4usize properties: properties] };
    unsafe { nsdata_bytes(data) }
}

unsafe fn nsdata_bytes(data: *mut Object) -> Option<Vec<u8>> {
    if data.is_null() {
        return None;
    }
    let len: usize = unsafe { msg_send![data, length] };
    let bytes: *const u8 = unsafe { msg_send![data, bytes] };
    if bytes.is_null() || len == 0 {
        return None;
    }
    Some(unsafe { std::slice::from_raw_parts(bytes, len) }.to_vec())
}
