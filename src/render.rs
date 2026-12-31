pub(crate) mod art;
pub(crate) mod fonts;
mod loupe;
mod record;
pub(crate) use loupe::{ColorKey, ColorPicker, nudge_direction};
mod toolbar;
#[cfg(any(not(target_os = "macos"), feature = "standalone"))]
use std::{
    num::NonZeroU32,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[cfg(any(not(target_os = "macos"), feature = "standalone"))]
use egui::ViewportId;
use egui::{Color32, FontId, Pos2, Rect, Stroke, StrokeKind, TextureId, pos2, vec2};
use egui_wgpu::wgpu;
#[cfg(any(not(target_os = "macos"), feature = "standalone", test))]
use egui_wgpu::{RendererOptions, WgpuConfiguration};
#[cfg(any(not(target_os = "macos"), feature = "standalone"))]
use egui_wgpu::{SurfaceErrorAction, winit::Painter};
use image::RgbaImage;
#[cfg(any(not(target_os = "macos"), feature = "standalone"))]
use winit::window::Window;

use crate::{
    Error, Result, Target,
    editor::{Action, Point, Selection, Size, Tool, View},
};

#[cfg(all(target_os = "macos", not(feature = "standalone")))]
pub struct Renderer;
#[cfg(any(not(target_os = "macos"), feature = "standalone"))]
pub struct Renderer {
    context: egui::Context,
    painter: Painter,
    failed: Arc<AtomicBool>,
    textures: Vec<TextureId>,
}

#[cfg(any(not(target_os = "macos"), feature = "standalone"))]
impl Renderer {
    pub fn new() -> Self {
        let context = fonts::context();
        let failed = Arc::new(AtomicBool::new(false));
        let error = failed.clone();
        let config = WgpuConfiguration {
            // Windows 远程桌面上等待垂直同步会阻塞选区的鼠标事件处理。
            #[cfg(windows)]
            present_mode: wgpu::PresentMode::AutoNoVsync,
            desired_maximum_frame_latency: Some(1),
            on_surface_error: Arc::new(move |_| {
                error.store(true, Ordering::Relaxed);
                SurfaceErrorAction::SkipFrame
            }),
            ..Default::default()
        };
        let painter = pollster::block_on(Painter::new(
            context.clone(),
            config,
            false,
            RendererOptions::default(),
        ));
        Self {
            context,
            painter,
            failed,
            textures: vec![],
        }
    }

    pub fn attach(&mut self, id: ViewportId, window: Arc<Window>) -> Result<()> {
        pollster::block_on(self.painter.set_window(id, Some(window)))
            .map_err(|_| Error::Unavailable)
    }

    pub fn resize(&mut self, id: ViewportId, (w, h): Size) {
        if let (Some(w), Some(h)) = (NonZeroU32::new(w), NonZeroU32::new(h)) {
            self.painter.on_window_resized(id, w, h);
        }
    }

    // 此渲染器专属于截图线程。隐藏期间不绘制普通重绘事件，队列清空即本批首帧完成。
    #[cfg(windows)]
    pub fn first_frames_done(&self) -> Result<bool> {
        let gpu = self.painter.render_state().ok_or(Error::Unavailable)?;
        gpu.device
            .poll(wgpu::PollType::Poll)
            .map(|status| status.is_queue_empty())
            .map_err(|_| Error::Capture)
    }

    // 直接上传抓屏缓冲，不经 ColorImage、PNG 或预览窗口回读。
    pub fn upload(&mut self, image: &RgbaImage) -> Result<TextureId> {
        let gpu = self.painter.render_state().ok_or(Error::Unavailable)?;
        let id = Self::upload_to(&gpu, image)?;
        self.textures.push(id);
        Ok(id)
    }

    pub fn reset(&mut self) {
        if let Some(gpu) = self.painter.render_state() {
            let mut renderer = gpu.renderer.write();
            for id in self.textures.drain(..) {
                renderer.free_texture(&id);
            }
        }
        self.painter.gc_viewports(&Default::default());
        self.failed.store(false, Ordering::Relaxed);
    }
}

impl Renderer {
    pub(crate) fn upload_to(gpu: &egui_wgpu::RenderState, image: &RgbaImage) -> Result<TextureId> {
        let (width, height) = image.dimensions();
        if width.max(height) > gpu.device.limits().max_texture_dimension_2d {
            return Err(Error::Capture);
        }
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("frame"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        gpu.queue.write_texture(
            texture.as_image_copy(),
            image.as_raw(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            size,
        );
        let view = texture.create_view(&Default::default());
        let id = gpu.renderer.write().register_native_texture(
            &gpu.device,
            &view,
            wgpu::FilterMode::Linear,
        );
        Ok(id)
    }
}

#[cfg(any(not(target_os = "macos"), feature = "standalone"))]
impl Renderer {
    pub fn draw(
        &mut self,
        window: &Window,
        id: ViewportId,
        texture: TextureId,
        overlay: &Overlay<'_>,
    ) -> Result<()> {
        let input = egui::RawInput {
            screen_rect: Some(overlay.bounds),
            ..Default::default()
        };
        fonts::prepare(&self.context, overlay.selection);
        let output = self.context.run(input, |ctx| {
            let painter = ctx.layer_painter(egui::LayerId::background());
            overlay.paint(&painter, texture);
        });
        let shapes = self
            .context
            .tessellate(output.shapes, output.pixels_per_point);
        window.pre_present_notify();
        self.painter.paint_and_update_textures(
            id,
            output.pixels_per_point,
            [0.055, 0.065, 0.08, 1.],
            &shapes,
            &output.textures_delta,
            vec![],
        );
        if self.failed.load(Ordering::Relaxed) {
            return Err(Error::Capture);
        }
        Ok(())
    }
}

#[test]
#[ignore = "需要本地 GPU；只测合成图上传，不读取屏幕"]
fn synthetic_upload() {
    let config = WgpuConfiguration::default();
    let instance = pollster::block_on(config.wgpu_setup.new_instance());
    let gpu = pollster::block_on(egui_wgpu::RenderState::create(
        &config,
        &instance,
        None,
        RendererOptions::default(),
    ))
    .unwrap();
    let info = gpu.adapter.get_info();
    eprintln!("{} {:?}", info.name, info.backend);
    for (w, h) in [(1920, 1080), (3840, 2160)] {
        let frame = RgbaImage::from_fn(w, h, |x, y| image::Rgba([x as u8, y as u8, 128, 255]));
        let mut samples = Vec::with_capacity(100);
        for i in 0..101 {
            let start = std::time::Instant::now();
            let texture = Renderer::upload_to(&gpu, &frame).unwrap();
            gpu.queue.submit([]);
            gpu.device
                .poll(wgpu::PollType::wait_indefinitely())
                .unwrap();
            if i != 0 {
                samples.push(start.elapsed());
            }
            gpu.renderer.write().free_texture(&texture);
        }
        samples.sort_unstable();
        eprintln!(
            "{w}×{h} 单纹理上传 n=100 P50={:?} P95={:?}",
            samples[49], samples[94]
        );
    }
}

pub struct Overlay<'a> {
    loupe: Option<loupe::Loupe<'a>>,
    pub(crate) inactive: bool,
    #[cfg(target_os = "macos")]
    pub(crate) defer_hint: bool,
    bounds: Rect,
    view: View,
    selection: &'a Selection,
    target: Target,
    toolbar_width: f32,
    display_scale: f32,
    scale: f32,
}

fn pos((x, y): Point) -> Pos2 {
    pos2(x as f32, y as f32)
}

impl<'a> Overlay<'a> {
    #[cfg(any(not(target_os = "macos"), feature = "standalone"))]
    pub fn new(window: &Window, view: View, selection: &'a Selection, target: Target) -> Self {
        let size = window.inner_size();
        Self::from_size(
            (size.width, size.height),
            window.scale_factor(),
            view,
            selection,
            target,
        )
    }
    pub(crate) fn from_size(
        size: Size,
        factor: f64,
        view: View,
        selection: &'a Selection,
        target: Target,
    ) -> Self {
        let bounds = Rect::from_min_size(Pos2::ZERO, vec2(size.0 as f32, size.1 as f32));
        let (toolbar_width, min_height) = if selection.recording.is_some() {
            record::panel_size(bounds, factor as f32)
        } else {
            (toolbar::width(selection), 120.)
        };
        let scale = (factor as f32)
            .min(bounds.width() / (toolbar_width + 16.))
            .min(bounds.height() / min_height);
        Self {
            inactive: false,
            loupe: None,
            #[cfg(target_os = "macos")]
            defer_hint: false,
            bounds,
            view,
            selection,
            target,
            toolbar_width,
            display_scale: factor as f32,
            scale,
        }
    }

    fn projected(&self, r: crate::editor::Region) -> Rect {
        Rect::from_min_max(
            pos(self.view.project(r.x, r.y)),
            pos(self.view.project(r.x + r.width, r.y + r.height)),
        )
    }

    pub fn hit(&self, point: Point) -> Option<Action> {
        if self.selection.recording.is_some() {
            return self.record_hit(point);
        }
        let sel = self.projected(self.selection.region?);
        if self.selection.dragging() {
            return None;
        }
        toolbar::Toolbar::new(self, sel).hit(pos(point))
    }
    pub fn hover(&self, point: Point) -> Option<Action> {
        if self.selection.recording.is_some() {
            return self.record_hit(point);
        }
        let sel = self.projected(self.selection.region?);
        toolbar::Toolbar::new(self, sel).hover(pos(point))
    }

    pub fn slider_value(&self, point: Point) -> Option<u8> {
        let sel = self.projected(self.selection.region?);
        toolbar::Toolbar::new(self, sel).slider_value(point.0 as f32)
    }

    // 两种窗口后端都按横坐标持续调节；松手时只更新悬停，不触发落点按钮。
    pub fn slider_change(&self, point: Point, released: bool) -> Option<(u8, Option<Action>)> {
        let hover = if released {
            self.hover(point)
        } else {
            Some(Action::SizeSlider)
        };
        Some((self.slider_value(point)?, hover))
    }

    pub(crate) fn paint(&self, p: &egui::Painter, texture: TextureId) {
        self.paint_canvas(p, texture);
        if let Some(loupe) = &self.loupe {
            loupe.paint(p);
        }
    }

    fn paint_canvas(&self, p: &egui::Painter, texture: TextureId) {
        let chinese = fonts::chinese(p.ctx(), self.selection.ui);
        #[cfg(not(target_os = "macos"))]
        if let Some(until) = self.selection.countdown_until {
            let seconds = until
                .saturating_duration_since(std::time::Instant::now())
                .as_secs()
                + 1;
            let label = if chinese {
                format!("{seconds} 秒后录制  ·  单击或 Esc 取消")
            } else {
                format!("Recording in {seconds}s  ·  Click or Esc to cancel")
            };
            p.rect_filled(self.bounds, 0., Color32::from_rgb(30, 34, 42));
            p.text(
                self.bounds.center(),
                egui::Align2::CENTER_CENTER,
                label,
                FontId::proportional(14. * self.display_scale),
                Color32::WHITE,
            );
            return;
        }
        let view = self.view;
        if self.selection.long_image {
            p.rect_filled(self.bounds, 0., Color32::from_rgb(32, 34, 38));
        }
        let rect = Rect::from_min_max(
            pos(view.origin),
            pos(view.project(view.image.0, view.image.1)),
        );
        p.image(
            texture,
            rect,
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            Color32::WHITE,
        );
        if self.inactive {
            return;
        }
        art::artwork(p, texture, view, self.selection);
        let dim = if self.selection.recording.is_some() {
            Color32::from_rgba_unmultiplied(9, 12, 22, 133)
        } else {
            Color32::from_black_alpha(116)
        };
        let scale = self.scale;
        let border = Stroke::new(2. * scale, toolbar::GREEN);
        let preview = self.selection.region.is_none();
        let hovered = match self.selection.recording {
            Some(picker) if picker.display => Some(crate::editor::Region {
                x: 0,
                y: 0,
                width: view.image.0,
                height: view.image.1,
            }),
            // 在录前选项上移动，不高亮选项栏下方碰巧经过的窗口。
            Some(_) if self.selection.toolbar_hover.is_some() => None,
            _ => self.selection.hover,
        };
        if let Some(r) = self.selection.region.or(hovered) {
            let sel = self.projected(r);
            for area in [
                Rect::from_min_max(rect.min, pos2(rect.right(), sel.top())),
                Rect::from_min_max(pos2(rect.left(), sel.bottom()), rect.max),
                Rect::from_min_max(pos2(rect.left(), sel.top()), pos2(sel.left(), sel.bottom())),
                Rect::from_min_max(sel.right_top(), pos2(rect.right(), sel.bottom())),
            ] {
                p.rect_filled(area, 0., dim);
            }
            if let Some(settings) = self.selection.recording {
                self.paint_record_frame(p, r, settings, chinese);
            } else if preview {
                p.rect_stroke(sel, 0., border, StrokeKind::Inside);
            } else {
                p.rect_stroke(sel, 0., border, StrokeKind::Outside);
                if self.selection.tool == Tool::Select && !self.selection.editing_text() {
                    for (_, _, handle) in r.handles() {
                        let at = pos(view.project_point(handle));
                        p.circle(
                            at,
                            4. * scale,
                            Color32::WHITE,
                            Stroke::new(1.5 * scale, toolbar::GREEN),
                        );
                    }
                }
                // 编辑手柄只在预览层绘制，不能进入 artwork / PNG。
                if let Some(mark) = self.selection.selected_mark() {
                    let active = p.with_clip_rect(sel.expand(5. * scale));
                    let stroke = Stroke::new(1.5 * scale, Color32::from_rgb(24, 126, 246));
                    if mark.tool.can_fill() || mark.tool == Tool::Text {
                        let (a, b) = mark.bounds();
                        let rect = Rect::from_two_pos(
                            pos(view.project_point(a)),
                            pos(view.project_point(b)),
                        );
                        active.rect_stroke(
                            rect,
                            0.,
                            Stroke::new(scale, stroke.color),
                            StrokeKind::Outside,
                        );
                    }
                    for (_, at) in mark.grips() {
                        active.circle(
                            pos(view.project_point(at)),
                            4. * scale,
                            Color32::WHITE,
                            stroke,
                        );
                    }
                }
                let bar = toolbar::Toolbar::new(self, sel);
                bar.dimensions(p, sel, format!("{} × {}", r.width, r.height));
                if !self.selection.dragging() {
                    bar.paint(p, chinese);
                }
                return;
            }
        } else {
            p.rect_filled(rect, 0., dim);
        }
        if let Some(settings) = self.selection.recording {
            self.paint_record(p, settings, chinese);
            return;
        }
        #[cfg(target_os = "macos")]
        if self.defer_hint {
            return;
        }
        if self.selection.ui.tooltips {
            let hint = if chinese {
                "拖动框选   ·   单击吸附窗口   ·   Esc 取消"
            } else {
                "Drag to select   ·   Click a window   ·   Esc to cancel"
            };
            let center = self.bounds.center_bottom() - vec2(0., 45. * scale);
            toolbar::hint(p, self.bounds, center, hint, scale);
        }
    }
}
