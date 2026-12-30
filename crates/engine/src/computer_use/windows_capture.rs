//! A window's pixels from Windows Graphics Capture, for the windows
//! `PrintWindow` draws black: some draw straight to the GPU and never into a
//! device context. Like `PrintWindow` it sees a covered window, and it takes
//! nothing from the user.

use std::time::{Duration, Instant};

use anyhow::{Context, ensure};
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::core::{Interface, factory};

use super::Rgba;

/// How long the first frame may take.
const FRAME_WAIT: Duration = Duration::from_millis(1_500);

/// Nothing but black: what a window that draws around `PrintWindow` leaves.
pub(super) fn blank(pixels: &Rgba) -> bool {
    // Every 16th pixel, on rows that shift, finds any real content.
    pixels
        .data
        .chunks_exact(4)
        .step_by(16)
        .all(|p| p[0] == 0 && p[1] == 0 && p[2] == 0)
}

fn device() -> anyhow::Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut last = None;
    for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let (mut device, mut context) = (None, None);
        // SAFETY: out pointers to locals.
        match unsafe {
            D3D11CreateDevice(
                None,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        } {
            Ok(()) => {
                return Ok((
                    device.context("no Direct3D device")?,
                    context.context("no Direct3D context")?,
                ));
            }
            Err(error) => last = Some(error),
        }
    }
    Err(last.map_or_else(|| anyhow::anyhow!("no Direct3D device"), Into::into))
}

/// `window` as the compositor holds it: its visible frame, without shadows.
pub(super) fn capture(window: *mut core::ffi::c_void) -> anyhow::Result<Rgba> {
    let (device, context) = device()?;
    // SAFETY: WinRT and Direct3D calls on objects this function owns; the
    // mapped rows are read inside the map and within the texture's size.
    unsafe {
        let item: GraphicsCaptureItem =
            factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?
                .CreateForWindow(HWND(window))
                .context("Windows cannot capture this window")?;
        let direct: IDirect3DDevice =
            CreateDirect3D11DeviceFromDXGIDevice(&device.cast::<IDXGIDevice>()?)?.cast()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &direct,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            1,
            item.Size()?,
        )?;
        let session = pool.CreateCaptureSession(&item)?;
        let _ = session.SetIsCursorCaptureEnabled(false);
        // Windows 11 leaves out the yellow border when asked.
        let _ = session.SetIsBorderRequired(false);
        session.StartCapture()?;
        let started = Instant::now();
        let frame = loop {
            if let Ok(frame) = pool.TryGetNextFrame() {
                break Ok(frame);
            }
            if started.elapsed() > FRAME_WAIT {
                break Err(anyhow::anyhow!("no frame of the window arrived"));
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let pixels = frame.and_then(|frame| {
            let size = frame.ContentSize()?;
            let texture: ID3D11Texture2D = frame
                .Surface()?
                .cast::<IDirect3DDxgiInterfaceAccess>()?
                .GetInterface()?;
            let mut description = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut description);
            let width = (size.Width.max(0) as u32).min(description.Width);
            let height = (size.Height.max(0) as u32).min(description.Height);
            ensure!(width > 0 && height > 0, "the window has no size");
            description.Usage = D3D11_USAGE_STAGING;
            description.BindFlags = 0;
            description.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            description.MiscFlags = 0;
            let mut copy = None;
            device.CreateTexture2D(&description, None, Some(&mut copy))?;
            let copy = copy.context("no staging texture")?;
            context.CopyResource(&copy, &texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let mut data = Vec::with_capacity(width as usize * height as usize * 4);
            for y in 0..height as usize {
                let row = std::slice::from_raw_parts(
                    (mapped.pData as *const u8).add(y * mapped.RowPitch as usize),
                    width as usize * 4,
                );
                for p in row.chunks_exact(4) {
                    data.extend_from_slice(&[p[2], p[1], p[0], 255]);
                }
            }
            context.Unmap(&copy, 0);
            Rgba::new(width, height, data)
        });
        let _ = session.Close();
        let _ = pool.Close();
        pixels
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_that_was_not_drawn_is_blank() {
        let image = |fill: [u8; 4]| Rgba::new(64, 64, fill.repeat(64 * 64)).unwrap();
        assert!(blank(&image([0, 0, 0, 0])));
        assert!(blank(&image([0, 0, 0, 255])));
        // A dark theme is not black.
        assert!(!blank(&image([30, 30, 30, 255])));
    }
}
