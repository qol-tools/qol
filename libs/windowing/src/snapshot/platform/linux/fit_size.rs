use crate::snapshot::Fit;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Layout {
    pub scaled_w: u16,
    pub scaled_h: u16,
    pub out_w: usize,
    pub out_h: usize,
    pub offset_x: usize,
    pub offset_y: usize,
}

pub(super) fn plan(
    fit: Fit,
    src_w: usize,
    src_h: usize,
    max_w: usize,
    max_h: usize,
) -> Option<Layout> {
    if src_w == 0 || src_h == 0 || max_w == 0 || max_h == 0 {
        return None;
    }
    match fit {
        Fit::Cover => cover(src_w, src_h, max_w, max_h),
        Fit::Contain => contain(src_w, src_h, max_w, max_h),
    }
}

fn cover(src_w: usize, src_h: usize, max_w: usize, max_h: usize) -> Option<Layout> {
    let scale = (max_w as f64 / src_w as f64).max(max_h as f64 / src_h as f64);
    let scaled_w = ((src_w as f64 * scale).round() as usize).max(max_w);
    let scaled_h = ((src_h as f64 * scale).round() as usize).max(max_h);
    Some(Layout {
        scaled_w: u16::try_from(scaled_w).ok()?,
        scaled_h: u16::try_from(scaled_h).ok()?,
        out_w: max_w,
        out_h: max_h,
        offset_x: (scaled_w - max_w) / 2,
        offset_y: (scaled_h - max_h) / 2,
    })
}

fn contain(src_w: usize, src_h: usize, max_w: usize, max_h: usize) -> Option<Layout> {
    let scale = (max_w as f64 / src_w as f64).min(max_h as f64 / src_h as f64);
    let scaled_w = ((src_w as f64 * scale).round() as usize).clamp(1, max_w);
    let scaled_h = ((src_h as f64 * scale).round() as usize).clamp(1, max_h);
    Some(Layout {
        scaled_w: u16::try_from(scaled_w).ok()?,
        scaled_h: u16::try_from(scaled_h).ok()?,
        out_w: scaled_w,
        out_h: scaled_h,
        offset_x: 0,
        offset_y: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(scaled: (u16, u16), out: (usize, usize), offset: (usize, usize)) -> Option<Layout> {
        Some(Layout {
            scaled_w: scaled.0,
            scaled_h: scaled.1,
            out_w: out.0,
            out_h: out.1,
            offset_x: offset.0,
            offset_y: offset.1,
        })
    }

    #[test]
    fn plan_sizes_every_fit_case() {
        struct Case {
            name: &'static str,
            fit: Fit,
            src: (usize, usize),
            max: (usize, usize),
            want: Option<Layout>,
        }
        let cases = [
            Case {
                name: "cover same aspect needs no crop",
                fit: Fit::Cover,
                src: (1920, 1080),
                max: (320, 180),
                want: layout((320, 180), (320, 180), (0, 0)),
            },
            Case {
                name: "cover ultrawide crops the sides evenly",
                fit: Fit::Cover,
                src: (3840, 1080),
                max: (320, 180),
                want: layout((640, 180), (320, 180), (160, 0)),
            },
            Case {
                name: "cover portrait crops top and bottom evenly",
                fit: Fit::Cover,
                src: (1080, 1920),
                max: (320, 180),
                want: layout((320, 569), (320, 180), (0, 194)),
            },
            Case {
                name: "cover upscales a small source to fill the box",
                fit: Fit::Cover,
                src: (100, 100),
                max: (320, 180),
                want: layout((320, 320), (320, 180), (0, 70)),
            },
            Case {
                name: "cover rejects a scaled size beyond sixteen bits",
                fit: Fit::Cover,
                src: (1, 4000),
                max: (320, 180),
                want: None,
            },
            Case {
                name: "contain wide source letterboxes to the width",
                fit: Fit::Contain,
                src: (3840, 1080),
                max: (320, 180),
                want: layout((320, 90), (320, 90), (0, 0)),
            },
            Case {
                name: "contain tall source pillarboxes to the height",
                fit: Fit::Contain,
                src: (1080, 1920),
                max: (320, 180),
                want: layout((101, 180), (101, 180), (0, 0)),
            },
            Case {
                name: "contain same aspect fills the box",
                fit: Fit::Contain,
                src: (1920, 1080),
                max: (320, 180),
                want: layout((320, 180), (320, 180), (0, 0)),
            },
            Case {
                name: "contain never returns a zero side",
                fit: Fit::Contain,
                src: (4000, 1),
                max: (320, 180),
                want: layout((320, 1), (320, 1), (0, 0)),
            },
            Case {
                name: "zero source width is rejected",
                fit: Fit::Cover,
                src: (0, 1080),
                max: (320, 180),
                want: None,
            },
            Case {
                name: "zero source height is rejected",
                fit: Fit::Contain,
                src: (1920, 0),
                max: (320, 180),
                want: None,
            },
            Case {
                name: "zero box is rejected",
                fit: Fit::Cover,
                src: (1920, 1080),
                max: (0, 180),
                want: None,
            },
        ];
        for case in cases {
            let got = plan(case.fit, case.src.0, case.src.1, case.max.0, case.max.1);
            assert_eq!(got, case.want, "{}", case.name);
        }
    }

    #[test]
    fn contain_stays_inside_the_box() {
        let sources = [(1, 1), (7, 3), (1920, 1080), (3440, 1440), (1080, 2400)];
        let boxes = [(320, 180), (180, 320), (64, 64), (1, 1)];
        for (src_w, src_h) in sources {
            for (max_w, max_h) in boxes {
                let got = plan(Fit::Contain, src_w, src_h, max_w, max_h).unwrap();
                let label = format!("{src_w}x{src_h} in {max_w}x{max_h}");
                assert!((1..=max_w).contains(&got.out_w), "{label}");
                assert!((1..=max_h).contains(&got.out_h), "{label}");
            }
        }
    }
}
