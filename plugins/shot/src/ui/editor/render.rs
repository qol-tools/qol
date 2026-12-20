use super::*;
use qol_gpui::hint_bar::{fit_hints, BarItem, HintDescriptor};
use qol_gpui::kit::{action_row_width, row_circle_state, ActionCircleGround, ActionCircleSize};
use qol_gpui::surface::PanelDragArea;
use qol_gpui::text::TextStyled;
use qol_gpui::text_edit::{CaretStyle, ShownText, TextFieldElement};
use qol_gpui::theme::TextStyle;
use qol_gpui::theme::{
    ACTION_CIRCLE_SIZE, HEIGHT_HINT_BAR, HEIGHT_INLINE, LINE, SPACE_GUTTER, SPACE_PAD,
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
        image: (f32, f32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let active = self.active_text.as_ref()?;
        let kit = qol_gpui::kit::kit();
        let font_px = text_font_px(active.size, image);
        let advance =
            qol_gpui::text::shaped_width(window, "0", annotation_font(), font_px).max(1.0);
        let left = active.origin.x * image.0;
        let top = active.origin.y * image.1;
        let line_height = font_px * qol_theme::text::LINE_TEXT;
        let mut field =
            TextFieldElement::fit(&active.field, image.0 - left - TEXT_CARET_WIDTH, advance)
                .with_marks()
                .measure(|shown| {
                    qol_gpui::text::shaped_width(window, shown, annotation_font(), font_px)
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
                    width: TEXT_CARET_WIDTH,
                    height: line_height,
                    top: 0.0,
                    radius: 1.0,
                });
        let shown = field.shown_text();
        let mut field = Some(field.render());
        let field_line = active.field_line();
        let lines: Vec<String> = active.lines().map(str::to_string).collect();
        let mut rows = div().flex().flex_col();
        for (index, line) in lines.iter().enumerate() {
            let row = div().h(px(line_height)).whitespace_nowrap();
            rows = rows.child(match field.take_if(|_| index == field_line) {
                Some(field) => row.child(field),
                None => row.child(SharedString::from(line.clone())),
            });
        }
        let text_bounds: Rc<Cell<Option<Bounds<Pixels>>>> = Rc::default();
        let measured = text_bounds.clone();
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
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        let Some(bounds) = text_bounds.get() else {
                            return;
                        };
                        let x = f32::from(event.position.x - bounds.origin.x);
                        let y = f32::from(event.position.y - bounds.origin.y);
                        let line = ((y / line_height).max(0.0) as usize)
                            .min(lines.len().saturating_sub(1));
                        let measure = |prefix: &str| {
                            qol_gpui::text::shaped_width(window, prefix, annotation_font(), font_px)
                        };
                        let cursor = if line == field_line {
                            shown.caret_at(x, measure)
                        } else {
                            ShownText::whole(lines[line].clone()).caret_at(x, measure)
                        };
                        this.place_text_cursor(line, cursor, cx);
                    }),
                )
                .child(rows)
                .child(
                    canvas(
                        move |bounds, _, _| measured.set(Some(bounds)),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                ),
        )
    }

    fn render_canvas(
        &self,
        display: (f32, f32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let annotations = self.shown_annotations();
        let selection = self.selected_object;
        let image = (
            (display.0 - 2.0 * LINE).max(1.0),
            (display.1 - 2.0 * LINE).max(1.0),
        );
        let active_text = self.render_active_text(image, window, cx);
        let image_bounds = self.image_bounds.clone();
        let text_cache = self.text_cache.clone();
        let painted_text = self.text_cache.clone();
        let cursor = match self.tool {
            EditorTool::Select => CursorStyle::Arrow,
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
            .border(px(LINE))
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
                            items: display_items(
                                &text_cache,
                                &annotations,
                                selection,
                                bounds,
                                window,
                            ),
                        }
                    },
                    move |_, paint, window, cx| {
                        let cache = painted_text.borrow();
                        for item in paint.items {
                            match item {
                                CanvasItem::Path(path, color) => {
                                    window.paint_path(path, rgb(color));
                                }
                                CanvasItem::Text(index, origin) => {
                                    let Some(shaped) = cache.shaped.get(index) else {
                                        continue;
                                    };
                                    for (row, line) in shaped.lines.iter().enumerate() {
                                        let offset = shaped.line_height * row as f32;
                                        let at = origin + gpui::point(px(0.0), offset);
                                        let _ = line.paint(at, shaped.line_height, window, cx);
                                    }
                                }
                                CanvasItem::Selection(frame) => {
                                    paint_selection(frame, window);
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

const TEXT_CARET_WIDTH: f32 = 2.0;

fn annotation_font() -> Font {
    let mut face = font(qol_theme::font_ui());
    face.weight = FontWeight(f32::from(qol_theme::text::WEIGHT_REGULAR));
    face
}

fn text_font_px(size: f32, image: (f32, f32)) -> f32 {
    (size * image.0.min(image.1)).max(1.0)
}

enum CanvasItem {
    Path(gpui::Path<Pixels>, u32),
    Text(usize, Point<Pixels>),
    Selection(Bounds<Pixels>),
}

fn paint_selection(frame: Bounds<Pixels>, window: &mut Window) {
    let accent = rgb(qol_gpui::kit::kit().palette.accent);
    window.paint_quad(outline(frame, accent, BorderStyle::Dashed));
    let half = px(objects::HANDLE_PX / 2.0);
    for corner in [
        frame.origin,
        frame.top_right(),
        frame.bottom_right(),
        frame.bottom_left(),
    ] {
        let handle = Bounds::new(
            corner - gpui::point(half, half),
            size(half * 2.0, half * 2.0),
        );
        window.paint_quad(fill(handle, accent));
    }
}

pub(super) fn text_size(
    cache: &TextCache,
    annotation: &Annotation,
    image: (f32, f32),
) -> (f32, f32) {
    let Annotation::Text(text) = annotation else {
        return (0.0, 0.0);
    };
    if let Some(index) = cache.annotations.iter().position(|cached| cached == text) {
        if let Some(shaped) = cache.shaped.get(index) {
            let scale = if cache.width > 0.0 {
                image.0 / cache.width
            } else {
                1.0
            };
            return (shaped.size.0 * scale, shaped.size.1 * scale);
        }
    }
    let font_px = text_font_px(text.size, image);
    let lines = text.text.split('\n');
    let longest = lines
        .clone()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(0);
    (
        longest as f32 * font_px * 0.55,
        lines.count() as f32 * font_px * qol_theme::text::LINE_TEXT,
    )
}

struct CanvasPaint {
    items: Vec<CanvasItem>,
}

fn display_items(
    cache: &Rc<RefCell<TextCache>>,
    annotations: &[Annotation],
    selected_object: Option<usize>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) -> Vec<CanvasItem> {
    let width = bounds.size.width.to_f64() as f32;
    let height = bounds.size.height.to_f64() as f32;
    let min_dim = width.min(height);
    shape_texts(cache, annotations, bounds, window);
    let mut texts = 0..;
    let mut items: Vec<CanvasItem> = annotations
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
            Annotation::Text(text) => texts.next().map(|index| {
                let origin = gpui::point(text.origin.x, text.origin.y);
                CanvasItem::Text(index, qol_gpui::canvas::from_normalized(bounds, origin))
            }),
        })
        .collect();
    if let Some(annotation) = selection.and_then(|index| annotations.get(index)) {
        let image = (width, height);
        let text_size = text_size(&cache.borrow(), annotation, image);
        let frame = objects::bounds(annotation, image, text_size).padded(objects::SELECTION_PAD_PX);
        items.push(CanvasItem::Selection(Bounds::new(
            bounds.origin + gpui::point(px(frame.x), px(frame.y)),
            size(px(frame.w), px(frame.h)),
        )));
    }
    items
}

fn text_annotations(annotations: &[Annotation]) -> impl Iterator<Item = &TextAnnotation> {
    annotations
        .iter()
        .filter_map(|annotation| match annotation {
            Annotation::Text(text) => Some(text),
            Annotation::Pen(_) | Annotation::Line(_) => None,
        })
}

fn shape_texts(
    cache: &Rc<RefCell<TextCache>>,
    annotations: &[Annotation],
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let image = (
        bounds.size.width.to_f64() as f32,
        bounds.size.height.to_f64() as f32,
    );
    let scale = window.scale_factor();
    let mut cache = cache.borrow_mut();
    if (cache.width, cache.height, cache.scale) == (image.0, image.1, scale)
        && cache.annotations.iter().eq(text_annotations(annotations))
    {
        return;
    }
    cache.annotations = text_annotations(annotations).cloned().collect();
    let shaped = cache
        .annotations
        .iter()
        .map(|text| {
            let font_px = text_font_px(text.size, image);
            let line_height = font_px * qol_theme::text::LINE_TEXT;
            let lines: Vec<_> = text
                .text
                .split('\n')
                .map(|line| {
                    window.text_system().shape_line(
                        SharedString::from(line.to_string()),
                        px(font_px),
                        &[TextRun {
                            len: line.len(),
                            font: annotation_font(),
                            color: Hsla::from(rgb(text.color)),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        }],
                        None,
                    )
                })
                .collect();
            let width = lines
                .iter()
                .map(|line| f32::from(line.width))
                .fold(0.0, f32::max);
            let size = (width, lines.len() as f32 * line_height);
            ShapedText {
                lines,
                line_height: px(line_height),
                size,
            }
        })
        .collect();
    cache.shaped = shaped;
    cache.width = image.0;
    cache.height = image.1;
    cache.scale = scale;
}

#[cfg(test)]
mod tests {
    use super::{editor_layout, editor_min_size, image_area, normalized_pointer, text_font_px};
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
    fn text_sizes_follow_the_shorter_image_side() {
        assert_eq!(text_font_px(0.25, (80.0, 40.0)), 10.0);
        assert_eq!(text_font_px(0.25, (40.0, 80.0)), 10.0);
        assert_eq!(text_font_px(0.0, (400.0, 800.0)), 1.0);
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
