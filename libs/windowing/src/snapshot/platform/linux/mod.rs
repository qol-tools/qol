mod fit_size;

use std::collections::HashMap;
use std::sync::OnceLock;

use qol_image_scale::BgraImage;
use qol_sync::{Mutex, MutexGuard};
use x11rb::connection::Connection;
use x11rb::protocol::composite::{ConnectionExt as _, Redirect};
use x11rb::protocol::render::{self, ConnectionExt as RenderExt, Pictformat};
use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat, SubwindowMode};
use x11rb::rust_connection::RustConnection;

use crate::snapshot::{Fit, SnapshotTarget};
use fit_size::{plan, Layout};

struct CaptureSession {
    conn: RustConnection,
    root: u32,
    root_depth: u8,
    formats: HashMap<u8, Pictformat>,
}

struct Source {
    depth: u8,
    width: u16,
    height: u16,
    origin_x: i16,
    origin_y: i16,
}

fn capture_session() -> &'static Mutex<Option<CaptureSession>> {
    static SESSION: OnceLock<Mutex<Option<CaptureSession>>> = OnceLock::new();
    SESSION.get_or_init(|| Mutex::new(connect_session()))
}

fn lock_session() -> MutexGuard<'static, Option<CaptureSession>> {
    capture_session().lock()
}

fn connect_session() -> Option<CaptureSession> {
    let (conn, screen_num) = x11rb::connect(None).ok()?;
    conn.composite_query_version(0, 4).ok()?.reply().ok()?;
    conn.render_query_version(0, 11).ok()?.reply().ok()?;
    let screen = &conn.setup().roots[screen_num];
    let (root, root_depth) = (screen.root, screen.root_depth);
    let pict_reply = conn.render_query_pict_formats().ok()?.reply().ok()?;
    let formats = build_format_map(&pict_reply, screen_num);
    Some(CaptureSession {
        conn,
        root,
        root_depth,
        formats,
    })
}

fn build_format_map(
    reply: &render::QueryPictFormatsReply,
    screen_num: usize,
) -> HashMap<u8, Pictformat> {
    let mut map = HashMap::new();
    if let Some(screen) = reply.screens.get(screen_num) {
        for depth_info in &screen.depths {
            if let Some(vis) = depth_info.visuals.first() {
                map.insert(depth_info.depth, vis.format);
            }
        }
    }
    for f in &reply.formats {
        if f.type_ == render::PictType::DIRECT {
            map.entry(f.depth).or_insert(f.id);
        }
    }
    map
}

pub(crate) fn capture_scaled(
    targets: &[(usize, SnapshotTarget)],
    max_width: usize,
    max_height: usize,
    fit: Fit,
) -> Vec<(usize, Option<BgraImage>)> {
    let mut guard = lock_session();
    if guard.is_none() {
        *guard = connect_session();
    }
    let Some(session) = guard.as_ref() else {
        return targets.iter().map(|&(idx, _)| (idx, None)).collect();
    };
    let results: Vec<_> = targets
        .iter()
        .map(|&(idx, target)| {
            let image = capture_target(session, target, max_width, max_height, fit);
            (idx, image)
        })
        .collect();
    if results.iter().all(|(_, r)| r.is_none()) && !targets.is_empty() {
        *guard = connect_session();
    }
    results
}

fn capture_target(
    session: &CaptureSession,
    target: SnapshotTarget,
    max_w: usize,
    max_h: usize,
    fit: Fit,
) -> Option<BgraImage> {
    match target {
        SnapshotTarget::Window(wid) => capture_window(session, wid, max_w, max_h, fit),
        SnapshotTarget::Area {
            x,
            y,
            width,
            height,
        } => capture_area(session, (x, y, width, height), max_w, max_h, fit),
    }
}

fn capture_window(
    session: &CaptureSession,
    wid: u32,
    max_w: usize,
    max_h: usize,
    fit: Fit,
) -> Option<BgraImage> {
    let conn = &session.conn;
    let geom = conn.get_geometry(wid).ok()?.reply().ok()?;
    let source = Source {
        depth: geom.depth,
        width: geom.width,
        height: geom.height,
        origin_x: 0,
        origin_y: 0,
    };
    let fmt = session.formats.get(&source.depth).copied()?;
    let layout = plan(
        fit,
        source.width as usize,
        source.height as usize,
        max_w,
        max_h,
    )?;
    let raw = render_window(session, wid, fmt, &source, &layout)?;
    Some(compose(&raw, source.depth, &layout))
}

fn capture_area(
    session: &CaptureSession,
    area: (i32, i32, u32, u32),
    max_w: usize,
    max_h: usize,
    fit: Fit,
) -> Option<BgraImage> {
    let (x, y, width, height) = area;
    let source = Source {
        depth: session.root_depth,
        width: u16::try_from(width).ok()?,
        height: u16::try_from(height).ok()?,
        origin_x: i16::try_from(x).ok()?,
        origin_y: i16::try_from(y).ok()?,
    };
    let fmt = session.formats.get(&source.depth).copied()?;
    let layout = plan(
        fit,
        source.width as usize,
        source.height as usize,
        max_w,
        max_h,
    )?;
    let aux = render::CreatePictureAux::new().subwindowmode(SubwindowMode::INCLUDE_INFERIORS);
    let raw = scale_via_render(session, session.root, fmt, &aux, &source, &layout)?;
    Some(compose(&raw, source.depth, &layout))
}

fn compose(raw: &[u8], depth: u8, layout: &Layout) -> BgraImage {
    let force_opaque = depth < 32;
    let scaled_w = layout.scaled_w as usize;
    let mut out = vec![0u8; layout.out_w * layout.out_h * 4];
    for y in 0..layout.out_h {
        for x in 0..layout.out_w {
            let s = ((layout.offset_y + y) * scaled_w + layout.offset_x + x) * 4;
            let d = (y * layout.out_w + x) * 4;
            if s + 4 <= raw.len() {
                out[d..d + 3].copy_from_slice(&raw[s..s + 3]);
                out[d + 3] = if force_opaque { 255 } else { raw[s + 3] };
            }
        }
    }
    BgraImage::from_premultiplied(out, layout.out_w, layout.out_h)
}

fn render_window(
    session: &CaptureSession,
    wid: u32,
    fmt: Pictformat,
    source: &Source,
    layout: &Layout,
) -> Option<Vec<u8>> {
    let conn = &session.conn;

    let redirect = conn
        .composite_redirect_window(wid, Redirect::AUTOMATIC)
        .ok()?;
    let src_pixmap = conn.generate_id().ok()?;
    let name = conn.composite_name_window_pixmap(wid, src_pixmap).ok()?;
    redirect.check().ok()?;
    if name.check().is_err() {
        let _ = conn.composite_unredirect_window(wid, Redirect::AUTOMATIC);
        return None;
    }

    let aux = render::CreatePictureAux::new();
    let result = scale_via_render(session, src_pixmap, fmt, &aux, source, layout);

    let _ = conn.free_pixmap(src_pixmap);
    let _ = conn.composite_unredirect_window(wid, Redirect::AUTOMATIC);
    result
}

fn scale_via_render(
    session: &CaptureSession,
    src_drawable: u32,
    fmt: Pictformat,
    src_aux: &render::CreatePictureAux,
    source: &Source,
    layout: &Layout,
) -> Option<Vec<u8>> {
    let conn = &session.conn;
    let (dst_w, dst_h) = (layout.scaled_w, layout.scaled_h);

    let dst_pixmap = conn.generate_id().ok()?;
    if conn
        .create_pixmap(source.depth, dst_pixmap, session.root, dst_w, dst_h)
        .ok()?
        .check()
        .is_err()
    {
        return None;
    }

    let src_pic = conn.generate_id().ok()?;
    let dst_pic = conn.generate_id().ok()?;
    let dst_aux = render::CreatePictureAux::new();

    let src_ok = conn
        .render_create_picture(src_pic, src_drawable, fmt, src_aux)
        .ok()
        .and_then(|c| c.check().ok());
    let dst_ok = conn
        .render_create_picture(dst_pic, dst_pixmap, fmt, &dst_aux)
        .ok()
        .and_then(|c| c.check().ok());

    if src_ok.is_none() || dst_ok.is_none() {
        let _ = conn.render_free_picture(src_pic);
        let _ = conn.render_free_picture(dst_pic);
        let _ = conn.free_pixmap(dst_pixmap);
        return None;
    }

    let sx = ((source.width as i64) << 16) / dst_w as i64;
    let sy = ((source.height as i64) << 16) / dst_h as i64;
    let transform = render::Transform {
        matrix11: sx as i32,
        matrix12: 0,
        matrix13: i32::from(source.origin_x) << 16,
        matrix21: 0,
        matrix22: sy as i32,
        matrix23: i32::from(source.origin_y) << 16,
        matrix31: 0,
        matrix32: 0,
        matrix33: 1 << 16,
    };
    let _ = conn.render_set_picture_transform(src_pic, transform);
    let _ = conn.render_set_picture_filter(src_pic, b"bilinear", &[]);

    let _ = conn.render_composite(
        render::PictOp::SRC,
        src_pic,
        0u32,
        dst_pic,
        0,
        0,
        0,
        0,
        0,
        0,
        dst_w,
        dst_h,
    );

    let image = conn
        .get_image(
            ImageFormat::Z_PIXMAP,
            dst_pixmap,
            0,
            0,
            dst_w,
            dst_h,
            u32::MAX,
        )
        .ok()
        .and_then(|c| c.reply().ok());

    let _ = conn.render_free_picture(src_pic);
    let _ = conn.render_free_picture(dst_pic);
    let _ = conn.free_pixmap(dst_pixmap);

    image.map(|img| img.data)
}
