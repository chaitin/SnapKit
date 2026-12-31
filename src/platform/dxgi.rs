//! Windows 单屏截图：只复用设备，每次请求独占复制会话和映射资源。
use super::Display;
use image::RgbaImage;
use windows::{
    Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Direct3D11::{
                D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
                D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
                D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11Texture2D,
            },
            Dxgi::{
                Common::{
                    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_FORMAT_B8G8R8A8_UNORM,
                    DXGI_MODE_ROTATION_IDENTITY,
                },
                CreateDXGIFactory1, DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTPUT_DESC1, IDXGIAdapter,
                IDXGIFactory1, IDXGIOutput6,
            },
        },
    },
    core::Interface,
};

pub(crate) struct DesktopDevice {
    factory: IDXGIFactory1,
    output: IDXGIOutput6,
    device: ID3D11Device,
}

fn matches_display(desc: &DXGI_OUTPUT_DESC1, display: &Display) -> bool {
    let rect = desc.DesktopCoordinates;
    desc.AttachedToDesktop.as_bool()
        && desc.Monitor.0 as u32 == display.key
        && desc.Rotation == DXGI_MODE_ROTATION_IDENTITY
        && desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709
        && (rect.left, rect.top) == display.origin
        && rect.right.checked_sub(rect.left) == Some(display.size.0 as i32)
        && rect.bottom.checked_sub(rect.top) == Some(display.size.1 as i32)
}

// 只按设备状态刷新缓存。取帧超时不代表设备失效。
fn refresh<T>(
    slot: &mut Option<T>,
    valid: impl FnOnce(&T) -> bool,
    create: impl FnOnce() -> Option<T>,
) -> Option<&mut T> {
    if !slot.as_ref().is_some_and(valid) {
        *slot = None;
        *slot = create();
    }
    slot.as_mut()
}

pub(crate) fn capture(slot: &mut Option<DesktopDevice>, display: &Display) -> Option<RgbaImage> {
    super::check_size(display.size).ok()?;
    refresh(
        slot,
        |device| device.is_current(display),
        || DesktopDevice::new(display),
    )?
    .capture(display)
}

impl DesktopDevice {
    pub(crate) fn new(display: &Display) -> Option<Self> {
        // SAFETY: 使用 DXGI 枚举的同一适配器和输出，预热期间不调用 DuplicateOutput。
        unsafe {
            let factory = CreateDXGIFactory1::<IDXGIFactory1>().ok()?;
            for i in 0.. {
                let adapter = factory.EnumAdapters1(i).ok()?;
                for j in 0.. {
                    let Ok(output) = adapter.EnumOutputs(j) else {
                        break;
                    };
                    let Ok(output) = output.cast::<IDXGIOutput6>() else {
                        continue;
                    };
                    if !output
                        .GetDesc1()
                        .is_ok_and(|desc| matches_display(&desc, display))
                    {
                        continue;
                    }
                    let adapter: IDXGIAdapter = adapter.cast().ok()?;
                    let mut device = None;
                    D3D11CreateDevice(
                        &adapter,
                        D3D_DRIVER_TYPE_UNKNOWN,
                        HMODULE::default(),
                        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                        None,
                        D3D11_SDK_VERSION,
                        Some(&mut device),
                        None,
                        None,
                    )
                    .ok()?;
                    return Some(Self {
                        factory,
                        output,
                        device: device?,
                    });
                }
            }
        }
        None
    }

    fn is_current(&self, display: &Display) -> bool {
        // SAFETY: 持有设备及输出的有效 COM 引用，仅查询当前状态。
        unsafe {
            self.factory.IsCurrent().as_bool()
                && self.device.GetDeviceRemovedReason().is_ok()
                && self
                    .output
                    .GetDesc1()
                    .is_ok_and(|desc| matches_display(&desc, display))
        }
    }

    fn capture(&mut self, display: &Display) -> Option<RgbaImage> {
        let (width, height) = display.size;
        // SAFETY: 立即上下文由本次请求独占；仅映射同一设备创建的 CPU 可读纹理。
        unsafe {
            let duplication = self.output.DuplicateOutput(&self.device).ok()?;
            // 首次成功可能只是鼠标通知，纹理尺寸正确但内容全黑。所有通知共用一个截止时间。
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(50);
            let resource = loop {
                let remaining = deadline.checked_duration_since(std::time::Instant::now())?;
                let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
                let mut resource = None;
                duplication
                    .AcquireNextFrame(remaining.as_millis() as u32, &mut info, &mut resource)
                    .ok()?;
                if has_desktop_frame(&info) {
                    break resource;
                }
                duplication.ReleaseFrame().ok()?;
            };
            let copy = (|| {
                let source = resource?.cast::<ID3D11Texture2D>().ok()?;
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                source.GetDesc(&mut desc);
                if (desc.Width, desc.Height) != display.size
                    || desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM
                {
                    return None;
                }
                desc.Usage = D3D11_USAGE_STAGING;
                desc.BindFlags = 0;
                desc.MiscFlags = 0;
                desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                let mut staging = None;
                self.device
                    .CreateTexture2D(&desc, None, Some(&mut staging))
                    .ok()?;
                let staging = staging?;
                let context = self.device.GetImmediateContext().ok()?;
                context.CopyResource(&staging, &source);
                Some((context, staging))
            })();
            duplication.ReleaseFrame().ok()?;
            let (context, staging) = copy?;
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))
                .ok()?;
            let image = read_pixels(&map, width, height);
            context.Unmap(&staging, 0);
            image
        }
    }
}

fn has_desktop_frame(info: &DXGI_OUTDUPL_FRAME_INFO) -> bool {
    info.LastPresentTime != 0 && info.AccumulatedFrames != 0
}

// SAFETY: 调用方保证映射持续有效，具有 height 行，行跨度由 Map 返回。
unsafe fn read_pixels(
    map: &D3D11_MAPPED_SUBRESOURCE,
    width: u32,
    height: u32,
) -> Option<RgbaImage> {
    let row = width as usize * 4;
    let stride = map.RowPitch as usize;
    if map.pData.is_null()
        || stride < row
        || stride.checked_mul(height as usize)? > isize::MAX as usize
    {
        return None;
    }
    let mut pixels = Vec::with_capacity(row * height as usize);
    for y in 0..height as usize {
        // 不读取行尾未初始化的对齐填充。
        pixels.extend_from_slice(unsafe {
            std::slice::from_raw_parts(map.pData.cast::<u8>().add(y * stride), row)
        });
    }
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    RgbaImage::from_raw(width, height, pixels)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_device_is_replaced_and_failed_creation_can_retry() {
        let mut slot = Some(1);
        assert_eq!(refresh(&mut slot, |_| false, || Some(2)).copied(), Some(2));
        assert!(refresh(&mut slot, |_| false, || None).is_none());
        assert_eq!(slot, None);
        assert_eq!(
            refresh(&mut slot, |_| unreachable!(), || Some(3)).copied(),
            Some(3)
        );
        assert_eq!(
            refresh(&mut slot, |_| true, || unreachable!()).copied(),
            Some(3)
        );
    }

    #[test]
    fn first_pointer_update_is_not_a_desktop_frame() {
        let mut info = DXGI_OUTDUPL_FRAME_INFO {
            LastMouseUpdateTime: 1,
            ..Default::default()
        };
        assert!(!has_desktop_frame(&info));
        info.LastPresentTime = 2;
        info.AccumulatedFrames = 1;
        assert!(has_desktop_frame(&info));
    }

    #[test]
    fn stale_rotated_and_hdr_outputs_are_ineligible() {
        let display = Display {
            key: 1,
            origin: (0, 0),
            size: (1920, 1080),
            scale: 1.0,
        };
        let mut desc = DXGI_OUTPUT_DESC1::default();
        desc.Monitor.0 = std::ptr::dangling_mut();
        desc.DesktopCoordinates.right = 1920;
        desc.DesktopCoordinates.bottom = 1080;
        desc.Rotation = DXGI_MODE_ROTATION_IDENTITY;
        desc.AttachedToDesktop = true.into();
        desc.ColorSpace = DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709;
        assert!(matches_display(&desc, &display));
        desc.DesktopCoordinates.left = 1;
        assert!(!matches_display(&desc, &display));
        desc.DesktopCoordinates.left = 0;
        desc.Rotation = windows::Win32::Graphics::Dxgi::Common::DXGI_MODE_ROTATION_ROTATE90;
        assert!(!matches_display(&desc, &display));
        desc.Rotation = DXGI_MODE_ROTATION_IDENTITY;
        desc.ColorSpace =
            windows::Win32::Graphics::Dxgi::Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
        assert!(!matches_display(&desc, &display));
    }
    #[test]
    fn padded_bgra_rows_are_opaque_and_in_order() {
        let mut bytes = [3u8, 2, 1, 0, 99, 99, 99, 99, 6, 5, 4, 128];
        let mut map = D3D11_MAPPED_SUBRESOURCE {
            pData: bytes.as_mut_ptr().cast(),
            RowPitch: 8,
            DepthPitch: 0,
        };
        let image = unsafe { read_pixels(&map, 1, 2) }.unwrap();
        assert_eq!(image.into_raw(), [1, 2, 3, 255, 4, 5, 6, 255]);
        map.RowPitch = 3;
        assert!(unsafe { read_pixels(&map, 1, 2) }.is_none());
    }
}
