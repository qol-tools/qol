use qol_gpui::history::UndoHistory;

use crate::capture::annotation::{distance_to_segment, Annotation, NormalizedPoint};

pub(super) const HANDLE_PX: f32 = 8.0;
pub(super) const SELECTION_PAD_PX: f32 = qol_gpui::theme::SPACE_TIGHT;
const HIT_SLOP_PX: f32 = 6.0;
const MIN_SCALE: f32 = 0.1;
const MAX_SCALE: f32 = 20.0;

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Drawing {
    history: UndoHistory<Vec<Annotation>>,
}

impl Drawing {
    pub(super) fn annotations(&self) -> &[Annotation] {
        self.history.applied().last().map_or(&[], Vec::as_slice)
    }

    pub(super) fn add(&mut self, annotation: Annotation) {
        let mut next = self.annotations().to_vec();
        next.push(annotation);
        self.history.record(next);
    }

    pub(super) fn replace(&mut self, index: usize, annotation: Annotation) -> bool {
        if self.annotations().get(index) == Some(&annotation) {
            return false;
        }
        let mut next = self.annotations().to_vec();
        let Some(slot) = next.get_mut(index) else {
            return false;
        };
        *slot = annotation;
        self.history.record(next);
        true
    }

    pub(super) fn remove(&mut self, index: usize) -> bool {
        if index >= self.annotations().len() {
            return false;
        }
        let mut next = self.annotations().to_vec();
        next.remove(index);
        self.history.record(next);
        true
    }

    pub(super) fn undo(&mut self) {
        self.history.undo();
    }

    pub(super) fn redo(&mut self) {
        self.history.redo();
    }

    pub(super) fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub(super) fn can_redo(&self) -> bool {
        self.history.can_redo()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Rect {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) w: f32,
    pub(super) h: f32,
}

impl Rect {
    fn around(points: impl IntoIterator<Item = (f32, f32)>, pad: f32) -> Option<Self> {
        let mut points = points.into_iter();
        let first = points.next()?;
        let (mut min, mut max) = (first, first);
        for (x, y) in points {
            min = (min.0.min(x), min.1.min(y));
            max = (max.0.max(x), max.1.max(y));
        }
        Some(Self {
            x: min.0 - pad,
            y: min.1 - pad,
            w: max.0 - min.0 + 2.0 * pad,
            h: max.1 - min.1 + 2.0 * pad,
        })
    }

    pub(super) fn padded(self, pad: f32) -> Self {
        Self {
            x: self.x - pad,
            y: self.y - pad,
            w: self.w + 2.0 * pad,
            h: self.h + 2.0 * pad,
        }
    }

    fn contains(self, point: (f32, f32)) -> bool {
        point.0 >= self.x
            && point.0 <= self.x + self.w
            && point.1 >= self.y
            && point.1 <= self.y + self.h
    }

    pub(super) fn corners(self) -> [(f32, f32); 4] {
        [
            (self.x, self.y),
            (self.x + self.w, self.y),
            (self.x + self.w, self.y + self.h),
            (self.x, self.y + self.h),
        ]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Transform {
    Move {
        dx: f32,
        dy: f32,
    },
    Scale {
        anchor: NormalizedPoint,
        factor: f32,
    },
}

impl Transform {
    fn point(self, point: NormalizedPoint) -> NormalizedPoint {
        match self {
            Self::Move { dx, dy } => NormalizedPoint {
                x: point.x + dx,
                y: point.y + dy,
            },
            Self::Scale { anchor, factor } => NormalizedPoint {
                x: anchor.x + (point.x - anchor.x) * factor,
                y: anchor.y + (point.y - anchor.y) * factor,
            },
        }
    }

    fn size(self, size: f32) -> f32 {
        match self {
            Self::Move { .. } => size,
            Self::Scale { factor, .. } => size * factor,
        }
    }
}

pub(super) fn transformed(annotation: &Annotation, transform: Transform) -> Annotation {
    let mut next = annotation.clone();
    match &mut next {
        Annotation::Pen(stroke) => {
            for point in &mut stroke.points {
                *point = transform.point(*point);
            }
            stroke.width = transform.size(stroke.width);
        }
        Annotation::Line(line) => {
            line.start = transform.point(line.start);
            line.end = transform.point(line.end);
            line.width = transform.size(line.width);
        }
        Annotation::Text(text) => {
            text.origin = transform.point(text.origin);
            text.size = transform.size(text.size);
        }
    }
    next
}

pub(super) fn size_of(annotation: &Annotation) -> f32 {
    match annotation {
        Annotation::Pen(stroke) => stroke.width,
        Annotation::Line(line) => line.width,
        Annotation::Text(text) => text.size,
    }
}

pub(super) fn resized(annotation: &Annotation, size: f32) -> Annotation {
    let mut next = annotation.clone();
    match &mut next {
        Annotation::Pen(stroke) => stroke.width = size,
        Annotation::Line(line) => line.width = size,
        Annotation::Text(text) => text.size = size,
    }
    next
}

pub(super) fn scale_factor(anchor: (f32, f32), corner: (f32, f32), pointer: (f32, f32)) -> f32 {
    let diagonal = (corner.0 - anchor.0, corner.1 - anchor.1);
    let length_squared = diagonal.0 * diagonal.0 + diagonal.1 * diagonal.1;
    if length_squared < 1.0 {
        return 1.0;
    }
    let reach = (pointer.0 - anchor.0) * diagonal.0 + (pointer.1 - anchor.1) * diagonal.1;
    (reach / length_squared).clamp(MIN_SCALE, MAX_SCALE)
}

fn pixel(point: NormalizedPoint, image: (f32, f32)) -> (f32, f32) {
    (point.x * image.0, point.y * image.1)
}

fn stroke_radius(width: f32, image: (f32, f32)) -> f32 {
    width * image.0.min(image.1) / 2.0
}

pub(super) fn bounds(annotation: &Annotation, image: (f32, f32), text_size: (f32, f32)) -> Rect {
    let fallback = Rect {
        x: 0.0,
        y: 0.0,
        w: 0.0,
        h: 0.0,
    };
    match annotation {
        Annotation::Pen(stroke) => Rect::around(
            stroke.points.iter().map(|point| pixel(*point, image)),
            stroke_radius(stroke.width, image),
        )
        .unwrap_or(fallback),
        Annotation::Line(line) => Rect::around(
            [pixel(line.start, image), pixel(line.end, image)],
            stroke_radius(line.width, image),
        )
        .unwrap_or(fallback),
        Annotation::Text(text) => {
            let (x, y) = pixel(text.origin, image);
            Rect {
                x,
                y,
                w: text_size.0,
                h: text_size.1,
            }
        }
    }
}

pub(super) fn hits(
    annotation: &Annotation,
    point: (f32, f32),
    image: (f32, f32),
    text_size: (f32, f32),
) -> bool {
    let near_path = |points: &[(f32, f32)], radius: f32| match points {
        [] => false,
        [only] => distance_to_segment(point, *only, *only) <= radius + HIT_SLOP_PX,
        _ => points
            .windows(2)
            .any(|pair| distance_to_segment(point, pair[0], pair[1]) <= radius + HIT_SLOP_PX),
    };
    match annotation {
        Annotation::Pen(stroke) => {
            let points: Vec<_> = stroke.points.iter().map(|p| pixel(*p, image)).collect();
            near_path(&points, stroke_radius(stroke.width, image))
        }
        Annotation::Line(line) => near_path(
            &[pixel(line.start, image), pixel(line.end, image)],
            stroke_radius(line.width, image),
        ),
        Annotation::Text(_) => bounds(annotation, image, text_size)
            .padded(SELECTION_PAD_PX)
            .contains(point),
    }
}

pub(super) fn handle_at(rect: Rect, point: (f32, f32)) -> Option<usize> {
    rect.padded(SELECTION_PAD_PX)
        .corners()
        .iter()
        .position(|corner| {
            (point.0 - corner.0).abs() <= HANDLE_PX && (point.1 - corner.1).abs() <= HANDLE_PX
        })
}

#[cfg(test)]
mod tests {
    use super::{
        bounds, handle_at, hits, resized, scale_factor, size_of, transformed, Drawing, Transform,
    };
    use crate::capture::annotation::{
        Annotation, LineAnnotation, NormalizedPoint, PenStroke, TextAnnotation,
    };

    const IMAGE: (f32, f32) = (200.0, 100.0);

    fn point(x: f32, y: f32) -> NormalizedPoint {
        NormalizedPoint { x, y }
    }

    fn line(start: NormalizedPoint, end: NormalizedPoint) -> Annotation {
        Annotation::Line(LineAnnotation {
            color: 0xff0000,
            width: 0.02,
            start,
            end,
        })
    }

    fn text(origin: NormalizedPoint) -> Annotation {
        Annotation::Text(TextAnnotation {
            color: 0xff0000,
            size: 0.2,
            origin,
            text: "hi".to_string(),
        })
    }

    #[test]
    fn edits_to_drawn_objects_undo_back_to_the_drawing_before_them() {
        let first = line(point(0.1, 0.1), point(0.5, 0.5));
        let second = text(point(0.6, 0.6));
        let moved = transformed(&first, Transform::Move { dx: 0.1, dy: 0.0 });
        let mut drawing = Drawing::default();
        drawing.add(first.clone());
        drawing.add(second.clone());
        assert!(drawing.replace(0, moved.clone()));
        assert!(!drawing.replace(0, moved.clone()));
        assert!(!drawing.replace(5, moved.clone()));
        assert!(drawing.remove(1));
        assert!(!drawing.remove(1));
        assert_eq!(drawing.annotations(), std::slice::from_ref(&moved));
        drawing.undo();
        assert_eq!(drawing.annotations(), &[moved, second.clone()]);
        drawing.undo();
        assert_eq!(drawing.annotations(), &[first.clone(), second]);
        drawing.undo();
        drawing.undo();
        assert!(drawing.annotations().is_empty());
        assert!(!drawing.can_undo());
        drawing.redo();
        assert_eq!(drawing.annotations(), &[first]);
        assert!(drawing.can_redo());
    }

    #[test]
    fn a_click_picks_strokes_near_their_path_and_text_inside_its_box() {
        let diagonal = line(point(0.0, 0.0), point(1.0, 1.0));
        let label = text(point(0.5, 0.5));
        let cases = [
            (&diagonal, (100.0, 50.0), true),
            (&diagonal, (104.0, 52.0), true),
            (&diagonal, (100.0, 90.0), false),
            (&label, (110.0, 55.0), true),
            (&label, (98.0, 48.0), true),
            (&label, (150.0, 55.0), false),
        ];
        for (annotation, at, expected) in cases {
            assert_eq!(
                hits(annotation, at, IMAGE, (30.0, 20.0)),
                expected,
                "{annotation:?} at {at:?}"
            );
        }
    }

    #[test]
    fn scaling_keeps_the_anchor_and_grows_widths_and_text() {
        let anchor = point(0.25, 0.5);
        let scale = Transform::Scale {
            anchor,
            factor: 2.0,
        };
        let grown = transformed(&line(anchor, point(0.5, 0.75)), scale);
        assert_eq!(
            grown,
            Annotation::Line(LineAnnotation {
                color: 0xff0000,
                width: 0.04,
                start: anchor,
                end: point(0.75, 1.0),
            })
        );
        let Annotation::Text(grown_text) = transformed(&text(point(0.5, 0.5)), scale) else {
            panic!("text stays text");
        };
        assert_eq!(grown_text.origin, point(0.75, 0.5));
        assert!((grown_text.size - 0.4).abs() < 1e-6);
    }

    #[test]
    fn resizing_sets_the_width_or_text_size_and_keeps_the_rest() {
        let start = point(0.1, 0.2);
        for annotation in [line(start, point(0.5, 0.6)), text(start)] {
            let grown = resized(&annotation, 0.07);
            assert_eq!(size_of(&grown), 0.07);
            assert_ne!(grown, annotation);
            assert_eq!(resized(&grown, size_of(&annotation)), annotation);
        }
    }

    #[test]
    fn moving_shifts_every_point_and_keeps_the_width() {
        let stroke = Annotation::Pen(PenStroke {
            color: 0x00ff00,
            width: 0.03,
            points: vec![point(0.1, 0.2), point(0.3, 0.4)],
        });
        let moved = transformed(&stroke, Transform::Move { dx: 0.1, dy: -0.1 });
        let Annotation::Pen(moved) = moved else {
            panic!("pen stays pen");
        };
        assert!((moved.width - 0.03).abs() < 1e-6);
        let expected = [point(0.2, 0.1), point(0.4, 0.3)];
        for (got, want) in moved.points.iter().zip(expected) {
            assert!((got.x - want.x).abs() < 1e-6 && (got.y - want.y).abs() < 1e-6);
        }
    }

    #[test]
    fn the_scale_follows_the_pointer_along_the_diagonal() {
        let cases = [
            ((10.0, 10.0), 1.0),
            ((20.0, 20.0), 2.0),
            ((5.0, 5.0), 0.5),
            ((-10.0, -10.0), 0.1),
            ((20.0, 0.0), 1.0),
        ];
        for (pointer, expected) in cases {
            let factor = scale_factor((0.0, 0.0), (10.0, 10.0), pointer);
            assert!((factor - expected).abs() < 1e-6, "{pointer:?}: {factor}");
        }
        assert_eq!(scale_factor((5.0, 5.0), (5.2, 5.2), (50.0, 50.0)), 1.0);
    }

    #[test]
    fn handles_sit_on_the_padded_corners_of_the_selection() {
        let rect = bounds(
            &line(point(0.25, 0.25), point(0.75, 0.75)),
            IMAGE,
            (0.0, 0.0),
        );
        let padded = rect.padded(super::SELECTION_PAD_PX);
        let [top_left, top_right, bottom_right, bottom_left] = padded.corners();
        assert_eq!(handle_at(rect, top_left), Some(0));
        assert_eq!(handle_at(rect, top_right), Some(1));
        assert_eq!(handle_at(rect, bottom_right), Some(2));
        assert_eq!(
            handle_at(rect, (bottom_left.0 + 3.0, bottom_left.1 - 3.0)),
            Some(3)
        );
        assert_eq!(handle_at(rect, (100.0, 50.0)), None);
    }
}
