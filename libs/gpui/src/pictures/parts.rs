use super::svg::{circle, dot, line, n, path, rect, wash, FILL, SOFT};

pub(super) fn boxed(x: f64, y: f64, w: f64, h: f64, r: f64) -> String {
    wash(x, y, w, h, r, 0.2) + &rect(x, y, w, h, r, "")
}

pub(super) fn arrow(x1: f64, y1: f64, x2: f64, y2: f64) -> String {
    line(x1, y1, x2, y2, "") + &arrow_head(x1, y1, x2, y2)
}

pub(super) fn arrow_both(x1: f64, y1: f64, x2: f64, y2: f64) -> String {
    arrow(x1, y1, x2, y2) + &arrow_head(x2, y2, x1, y1)
}

fn arrow_head(x1: f64, y1: f64, x2: f64, y2: f64) -> String {
    let length = (x2 - x1).hypot(y2 - y1);
    let (ux, uy) = ((x2 - x1) / length, (y2 - y1) / length);
    let (bx, by) = (x2 - ux * 5.0, y2 - uy * 5.0);
    path(
        &format!(
            "M{} {} L{} {} L{} {}",
            n(bx - uy * 5.0),
            n(by + ux * 5.0),
            n(x2),
            n(y2),
            n(bx + uy * 5.0),
            n(by - ux * 5.0)
        ),
        "",
    )
}

pub(super) fn plus(cx: f64, cy: f64) -> String {
    minus(cx, cy) + &line(cx, cy - 6.0, cx, cy + 6.0, " stroke-width=\"2.2\"")
}

pub(super) fn minus(cx: f64, cy: f64) -> String {
    line(cx - 6.0, cy, cx + 6.0, cy, " stroke-width=\"2.2\"")
}

pub(super) fn cross(cx: f64, cy: f64, r: f64) -> String {
    let bold = " stroke-width=\"2.2\"";
    line(cx - r, cy - r, cx + r, cy + r, bold) + &line(cx + r, cy - r, cx - r, cy + r, bold)
}

pub(super) fn tick(cx: f64, cy: f64) -> String {
    path(
        &format!(
            "M{} {} L{} {} L{} {}",
            n(cx - 7.0),
            n(cy),
            n(cx - 2.0),
            n(cy + 5.0),
            n(cx + 7.0),
            n(cy - 5.0)
        ),
        " stroke-width=\"2.2\"",
    )
}

pub(super) fn turn(cx: f64, cy: f64, r: f64) -> String {
    let (x, y) = (cx + r * 0.866, cy - r * 0.5);
    let arc = format!(
        "M{} {} A{} {} 0 1 0 {} {}",
        n(x),
        n(y),
        n(r),
        n(r),
        n(cx + r),
        n(cy + r * 0.1)
    );
    let head = format!("M{} {} V{} H{}", n(x), n(y - 6.0), n(y), n(x - 6.0));
    path(&arc, "") + &path(&head, "")
}

pub(super) fn power(cx: f64, cy: f64, r: f64) -> String {
    let arc = format!(
        "M{} {} A{} {} 0 1 0 {} {}",
        n(cx - r * 0.6),
        n(cy - r * 0.8),
        n(r),
        n(r),
        n(cx + r * 0.6),
        n(cy - r * 0.8)
    );
    path(&arc, "") + &line(cx, cy - r * 1.25, cx, cy - r * 0.1, "")
}

pub(super) fn glass(cx: f64, cy: f64, r: f64) -> String {
    let near = r * 0.72;
    let far = near + r * 0.8;
    circle(cx, cy, r, "")
        + &line(
            cx + near,
            cy + near,
            cx + far,
            cy + far,
            " stroke-width=\"2.6\"",
        )
}

pub(super) fn waves(x: f64, cy: f64) -> String {
    let near = format!(
        "M{} {} Q{} {} {} {}",
        n(x),
        n(cy - 7.0),
        n(x + 5.0),
        n(cy),
        n(x),
        n(cy + 7.0)
    );
    let far = format!(
        "M{} {} Q{} {} {} {}",
        n(x + 6.0),
        n(cy - 12.0),
        n(x + 14.0),
        n(cy),
        n(x + 6.0),
        n(cy + 12.0)
    );
    path(&near, "") + &path(&far, SOFT)
}

pub(super) fn bulb(cx: f64) -> String {
    let glass = format!(
        "M{} 39 C{} 34 {} 32 {} 24 A12 12 0 0 1 {} 24 C{} 32 {} 34 {} 39 Z",
        n(cx - 5.0),
        n(cx - 5.0),
        n(cx - 12.0),
        n(cx - 12.0),
        n(cx + 12.0),
        n(cx + 12.0),
        n(cx + 5.0),
        n(cx + 5.0)
    );
    path(&glass, " fill=\"currentColor\" fill-opacity=\".2\"")
        + &line(cx - 5.0, 43.5, cx + 5.0, 43.5, "")
        + &line(cx - 3.0, 48.0, cx + 3.0, 48.0, "")
}

pub(super) fn bulb_rays(cx: f64) -> String {
    [
        [0.0, 4.0, 0.0, 7.5],
        [-15.0, 9.0, -12.5, 11.5],
        [15.0, 9.0, 12.5, 11.5],
        [-21.0, 24.0, -17.0, 24.0],
        [21.0, 24.0, 17.0, 24.0],
    ]
    .into_iter()
    .map(|[x1, y1, x2, y2]| line(cx + x1, y1, cx + x2, y2, ""))
    .collect()
}

pub(super) fn sun(cx: f64, cy: f64) -> String {
    let mut out = circle(cx, cy, 5.0, " fill=\"currentColor\" fill-opacity=\".2\"");
    for (x, y) in [
        (1.0, 0.0),
        (0.707, 0.707),
        (0.0, 1.0),
        (-0.707, 0.707),
        (-1.0, 0.0),
        (-0.707, -0.707),
        (0.0, -1.0),
        (0.707, -0.707),
    ] {
        let from = [cx + x * 8.5, cy + y * 8.5].map(super::svg::rounded);
        let to = [cx + x * 11.5, cy + y * 11.5].map(super::svg::rounded);
        out.push_str(&line(from[0], from[1], to[0], to[1], ""));
    }
    out
}

pub(super) fn camera(cx: f64, cy: f64) -> String {
    let top = cy - 8.0;
    let hump = format!(
        "M{} {} L{} {} H{} L{} {}",
        n(cx - 6.0),
        n(top),
        n(cx - 4.0),
        n(top - 4.0),
        n(cx + 4.0),
        n(cx + 6.0),
        n(top)
    );
    boxed(cx - 14.0, top, 28.0, 18.0, 3.0) + &path(&hump, "") + &circle(cx, cy + 1.0, 5.0, "")
}

pub(super) fn cone(x: f64) -> String {
    path(
        &format!(
            "M{} 24 H{} L{} 14 V46 L{} 36 H{} Z",
            n(x),
            n(x + 8.0),
            n(x + 20.0),
            n(x + 8.0),
            n(x)
        ),
        " fill=\"currentColor\" fill-opacity=\".2\"",
    )
}

pub(super) fn clock(cx: f64, cy: f64, r: f64) -> String {
    let hands = format!(
        "M{} {} V{} L{} {}",
        n(cx),
        n(cy - r * 0.6),
        n(cy),
        n(cx + r * 0.45),
        n(cy + r * 0.3)
    );
    circle(cx, cy, r, "") + &path(&hands, "")
}

pub(super) fn pointer(x: f64, y: f64, k: f64, more: &str) -> String {
    let at = |dx: f64, dy: f64| format!("{} {}", n(x + dx * k), n(y + dy * k));
    path(
        &format!(
            "M{} L{} L{} L{} L{} L{} L{} Z",
            at(0.0, 0.0),
            at(0.0, 14.0),
            at(3.5, 11.0),
            at(6.0, 16.5),
            at(8.6, 15.4),
            at(6.2, 10.0),
            at(10.5, 10.0)
        ),
        more,
    )
}

pub(super) fn mouse_body(x: f64) -> String {
    let split = format!("M{} 23 H{} M{} 5 V23", n(x), n(x + 30.0), n(x + 15.0));
    boxed(x, 5.0, 30.0, 50.0, 15.0) + &path(&split, "") + &rect(x + 13.0, 10.0, 4.0, 8.0, 2.0, FILL)
}

pub(super) fn cog(cx: f64, cy: f64) -> String {
    let mut out = circle(cx, cy, 6.5, " fill=\"currentColor\" fill-opacity=\".2\"");
    out.push_str(&circle(cx, cy, 2.2, ""));
    for (x, y) in [
        (0.924, 0.383),
        (0.383, 0.924),
        (-0.383, 0.924),
        (-0.924, 0.383),
        (-0.924, -0.383),
        (-0.383, -0.924),
        (0.383, -0.924),
        (0.924, -0.383),
    ] {
        let from = [cx + x * 6.5, cy + y * 6.5].map(super::svg::rounded);
        let to = [cx + x * 10.0, cy + y * 10.0].map(super::svg::rounded);
        out.push_str(&line(
            from[0],
            from[1],
            to[0],
            to[1],
            " stroke-width=\"2.6\"",
        ));
    }
    out
}

pub(super) fn text_row(y: f64, end: f64) -> String {
    dot(18.0, y, 2.0) + &line(26.0, y, end, y, SOFT)
}
