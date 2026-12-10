use std::ffi::c_void;
use std::path::Path;
use std::ptr::null_mut;

use qol_platform::native::com::{Apartment, ComApartment};
use qol_platform::native::wide::wide_nul;
use windows::core::HSTRING;
use windows::Win32::Foundation::SIZE;
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_ICONONLY,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDIBits, GetObjectW,
    SelectObject, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
};
use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows_sys::Win32::UI::Shell::{
    SHDefExtractIconW, SHGetFileInfoW, SHFILEINFOW, SHGFI_FLAGS, SHGFI_ICON, SHGFI_ICONLOCATION,
    SHGFI_LARGEICON,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, DrawIconEx, DI_NORMAL, HICON};

use qol_image_scale::BgraImage;

use super::AppIconPlatform;

pub(super) struct Platform;

impl AppIconPlatform for Platform {
    fn icon_for_bundle_id(&self, _bundle_id: &str, _size: usize) -> Option<BgraImage> {
        None
    }

    fn icon_png_for_path(&self, path: &Path, size: usize) -> Option<Vec<u8>> {
        let _com = ComApartment::enter(Apartment::SingleThreaded);
        let icon = shell_icon(path, size)?;
        let image = render_icon(icon, size);
        unsafe { DestroyIcon(icon) };
        encode_png(&image?)
    }

    fn icon_png_for_bundle_id(&self, bundle_id: &str, size: usize) -> Option<Vec<u8>> {
        if bundle_id.is_empty() {
            return None;
        }
        let _com = ComApartment::enter(Apartment::SingleThreaded);
        encode_png(&apps_folder_icon(bundle_id, size)?)
    }

    fn icon_for_pid(&self, pid: i32, size: usize) -> Option<BgraImage> {
        let path = qol_process::process_image_path(u32::try_from(pid).ok()?).ok()?;
        let wide = wide_nul(&path);
        let icon = extract_icon(&wide, 0, size)?;
        let image = render_icon(icon, size);
        unsafe { DestroyIcon(icon) };
        image
    }

    fn app_display_name(&self, app_id: &str) -> Option<String> {
        (!app_id.is_empty()).then(|| app_id.to_string())
    }

    fn parent_pid(&self, pid: i32) -> Option<i32> {
        let pid = u32::try_from(pid).ok()?;
        let parent = qol_process::processes()
            .ok()?
            .into_iter()
            .find(|entry| entry.pid == pid)?
            .parent;
        i32::try_from(parent).ok()
    }
}

fn extract_icon(path: &[u16], index: i32, size: usize) -> Option<HICON> {
    let mut icon: HICON = null_mut();
    let result =
        unsafe { SHDefExtractIconW(path.as_ptr(), index, 0, &mut icon, null_mut(), size as u32) };
    (result >= 0 && !icon.is_null()).then_some(icon)
}

fn apps_folder_icon(app_user_model_id: &str, size: usize) -> Option<BgraImage> {
    let side = i32::try_from(size).ok()?;
    let parsing_name = HSTRING::from(format!(r"shell:AppsFolder\{app_user_model_id}"));
    let factory: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(&parsing_name, None) }.ok()?;
    let bitmap = unsafe { factory.GetImage(SIZE { cx: side, cy: side }, SIIGBF_ICONONLY) }.ok()?;
    let image = bitmap_pixels(bitmap.0);
    unsafe { DeleteObject(bitmap.0) };
    image
}

fn bitmap_pixels(bitmap: HBITMAP) -> Option<BgraImage> {
    let mut header: BITMAP = unsafe { std::mem::zeroed() };
    let read = unsafe {
        GetObjectW(
            bitmap,
            std::mem::size_of::<BITMAP>() as i32,
            (&mut header as *mut BITMAP).cast(),
        )
    };
    let width = header.bmWidth;
    let height = header.bmHeight.checked_abs()?;
    if read == 0 || width <= 0 || height == 0 {
        return None;
    }
    let mut info = top_down_info(width, height);
    let mut bgra = vec![0u8; usize::try_from(width).ok()? * usize::try_from(height).ok()? * 4];
    let dc = unsafe { CreateCompatibleDC(null_mut()) };
    if dc.is_null() {
        return None;
    }
    let lines = unsafe {
        GetDIBits(
            dc,
            bitmap,
            0,
            height as u32,
            bgra.as_mut_ptr().cast(),
            &mut info,
            DIB_RGB_COLORS,
        )
    };
    unsafe { DeleteDC(dc) };
    (lines == height).then(|| icon_image(bgra, width as usize, height as usize))
}

fn shell_icon(path: &Path, size: usize) -> Option<HICON> {
    let wide = wide_nul(path);
    let located = file_info(&wide, SHGFI_ICONLOCATION).and_then(|info| {
        let location = expanded(&nul_terminated(&info.szDisplayName))?;
        (location.len() > 1).then(|| extract_icon(&location, info.iIcon, size))?
    });
    located.or_else(|| {
        file_info(&wide, SHGFI_ICON | SHGFI_LARGEICON)
            .map(|info| info.hIcon)
            .filter(|icon| !icon.is_null())
    })
}

fn expanded(location: &[u16]) -> Option<Vec<u16>> {
    if !location.contains(&u16::from(b'%')) {
        return Some(location.to_vec());
    }
    let needed = unsafe { ExpandEnvironmentStringsW(location.as_ptr(), null_mut(), 0) };
    if needed == 0 {
        return None;
    }
    let mut buffer = vec![0u16; needed as usize];
    let written =
        unsafe { ExpandEnvironmentStringsW(location.as_ptr(), buffer.as_mut_ptr(), needed) };
    (written != 0 && written <= needed).then(|| nul_terminated(&buffer))
}

fn file_info(path: &[u16], flags: SHGFI_FLAGS) -> Option<SHFILEINFOW> {
    let mut info: SHFILEINFOW = unsafe { std::mem::zeroed() };
    let found = unsafe {
        SHGetFileInfoW(
            path.as_ptr(),
            0,
            &mut info,
            std::mem::size_of::<SHFILEINFOW>() as u32,
            flags,
        )
    };
    (found != 0).then_some(info)
}

fn nul_terminated(wide: &[u16]) -> Vec<u16> {
    let end = wide
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(wide.len());
    wide[..end].iter().copied().chain(Some(0)).collect()
}

fn encode_png(image: &BgraImage) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(
        &mut bytes,
        u32::try_from(image.width).ok()?,
        u32::try_from(image.height).ok()?,
    );
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(&image.to_rgba()).ok()?;
    writer.finish().ok()?;
    Some(bytes)
}

fn render_icon(icon: HICON, size: usize) -> Option<BgraImage> {
    let side = i32::try_from(size).ok()?;
    let info = top_down_info(side, side);
    let dc = unsafe { CreateCompatibleDC(null_mut()) };
    if dc.is_null() {
        return None;
    }
    let mut bits: *mut c_void = null_mut();
    let bitmap = unsafe { CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0) };
    if bitmap.is_null() || bits.is_null() {
        unsafe { DeleteDC(dc) };
        return None;
    }
    let previous = unsafe { SelectObject(dc, bitmap) };
    let drawn = unsafe { DrawIconEx(dc, 0, 0, icon, side, side, 0, null_mut(), DI_NORMAL) } != 0;
    let length = size * size * 4;
    let bgra = unsafe { std::slice::from_raw_parts(bits as *const u8, length) }.to_vec();
    unsafe {
        SelectObject(dc, previous);
        DeleteObject(bitmap);
        DeleteDC(dc);
    }
    drawn.then(|| icon_image(bgra, size, size))
}

fn top_down_info(width: i32, height: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [unsafe { std::mem::zeroed() }],
    }
}

fn icon_image(mut premultiplied: Vec<u8>, width: usize, height: usize) -> BgraImage {
    let has_alpha = premultiplied
        .as_chunks::<4>()
        .0
        .iter()
        .any(|pixel| pixel[3] != 0);
    if !has_alpha {
        for pixel in premultiplied.as_chunks_mut::<4>().0 {
            pixel[3] = u8::MAX;
        }
    }
    BgraImage::from_premultiplied(premultiplied, width, height)
}

#[cfg(test)]
mod tests {
    use super::{encode_png, icon_image, nul_terminated, BgraImage};

    #[test]
    fn icon_locations_keep_one_terminating_nul() {
        let cases = [("shell32.dll\0junk", "shell32.dll\0"), ("", "\0")];
        for (raw, expected) in cases {
            let wide: Vec<u16> = raw.encode_utf16().collect();
            let want: Vec<u16> = expected.encode_utf16().collect();
            assert_eq!(nul_terminated(&wide), want, "{raw:?}");
        }
    }

    #[test]
    fn png_bytes_carry_the_signature_and_size() {
        let image = BgraImage {
            data: vec![255; 2 * 3 * 4],
            width: 2,
            height: 3,
        };
        let png = encode_png(&image).expect("encodes");
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&png[16..24], &[0, 0, 0, 2, 0, 0, 0, 3]);
    }

    #[test]
    fn drawn_icons_become_straight_bgra() {
        let cases = [
            (
                "unpremultiplies and keeps transparent pixels",
                vec![32, 16, 8, 128, 4, 5, 6, 0],
                vec![64, 32, 16, 128, 4, 5, 6, 0],
            ),
            (
                "keeps opaque pixels",
                vec![1, 2, 3, 255, 0, 0, 0, 0],
                vec![1, 2, 3, 255, 0, 0, 0, 0],
            ),
            (
                "an icon without alpha is opaque",
                vec![1, 2, 3, 0, 4, 5, 6, 0],
                vec![1, 2, 3, 255, 4, 5, 6, 255],
            ),
        ];
        for (name, drawn, straight) in cases {
            assert_eq!(icon_image(drawn, 2, 1).data, straight, "{name}");
        }
    }

    #[test]
    fn png_pixels_are_rgba() {
        let image = BgraImage {
            data: vec![10, 20, 30, 255],
            width: 1,
            height: 1,
        };
        let png = encode_png(&image).expect("encodes");
        let mut reader = png::Decoder::new(png.as_slice())
            .read_info()
            .expect("reads header");
        let mut pixels = vec![0; reader.output_buffer_size()];
        reader.next_frame(&mut pixels).expect("decodes");
        assert_eq!(pixels, vec![30, 20, 10, 255]);
    }
}
