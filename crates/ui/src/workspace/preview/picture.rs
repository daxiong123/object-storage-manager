use std::{
    cell::Cell,
    path::Path,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{Bounds, PinchEvent, Size, TouchPhase, bounds, canvas, fill, point, size};

use super::*;

const MIN_ZOOM: f32 = 0.5;
const MAX_ZOOM: f32 = 2.;
const STAGE_INSET: Pixels = px(18.);
const CHECK_SIZE: Pixels = px(16.);

#[derive(Clone, Debug)]
pub(in crate::workspace) struct PictureTransform {
    zoom: f32,
    offset: Point<Pixels>,
    drag: Option<Point<Pixels>>,
    pinch: Option<Point<Pixels>>,
    latest_pinch: Option<Instant>,
    frame: Rc<Cell<PictureFrame>>,
}

impl Default for PictureTransform {
    fn default() -> Self {
        Self {
            zoom: 1.,
            offset: Point::default(),
            drag: None,
            pinch: None,
            latest_pinch: None,
            frame: Rc::new(Cell::new(PictureFrame::default())),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct PictureFrame {
    stage: Bounds<Pixels>,
    fitted: Size<Pixels>,
}

impl PictureFrame {
    fn new(stage: Bounds<Pixels>, dims: Option<(u32, u32)>) -> Self {
        let max_width = (stage.size.width - STAGE_INSET * 2.).max(px(1.));
        let max_height = (stage.size.height - STAGE_INSET * 2.).max(px(1.));
        let fitted = match dims {
            Some((width, height)) if width > 0 && height > 0 => {
                let aspect = width as f32 / height as f32;
                let fitted_height = max_width / aspect;
                if fitted_height <= max_height {
                    size(max_width, fitted_height)
                } else {
                    size(max_height * aspect, max_height)
                }
            }
            _ => size(max_width, max_height),
        };
        Self { stage, fitted }
    }

    fn clamp_offset(self, offset: Point<Pixels>, zoom: f32) -> Point<Pixels> {
        let max_x = ((self.fitted.width * zoom - self.stage.size.width) * 0.5).max(px(0.));
        let max_y = ((self.fitted.height * zoom - self.stage.size.height) * 0.5).max(px(0.));
        point(
            offset.x.max(px(0.) - max_x).min(max_x),
            offset.y.max(px(0.) - max_y).min(max_y),
        )
    }

    fn image_bounds(self, transform: &PictureTransform) -> Bounds<Pixels> {
        let size = size(
            self.fitted.width * transform.zoom,
            self.fitted.height * transform.zoom,
        );
        let center = self.stage.center() + self.clamp_offset(transform.offset, transform.zoom);
        bounds(center - point(size.width * 0.5, size.height * 0.5), size)
    }
}

impl PictureTransform {
    fn change(
        &mut self,
        zoom: f32,
        previous_focus: Point<Pixels>,
        focus: Point<Pixels>,
        frame: PictureFrame,
    ) {
        if !zoom.is_finite() {
            return;
        }
        let zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let center = frame.stage.center();
        let ratio = zoom / self.zoom;
        let offset = frame.clamp_offset(self.offset, self.zoom);
        let focus = focus - center;
        let baseline = previous_focus - center - offset;
        self.offset =
            frame.clamp_offset(focus - point(baseline.x * ratio, baseline.y * ratio), zoom);
        self.zoom = zoom;
    }

    fn pan(&mut self, delta: Point<Pixels>, frame: PictureFrame) {
        let offset = frame.clamp_offset(self.offset, self.zoom);
        self.offset = frame.clamp_offset(offset + delta, self.zoom);
    }

    fn pinch(&mut self, event: &PinchEvent, frame: PictureFrame) {
        self.latest_pinch = Some(Instant::now());
        if matches!(event.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
            self.pinch = None;
            return;
        }
        let focus = if event.phase == TouchPhase::Started {
            event.position
        } else {
            self.pinch.unwrap_or(event.position)
        };
        self.pinch = Some(event.position);
        self.change(self.zoom * (1. + event.delta), focus, event.position, frame);
    }
}

impl WorkspaceView {
    pub(in crate::workspace) fn preview_step_zoom(&mut self, percent: i32, cx: &mut Context<Self>) {
        let transform = &mut self.preview_picture;
        let frame = transform.frame.get();
        let center = frame.stage.center();
        transform.change(
            transform.zoom + percent as f32 / 100.,
            center,
            center,
            frame,
        );
        cx.notify();
    }

    pub(in crate::workspace) fn preview_fit(&mut self, cx: &mut Context<Self>) {
        self.preview_picture = PictureTransform::default();
        cx.notify();
    }

    pub(super) fn picture_zoom(&self) -> f32 {
        self.preview_picture.zoom
    }

    pub(super) fn render_picture_stage(
        &self,
        theme: &Theme,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let transform = self.preview_picture.clone();
        let frame = transform.frame.clone();
        let frame_for_draw = frame.clone();
        let draggable = transform.zoom > 1.;
        let dragging = transform.drag.is_some();
        let dims = self.preview_image_dims;
        let path = path.to_owned();
        let checker = self.preview_checker;
        let colors = crate::theme::app_colors(theme.mode);
        let image = canvas(
            move |bounds, window, cx| {
                let frame = PictureFrame::new(bounds, dims);
                frame_for_draw.set(frame);
                let image_bounds = frame.image_bounds(&transform);
                let mut image = img(path)
                    .id("preview-image")
                    .w(image_bounds.size.width)
                    .h(image_bounds.size.height)
                    .object_fit(ObjectFit::Contain)
                    .with_fallback(move || {
                        div()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(tokens::label())
                            .text_color(colors.muted_foreground)
                            .child("无法显示这张图片")
                            .into_any_element()
                    })
                    .into_any_element();
                image.prepaint_as_root(image_bounds.origin, image_bounds.size.into(), window, cx);
                image
            },
            move |bounds, mut image, window, cx| {
                if checker {
                    paint_checkerboard(bounds, colors.surface_inset, window);
                }
                image.paint(window, cx);
            },
        )
        .size_full();

        let pinch_frame = frame.clone();
        let scroll_frame = frame.clone();
        let move_frame = frame.clone();
        div()
            .id("preview-picture-stage")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .bg(colors.code_bg)
            .when(draggable, |stage| stage.cursor_grab())
            .when(dragging, |stage| stage.cursor_grabbing())
            .on_pinch(cx.listener(move |this, event: &PinchEvent, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
                this.preview_picture.pinch(event, pinch_frame.get());
                cx.notify();
            }))
            .on_scroll(
                cx.listener(move |this, event: &gpui::ScrollEvent, window, cx| {
                    if this.preview_picture.zoom <= 1.
                        || this
                            .preview_picture
                            .latest_pinch
                            .is_some_and(|last| last.elapsed() < Duration::from_millis(90))
                    {
                        return;
                    }
                    cx.stop_propagation();
                    this.preview_picture.pan(
                        event.delta.pixel_delta(window.line_height()),
                        scroll_frame.get(),
                    );
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    if this.preview_picture.zoom > 1. {
                        this.preview_picture.drag = Some(event.position);
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(
                cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                    if let Some(previous) = this.preview_picture.drag.take() {
                        if event.dragging() {
                            this.preview_picture.drag = Some(event.position);
                            this.preview_picture
                                .pan(event.position - previous, move_frame.get());
                        }
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.preview_picture.drag.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.preview_picture.drag.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if event.click_count() != 2 {
                    return;
                }
                if this.preview_picture.zoom > 1. {
                    this.preview_fit(cx);
                } else {
                    let focus = event.position();
                    this.preview_picture
                        .change(MAX_ZOOM, focus, focus, frame.get());
                    cx.notify();
                }
            }))
            .child(image)
    }
}

fn paint_checkerboard(stage: Bounds<Pixels>, color: gpui::Hsla, window: &mut Window) {
    let cols = (stage.size.width / CHECK_SIZE).ceil() as usize;
    let rows = (stage.size.height / CHECK_SIZE).ceil() as usize;
    for row in 0..rows {
        for col in (row % 2..cols).step_by(2) {
            let rect = bounds(
                stage.origin + point(CHECK_SIZE * col, CHECK_SIZE * row),
                size(CHECK_SIZE, CHECK_SIZE),
            );
            window.paint_quad(fill(rect, color));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stage(width: f32, height: f32) -> PictureFrame {
        PictureFrame::new(
            bounds(point(px(120.), px(140.)), size(px(width), px(height))),
            Some((1900, 1000)),
        )
    }

    #[test]
    fn fit_recomputes_for_the_actual_narrow_viewport() {
        let frame = stage(290., 278.);
        let fitted = frame.image_bounds(&PictureTransform::default());
        assert_eq!(fitted.size.width, px(254.));
        assert!(fitted.size.height < px(242.));
        let delta = fitted.center() - frame.stage.center();
        assert!(f32::from(delta.x).abs() < 0.001 && f32::from(delta.y).abs() < 0.001);
    }

    #[test]
    fn zoom_preserves_focus_until_the_image_edge_limits_movement() {
        let frame = stage(500., 278.);
        let center = frame.stage.center();
        let focus = center + point(px(40.), px(20.));
        let mut transform = PictureTransform::default();
        transform.change(1.5, focus, focus, frame);
        assert_eq!(transform.zoom, 1.5);
        assert_eq!(transform.offset, point(px(-20.), px(-10.)));
        transform.pan(point(px(4000.), px(-4000.)), frame);
        let image = frame.image_bounds(&transform);
        assert!((f32::from(image.left() - frame.stage.left())).abs() < 0.001);
        assert!((f32::from(image.bottom() - frame.stage.bottom())).abs() < 0.001);
    }

    #[test]
    fn pinching_changes_zoom_continuously_and_respects_limits() {
        let frame = stage(500., 278.);
        let focus = frame.stage.center();
        let mut transform = PictureTransform::default();
        let pinch = PinchEvent {
            position: focus,
            delta: 0.1,
            phase: TouchPhase::Started,
            ..Default::default()
        };
        transform.pinch(&pinch, frame);
        assert!((transform.zoom - 1.1).abs() < f32::EPSILON);
        transform.pinch(
            &PinchEvent {
                delta: -0.9,
                phase: TouchPhase::Moved,
                ..pinch.clone()
            },
            frame,
        );
        assert_eq!(transform.zoom, MIN_ZOOM);
        transform.pinch(
            &PinchEvent {
                delta: 6.,
                phase: TouchPhase::Moved,
                ..pinch.clone()
            },
            frame,
        );
        assert_eq!(transform.zoom, MAX_ZOOM);
        transform.pinch(
            &PinchEvent {
                phase: TouchPhase::Ended,
                ..pinch
            },
            frame,
        );
        assert!(transform.pinch.is_none());
    }
}
