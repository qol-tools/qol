use super::*;
use qol_gpui::hint_bar::{fit_hints, BarItem, HintDescriptor};
use qol_gpui::kit::{action_row_width, row_circle_state, ActionCircleGround, ActionCircleSize};
use qol_gpui::surface::PanelDragArea;
use qol_gpui::text::TextStyled;
use qol_gpui::text_edit::{visible_char_count, CaretStyle, TextFieldElement};
use qol_gpui::theme::TextStyle;
use qol_gpui::theme::{
    ACTION_CIRCLE_SIZE, HEIGHT_HINT_BAR, HEIGHT_INLINE, SPACE_GUTTER, SPACE_PAD,
};
use std::cell::RefCell;
use std::rc::Rc;

impl EditorView {
    fn render_tool_control(&self, cx: &mut Context<Self>) -> Div {
        let kit = qol_gpui::kit::kit();
        let mut group = kit.segmented_group();
        for (index, tool) in EditorTool::ALL.into_iter().enumerate() {
            group = group.child(
                kit.segment(tool.label(), tool == self.tool)
                    .id(("shot-editor-tool", index))
                    .cursor(CursorStyle::PointingHand)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        this.set_tool(tool, cx)
                    })),
            );
        }
        group
    }

    fn render_width_control(&self, cx: &mut Context<Self>) -> Div {
        let kit = qol_gpui::kit::kit();
        let mut group = kit.segmented_group();
        for (index, width) in PenWidth::ALL.into_iter().enumerate() {
            group = group.child(
                kit.segment(width.label(), width == self.pen_width)
                    .id(("shot-editor-width", index))
                    .cursor(CursorStyle::PointingHand)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        this.set_pen_width(width, cx)
                    })),
            );
        }
        group
    }

    fn render_active_text(
        &self,
        display: (f32, f32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let active = self.active_text.as_ref()?;
        let kit = qol_gpui::kit::kit();
        let font_px = (active.size * display.0.min(display.1)).max(1.0);
        let mut font_face = font(qol_theme::font_ui());
        font_face.weight = FontWeight(f32::from(qol_theme::text::WEIGHT_REGULAR));
        let advance =
            qol_gpui::text::shaped_width(window, "0", font_face.clone(), font_px).max(1.0);
        let left = active.origin.x * display.0;
        let top = active.origin.y * display.1;
        let available = (display.0 - left).max(1.0);
        let visible = visible_char_count(available, advance);
        let field = TextFieldElement::new(&active.field, visible, advance)
            .with_marks()
            .measure(|shown| {
                qol_gpui::text::shaped_width(window, shown, font_face.clone(), font_px)
            })
            .selection(
                rgba(qol_theme::translucent(
                    kit.palette.accent,
                    qol_theme::Alpha::Wash,
                ))
                .into(),
                Some(rgb(active.color).into()),
            )
            .caret(CaretStyle {
                color: rgb(kit.palette.accent).into(),
                width: 2.0,
                height: font_px * qol_theme::text::LINE_TEXT,
                top: 0.0,
                radius: 1.0,
            })
            .render();
        Some(
            div()
                .id("shot-editor-active-text")
                .absolute()
                .left(px(left))
                .top(px(top))
                .text_scaled(TextStyle::Value, font_px / TextStyle::Value.spec().size)
                .text_color(rgb(active.color))
                .rounded(px(qol_theme::RADIUS_TIGHT))
                .bg(rgba(kit.washes.fill_hover.packed()))
                .on_mouse_down(MouseButton::Left, cx.listener(Self::place_text_cursor))
                .child(field),
        )
    }

    fn render_canvas(
        &self,
        display: (f32, f32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut annotations = self.history.applied().to_vec();
        if let Some(active) = self.active_annotation() {
            annotations.push(active);
        }
        let active_text = self.render_active_text(display, window, cx);
        let image_bounds = self.image_bounds.clone();
        let text_cache = self.text_cache.clone();
        let cursor = match self.tool {
            EditorTool::Pen => CursorStyle::Crosshair,
            EditorTool::Text => CursorStyle::IBeam,
        };
        let mut canvas_view = div()
            .id("shot-editor-canvas")
            .relative()
            .flex_none()
            .w(px(display.0))
            .h(px(display.1))
            .overflow_hidden()
            .border_1()
            .border_color(rgb(qol_gpui::kit::kit().palette.border_subtle))
            .cursor(cursor)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::begin_canvas_press))
            .on_mouse_move(cx.listener(Self::extend_stroke))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::finish_stroke))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::finish_stroke))
            .child(
                img(self.document.image.clone())
                    .size_full()
                    .object_fit(ObjectFit::Fill),
            )
            .child(
                canvas(
                    move |bounds, window, _| {
                        image_bounds.set(Some(bounds));
                        CanvasPaint {
                            items: display_items(&text_cache, &annotations, bounds, window),
                        }
                    },
                    |_, paint, window, cx| {
                        for item in paint.items {
                            match item {
                                CanvasItem::Path(path, color) => {
                                    window.paint_path(path, rgb(color));
                                }
                                CanvasItem::Text(line, origin, line_height) => {
                                    let _ = line.paint(origin, line_height, window, cx);
                                }
                            }
                        }
                    },
                )
                .absolute()
                .inset_0(),
            );
        if let Some(overlay) = active_text {
            canvas_view = canvas_view.child(overlay);
        }
        canvas_view
    }

    fn render_control(
        &self,
        index: usize,
        control: EditorControl,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let kit = qol_gpui::kit::kit();
        let enabled = self.control_enabled(control);
        let state = row_circle_state(enabled, index == self.selected);
        let color_bounds = self.color_bounds.clone();
        let mut circle = kit
            .action_circle(ActionCircleSize::Full, state, ActionCircleGround::Pane)
            .id(("shot-editor-control", index))
            .relative();
        if enabled {
            circle = circle
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.activate_control(control, window, cx)
                }));
        }
        if control == EditorControl::Color {
            circle = circle
                .child(
                    div()
                        .size(px(SPACE_GUTTER))
                        .rounded_full()
                        .border_1()
                        .border_color(rgb(kit.palette.text_primary))
                        .bg(rgb(self.pen_color)),
                )
                .child(
                    canvas(
                        move |bounds, _, _| color_bounds.set(Some(bounds)),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                );
        } else if let Some(icon) = control.icon() {
            circle = circle.child(kit.action_icon(icon, state));
        }
        circle
    }

    fn render_label(&self) -> AnyElement {
        let kit = qol_gpui::kit::kit();
        if let Some(error) = self.output_error.clone() {
            return div()
                .text_color(rgb(kit.palette.danger))
                .child(error)
                .into_any_element();
        }
        if let Some(output) = self.output_pending {
            return qol_gpui::Busy::new(
                "shot-editor-pending",
                output.pending_message(),
                rgb(kit.grounds.pane.soft),
            )
            .into_any_element();
        }
        let label = self
            .controls
            .get(self.selected)
            .map(|control| control.label())
            .unwrap_or_default();
        div()
            .text_color(rgb(kit.grounds.pane.soft))
            .child(label)
            .into_any_element()
    }

    fn render_hint_bar(&self, window_width: f32) -> Div {
        let kit = qol_gpui::kit::kit();
        let mut items = Vec::new();
        let mut spacer = false;
        for row in EDITOR_KEY_ROWS {
            let Some(hint) = row.hint else {
                continue;
            };
            if hint.pinned && !spacer {
                items.push(BarItem::Spacer);
                spacer = true;
            }
            items.push(BarItem::Hint(if hint.pinned {
                HintDescriptor::pinned(hint.key, hint.label)
            } else {
                HintDescriptor::new(hint.key, hint.label, hint.priority)
            }));
        }
        let mut bar = kit.hint_bar();
        for item in fit_hints(window_width, &items) {
            bar = match item {
                BarItem::Hint(hint) => bar.child(kit.hint(hint.key, hint.label)),
                BarItem::FixedWidth(_) => bar,
                BarItem::Spacer => bar.child(div().flex_1()),
            };
        }
        bar
    }
}

impl Render for EditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let kit = qol_gpui::kit::kit();
        let viewport = window.viewport_size();
        let viewport = (
            viewport.width.to_f64() as f32,
            viewport.height.to_f64() as f32,
        );
        let area = image_area(viewport);
        let display = qol_gpui::picture::fit::fit_within(
            (self.document.width as f32, self.document.height as f32),
            area,
            true,
        );
        kit.window()
            .id("shot-editor")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key))
            .on_modifiers_changed(cx.listener(Self::on_modifiers_changed))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _window, cx| this.commit_active_text(cx)),
            )
            .flex()
            .flex_col()
            .child(
                kit.heading("edit screenshot", None)
                    .panel_drag_area()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(qol_theme::SPACE_INSET))
                            .child(self.render_tool_control(cx))
                            .child(self.render_width_control(cx)),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .h(px(SPACE_PAD + area.1))
                    .flex()
                    .items_center()
                    .justify_center()
                    .px(px(SPACE_PAD))
                    .pt(px(SPACE_PAD))
                    .child(self.render_canvas(display, window, cx)),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .justify_center()
                    .pt(px(SPACE_PAD))
                    .child(
                        kit.action_row().children(
                            self.controls
                                .iter()
                                .copied()
                                .enumerate()
                                .map(|(index, control)| self.render_control(index, control, cx)),
                        ),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .h(px(HEIGHT_INLINE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text(TextStyle::Detail)
                    .child(self.render_label()),
            )
            .child(self.render_hint_bar(viewport.0))
    }
}

fn chrome_width() -> f32 {
    action_row_width(CONTROL_COUNT, ActionCircleSize::Full) + 2.0 * SPACE_PAD
}

fn chrome_height() -> f32 {
    qol_gpui::kit::HEADER_HEIGHT
        + SPACE_PAD
        + SPACE_PAD
        + ACTION_CIRCLE_SIZE
        + HEIGHT_INLINE
        + HEIGHT_HINT_BAR
}

pub(super) fn editor_layout(width: u32, height: u32, monitor: (f32, f32)) -> EditorLayout {
    let max_width = (monitor.0 - 2.0 * qol_gpui::placement::CORNER_MARGIN - 2.0 * SPACE_PAD)
        .clamp(1.0, MAX_IMAGE_WIDTH);
    let max_height = (monitor.1 - 2.0 * qol_gpui::placement::CORNER_MARGIN - chrome_height())
        .clamp(1.0, MAX_IMAGE_HEIGHT);
    let image = qol_gpui::picture::fit::fit_within(
        (width as f32, height as f32),
        (max_width, max_height),
        false,
    );
    EditorLayout {
        image,
        window: (
            (image.0 + 2.0 * SPACE_PAD).max(chrome_width()),
            image.1 + chrome_height(),
        ),
    }
}

pub(super) fn editor_min_size(layout: EditorLayout) -> (f32, f32) {
    (
        chrome_width().min(layout.window.0),
        (chrome_height() + MIN_IMAGE_HEIGHT).min(layout.window.1),
    )
}

fn image_area(viewport: (f32, f32)) -> (f32, f32) {
    (
        (viewport.0 - 2.0 * SPACE_PAD).max(1.0),
        (viewport.1 - chrome_height()).max(1.0),
    )
}

pub(super) fn normalized_pointer(
    bounds: Bounds<Pixels>,
    position: Point<Pixels>,
    clamp: bool,
) -> Option<NormalizedPoint> {
    let normalized = qol_gpui::canvas::to_normalized(bounds, position)?;
    let local_x = position.x - bounds.origin.x;
    let local_y = position.y - bounds.origin.y;
    let outside_bounds = local_x < px(0.0)
        || local_x > bounds.size.width
        || local_y < px(0.0)
        || local_y > bounds.size.height;
    if !clamp && outside_bounds {
        return None;
    }
    Some(NormalizedPoint {
        x: normalized.x.clamp(0.0, 1.0),
        y: normalized.y.clamp(0.0, 1.0),
    })
}

enum CanvasItem {
    Path(gpui::Path<Pixels>, u32),
    Text(gpui::ShapedLine, Point<Pixels>, Pixels),
}

struct CanvasPaint {
    items: Vec<CanvasItem>,
}

fn display_items(
    cache: &Rc<RefCell<TextCache>>,
    annotations: &[Annotation],
    bounds: Bounds<Pixels>,
    window: &mut Window,
) -> Vec<CanvasItem> {
    let width = bounds.size.width.to_f64() as f32;
    let height = bounds.size.height.to_f64() as f32;
    let min_dim = width.min(height);
    let text_annotations: Vec<TextAnnotation> = annotations
        .iter()
        .filter_map(|annotation| match annotation {
            Annotation::Text(text) => Some(text.clone()),
            Annotation::Pen(_) | Annotation::Line(_) => None,
        })
        .collect();
    let mut texts = display_texts(cache, &text_annotations, bounds, window).into_iter();
    annotations
        .iter()
        .filter_map(|annotation| match annotation {
            Annotation::Pen(stroke) => {
                let first = *stroke.points.first()?;
                let mut builder = PathBuilder::stroke(px(stroke.width * min_dim));
                let start =
                    qol_gpui::canvas::from_normalized(bounds, gpui::point(first.x, first.y));
                builder.move_to(start);
                if stroke.points.len() == 1 {
                    builder.line_to(start + gpui::point(px(0.1), px(0.1)));
                }
                for normalized in stroke.points.iter().copied().skip(1) {
                    let target = gpui::point(normalized.x, normalized.y);
                    builder.line_to(qol_gpui::canvas::from_normalized(bounds, target));
                }
                builder
                    .build()
                    .ok()
                    .map(|path| CanvasItem::Path(path, stroke.color))
            }
            Annotation::Line(line) => {
                let mut builder = PathBuilder::stroke(px(line.width * min_dim));
                let start = qol_gpui::canvas::from_normalized(
                    bounds,
                    gpui::point(line.start.x, line.start.y),
                );
                let end =
                    qol_gpui::canvas::from_normalized(bounds, gpui::point(line.end.x, line.end.y));
                builder.move_to(start);
                builder.line_to(end);
                builder
                    .build()
                    .ok()
                    .map(|path| CanvasItem::Path(path, line.color))
            }
            Annotation::Text(_) => texts
                .next()
                .map(|(line, origin, line_height)| CanvasItem::Text(line, origin, line_height)),
        })
        .collect()
}

fn display_texts(
    cache: &Rc<RefCell<TextCache>>,
    annotations: &[TextAnnotation],
    bounds: Bounds<Pixels>,
    window: &mut Window,
) -> Vec<(gpui::ShapedLine, Point<Pixels>, Pixels)> {
    let width = bounds.size.width.to_f64() as f32;
    let height = bounds.size.height.to_f64() as f32;
    let scale = window.scale_factor();
    let mut cache = cache.borrow_mut();
    if cache.width != width
        || cache.height != height
        || cache.scale != scale
        || cache.annotations.as_slice() != annotations
    {
        let min_dim = width.min(height);
        let mut face = font(qol_theme::font_ui());
        face.weight = FontWeight(f32::from(qol_theme::text::WEIGHT_REGULAR));
        cache.lines = annotations
            .iter()
            .map(|text| {
                let font_px = (text.size * min_dim).max(1.0);
                let line = window.text_system().shape_line(
                    SharedString::from(text.text.clone()),
                    px(font_px),
                    &[TextRun {
                        len: text.text.len(),
                        font: face.clone(),
                        color: Hsla::from(rgb(text.color)),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    }],
                    None,
                );
                (line, text.origin, px(font_px * qol_theme::text::LINE_TEXT))
            })
            .collect();
        cache.annotations = annotations.to_vec();
        cache.width = width;
        cache.height = height;
        cache.scale = scale;
    }
    cache
        .lines
        .iter()
        .map(|(line, origin, line_height)| {
            let origin = qol_gpui::canvas::from_normalized(bounds, gpui::point(origin.x, origin.y));
            (line.clone(), origin, *line_height)
        })
        .collect()
}

pub(super) fn closest_caret_index(widths: &[f32], x: f32) -> usize {
    let mut best_index = 0;
    let mut best_distance = f32::INFINITY;
    for (index, width) in widths.iter().copied().enumerate() {
        let distance = (width - x).abs();
        if distance < best_distance {
            best_distance = distance;
            best_index = index;
        }
    }
    best_index
}

pub(super) fn caret_index_in_windowed(
    windowed: &str,
    x: f32,
    mut measure: impl FnMut(&str) -> f32,
) -> usize {
    let mut widths = vec![0.0];
    let mut prefix = String::new();
    for ch in windowed.chars() {
        prefix.push(ch);
        widths.push(measure(&prefix));
    }
    closest_caret_index(&widths, x)
}

#[cfg(test)]
mod tests {
    use super::{
        caret_index_in_windowed, closest_caret_index, editor_layout, editor_min_size, image_area,
        normalized_pointer,
    };
    use crate::capture::annotation::NormalizedPoint;
    use gpui::{point, px, size, Bounds};
    use qol_gpui::picture::fit::fit_within;

    #[test]
    fn editor_layout_preserves_aspect_and_stays_inside_monitor() {
        let cases = [
            (1920, 1080, (1920.0, 1080.0)),
            (1080, 1920, (1920.0, 1080.0)),
            (320, 200, (1280.0, 720.0)),
            (7680, 2160, (2560.0, 1440.0)),
        ];
        for (width, height, monitor) in cases {
            let layout = editor_layout(width, height, monitor);
            assert!(
                (layout.image.0 / layout.image.1 - width as f32 / height as f32).abs() < 0.01,
                "{width}x{height}"
            );
            assert!(layout.window.0 <= monitor.0, "{width}x{height}");
            assert!(layout.window.1 <= monitor.1, "{width}x{height}");
        }
    }

    #[test]
    fn image_fit_does_not_upscale_small_screenshots() {
        assert_eq!(editor_layout(80, 60, (1920.0, 1080.0)).image, (80.0, 60.0));
    }

    #[test]
    fn opening_size_shows_the_designed_image_size() {
        let cases = [
            (1920, 1080, (1920.0, 1080.0)),
            (1080, 1920, (1920.0, 1080.0)),
            (80, 60, (1920.0, 1080.0)),
            (7680, 2160, (2560.0, 1440.0)),
        ];
        for (width, height, monitor) in cases {
            let layout = editor_layout(width, height, monitor);
            let display = fit_within(
                (width as f32, height as f32),
                image_area(layout.window),
                true,
            );
            assert!(
                (display.0 - layout.image.0).abs() < 0.01
                    && (display.1 - layout.image.1).abs() < 0.01,
                "{width}x{height}: {display:?} vs {:?}",
                layout.image
            );
        }
    }

    #[test]
    fn display_scales_with_the_window_and_keeps_aspect() {
        let cases = [
            ((1920, 1080), (1920.0, 1080.0)),
            ((1920, 1080), (600.0, 1200.0)),
            ((80, 60), (1600.0, 900.0)),
            ((1080, 1920), (2000.0, 600.0)),
        ];
        for ((width, height), viewport) in cases {
            let area = image_area(viewport);
            let display = fit_within((width as f32, height as f32), area, true);
            assert!(display.0 <= area.0 + 0.01 && display.1 <= area.1 + 0.01);
            assert!(
                (display.0 - area.0).abs() < 0.01 || (display.1 - area.1).abs() < 0.01,
                "{width}x{height} in {viewport:?} leaves both axes short: {display:?}"
            );
            assert!(
                (display.0 / display.1 - width as f32 / height as f32).abs() < 0.01,
                "{width}x{height}"
            );
        }
    }

    #[test]
    fn minimum_fits_small_screens_and_never_exceeds_the_opening_size() {
        let cases = [
            (1920, 1080, (1920.0, 1080.0)),
            (1920, 1080, (1024.0, 700.0)),
            (80, 60, (1920.0, 1080.0)),
            (300, 4000, (1280.0, 720.0)),
        ];
        for (width, height, monitor) in cases {
            let layout = editor_layout(width, height, monitor);
            let min = editor_min_size(layout);
            assert!(min.0 <= layout.window.0 && min.1 <= layout.window.1);
            assert!(min.1 < 700.0, "{width}x{height}: {min:?}");
            assert!(image_area(min).1 > 0.0, "{width}x{height}: {min:?}");
        }
    }

    #[test]
    fn closest_caret_index_picks_the_nearest_boundary_and_keeps_the_earlier_tie() {
        let widths = [0.0, 10.0, 20.0];
        let cases = [
            (0.0, 0),
            (4.0, 0),
            (6.0, 1),
            (15.0, 1),
            (16.0, 2),
            (99.0, 2),
        ];
        for (x, expected) in cases {
            assert_eq!(closest_caret_index(&widths, x), expected, "x={x}");
        }
    }

    #[test]
    fn caret_index_measures_wide_characters_in_the_scrolled_window() {
        let measure = |shown: &str| {
            shown
                .chars()
                .map(|ch| {
                    if ch.width().is_some_and(|width| width > 1) {
                        20.0
                    } else {
                        10.0
                    }
                })
                .sum::<f32>()
        };
        let cases = [
            ("a你b", 0.0, 0),
            ("a你b", 25.0, 2),
            ("a你b", 35.0, 2),
            ("a你b", 40.0, 3),
        ];
        for (shown, x, expected) in cases {
            assert_eq!(
                caret_index_in_windowed(shown, x, measure),
                expected,
                "x={x}"
            );
        }
    }

    #[test]
    fn normalized_pointer_rejects_new_strokes_outside_and_clamps_dragging() {
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(100.0), px(100.0)));
        let cases = [
            (-10.0, 50.0, false, None),
            (-10.0, 50.0, true, Some(NormalizedPoint { x: 0.0, y: 0.5 })),
            (50.0, 120.0, true, Some(NormalizedPoint { x: 0.5, y: 1.0 })),
            (
                25.0,
                75.0,
                false,
                Some(NormalizedPoint { x: 0.25, y: 0.75 }),
            ),
        ];
        for (x, y, clamp, expected) in cases {
            assert_eq!(
                normalized_pointer(bounds, point(px(x), px(y)), clamp),
                expected,
                "x={x} y={y} clamp={clamp}"
            );
        }
    }
}
