use super::*;
use crate::editor::{Mark, Region, Tool};
use egui::{Mesh, Shape};

// shadcn/ui colors 的 OKLCH 色值转换为 sRGB；色块、预览和导出共用。
pub(crate) const COLORS: [Color32; crate::editor::COLOR_COUNT] = [
    Color32::from_rgb(249, 111, 112), // red-400
    Color32::from_rgb(249, 204, 33),  // yellow-400
    Color32::from_rgb(54, 188, 248),  // sky-400
    Color32::WHITE,
    Color32::BLACK,
    Color32::from_rgb(162, 231, 50), // lime-400
];

pub(super) fn arrow(p: &egui::Painter, start: Pos2, tip: Pos2, width: f32, color: Color32) {
    let delta = tip - start;
    let len = delta.length();
    if len <= f32::EPSILON {
        return;
    }
    let dir = delta / len;
    let normal = vec2(-dir.y, dir.x);
    // 短箭头保留箭身，长箭头限制头部大小；所有长度都随视图等比缩放。
    let head = Mark::arrow_head(len, width);
    let base = tip - dir * head;
    let wing = normal * (head * 0.39);
    let neck = normal * (head * 0.145);
    let tail = normal * (width * 0.22).min(head * 0.065);
    // 两块凸多边形略微重叠，避免抗锯齿导致接缝透底。
    let join = base + dir * (head * 0.12);
    p.add(Shape::convex_polygon(
        vec![start - tail, join - neck, join + neck, start + tail],
        color,
        Stroke::NONE,
    ));
    p.add(Shape::convex_polygon(
        vec![base - wing, tip, base + wing],
        color,
        Stroke::NONE,
    ));
}

// 马赛克和橡皮都只从不可变原图采样。网格锚点固定在整张图的左上角，移动选框不改变笔迹。
fn stamp(p: &egui::Painter, texture: TextureId, v: View, m: &Mark, region: Region) {
    let erase = m.tool == Tool::Erase;
    let step = m.stamp_step();
    let mut mesh = Mesh::with_texture(texture);
    let (w, h) = (v.image.0 as f64, v.image.1 as f64);
    for &(i, j) in m.stamp_cells() {
        let (x, y) = (i as f64 * step, j as f64 * step);
        let (r, b) = (
            (x + step).min(f64::from(region.x + region.width)),
            (y + step).min(f64::from(region.y + region.height)),
        );
        let (x, y) = (x.max(region.x.into()), y.max(region.y.into()));
        if x >= r || y >= b {
            continue;
        }
        let uv = |a: f64, b: f64| pos2((a / w) as f32, (b / h) as f32);
        let sample = if erase {
            Rect::from_min_max(uv(x, y), uv(r, b))
        } else {
            // 取交集内一个像素的中心，避免线性过滤混入选区外的颜色。
            let c = uv(((x + r) / 2.).floor() + 0.5, ((y + b) / 2.).floor() + 0.5);
            Rect::from_min_max(c, c)
        };
        mesh.add_rect_with_uv(
            Rect::from_min_max(pos(v.project_point((x, y))), pos(v.project_point((r, b)))),
            sample,
            Color32::WHITE,
        );
    }
    p.add(Shape::mesh(mesh));
}

pub(super) fn artwork(p: &egui::Painter, texture: TextureId, v: View, s: &Selection) {
    let Some(region) = s.region else {
        return;
    };
    let p = p.with_clip_rect(Rect::from_min_max(
        pos(v.project(region.x, region.y)),
        pos(v.project(region.x + region.width, region.y + region.height)),
    ));
    let xy = |pt: Point| pos(v.project_point(pt));
    for m in s.visible_marks() {
        let a = xy(m.points[0]);
        let b = xy(*m.points.last().unwrap());
        let rect = Rect::from_two_pos(a, b);
        let color = COLORS[m.color];
        let width = m.width * (v.extent.0 / v.image.0 as f64) as f32;
        let stroke = Stroke::new(width, color);
        match m.tool {
            Tool::Rectangle if m.filled => {
                p.rect_filled(rect, 0., color);
            }
            Tool::Rectangle => {
                p.rect_stroke(rect, 0., stroke, StrokeKind::Middle);
            }
            Tool::Ellipse if m.filled && rect.is_positive() => {
                p.add(Shape::ellipse_filled(
                    rect.center(),
                    rect.size() / 2.,
                    color,
                ));
            }
            Tool::Ellipse if rect.is_positive() => {
                p.add(Shape::ellipse_stroke(
                    rect.center(),
                    rect.size() / 2.,
                    stroke,
                ));
            }
            Tool::Arrow => arrow(&p, a, b, width, color),
            Tool::Pen => {
                if m.points.len() == 1 {
                    p.circle_filled(a, width / 2., color);
                } else {
                    p.add(Shape::line(
                        m.points.iter().copied().map(xy).collect(),
                        stroke,
                    ));
                }
            }
            Tool::Text => {
                #[cfg(target_os = "macos")]
                if let Some((glyphs, ratio)) = &m.glyphs {
                    p.image(
                        glyphs.id(),
                        Rect::from_min_size(
                            a,
                            glyphs.size_vec2() * *ratio * (v.extent.0 / v.image.0 as f64) as f32,
                        ),
                        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                        Color32::WHITE,
                    );
                    continue;
                }
                let text = if s.draft.as_ref().is_some_and(|d| std::ptr::eq(d, m)) {
                    if s.native_text {
                        continue;
                    }
                    format!("{}{}|", m.text, s.preedit)
                } else {
                    m.text.clone()
                };
                let size = m.font.size as f32
                    * m.pixels_per_point
                    * (v.extent.0 / v.image.0 as f64) as f32;
                let galley = p.layout_no_wrap(text, fonts::id(size, m.font.bold), color);
                let extent = galley.size();
                m.text_size.set((
                    f64::from(extent.x) * v.image.0 as f64 / v.extent.0,
                    f64::from(extent.y) * v.image.1 as f64 / v.extent.1,
                ));
                p.galley(a, galley, color);
            }
            Tool::Mosaic | Tool::Erase => stamp(&p, texture, v, m, region),
            _ => {}
        }
    }
}

#[cfg(any(not(target_os = "macos"), feature = "standalone"))]
impl Renderer {
    // 仅为有标注的选区分配离屏目标。不调用 Overlay::paint，防止工具栏、遮罩和手柄入图。
    pub fn export(
        &self,
        texture: TextureId,
        size: Size,
        s: &Selection,
        r: Region,
    ) -> Result<RgbaImage> {
        let gpu = self.painter.render_state().ok_or(Error::Unavailable)?;
        compose(&self.context, &gpu, texture, size, s, r)
    }
}

pub(crate) fn compose(
    ctx: &egui::Context,
    gpu: &egui_wgpu::RenderState,
    texture: TextureId,
    original: Size,
    s: &Selection,
    r: Region,
) -> Result<RgbaImage> {
    fonts::prepare(ctx, s);
    let view = View {
        origin: (-(r.x as f64), -(r.y as f64)),
        extent: (original.0 as f64, original.1 as f64),
        image: original,
    };
    render_image(ctx, gpu, (r.width, r.height), |p| {
        p.image(
            texture,
            Rect::from_min_max(pos(view.origin), pos(view.project(original.0, original.1))),
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            Color32::WHITE,
        );
        artwork(p, texture, view, s);
    })
}

fn render_image(
    ctx: &egui::Context,
    gpu: &egui_wgpu::RenderState,
    (width, height): Size,
    paint: impl Fn(&egui::Painter),
) -> Result<RgbaImage> {
    let extent = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let size = vec2(width as f32, height as f32);
    let format = gpu.target_format;
    if !matches!(
        format,
        wgpu::TextureFormat::Bgra8Unorm
            | wgpu::TextureFormat::Rgba8Unorm
            | wgpu::TextureFormat::Bgra8UnormSrgb
            | wgpu::TextureFormat::Rgba8UnormSrgb
    ) {
        return Err(Error::Capture);
    }
    let stride = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let bytes = stride as u64 * height as u64;
    if bytes > gpu.device.limits().max_buffer_size {
        return Err(Error::Capture);
    }
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("selection"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("selection"),
        size: bytes,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        ..Default::default()
    };
    let output = ctx.run(input, |ctx| {
        let p = ctx.layer_painter(egui::LayerId::background());
        paint(&p);
    });
    let shapes = ctx.tessellate(output.shapes, 1.);
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    let screen = egui_wgpu::ScreenDescriptor {
        size_in_pixels: [width, height],
        pixels_per_point: 1.,
    };
    let mut renderer = gpu.renderer.write();
    for (id, delta) in &output.textures_delta.set {
        renderer.update_texture(&gpu.device, &gpu.queue, *id, delta);
    }
    let commands = renderer.update_buffers(&gpu.device, &gpu.queue, &mut encoder, &shapes, &screen);
    {
        let view = target.create_view(&Default::default());
        let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        renderer.render(&mut pass.forget_lifetime(), &shapes, &screen);
    }
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: Some(height),
            },
        },
        extent,
    );
    gpu.queue
        .submit(commands.into_iter().chain([encoder.finish()]));
    for id in &output.textures_delta.free {
        renderer.free_texture(id);
    }
    drop(renderer);
    let (tx, rx) = std::sync::mpsc::channel();
    buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    gpu.device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(std::time::Duration::from_secs(5)),
        })
        .map_err(|_| Error::Capture)?;
    rx.try_recv()
        .map_err(|_| Error::Capture)?
        .map_err(|_| Error::Capture)?;
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    for row in buffer
        .slice(..)
        .get_mapped_range()
        .chunks_exact(stride as usize)
    {
        rgba.extend_from_slice(&row[..width as usize * 4]);
    }
    buffer.unmap();
    if matches!(
        format,
        wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
    ) {
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
    }
    RgbaImage::from_raw(width, height, rgba).ok_or(Error::Capture)
}

#[test]
#[ignore = "离屏渲染接入能力对比，不读屏"]
fn feature_preview() {
    use crate::{HostAction, LocalFeatures};
    let config = WgpuConfiguration::default();
    let instance = pollster::block_on(config.wgpu_setup.new_instance());
    let gpu = pollster::block_on(egui_wgpu::RenderState::create(
        &config,
        &instance,
        None,
        RendererOptions::default(),
    ))
    .unwrap();
    let size = (1720, 728);
    let v = View::new(size, size, false);
    let ctx = fonts::context();
    let mut plain = Selection::full(size);
    plain.ui.tooltips = true;
    fonts::prepare(&ctx, &plain);
    let mut native = Selection::full(size);
    native.features = Some(LocalFeatures::default());
    let mut all = Selection::full(size);
    all.actions = vec![HostAction::Ocr, HostAction::Translate, HostAction::Share];
    all.features = native.features;
    let image = render_image(&ctx, &gpu, size, |p| {
        p.rect_filled(
            Rect::from_min_size(Pos2::ZERO, vec2(size.0 as f32, size.1 as f32)),
            0.,
            Color32::from_rgb(233, 238, 242),
        );
        for (i, (label, s)) in [
            ("Windows / Linux · 默认", &plain),
            ("macOS 12.3+ · 默认", &native),
            ("macOS 12.3+ · 接入翻译、OCR 和分享", &all),
        ]
        .into_iter()
        .enumerate()
        {
            let top = i as f32 * 220.;
            p.text(
                pos2(64., top + 56.),
                egui::Align2::LEFT_CENTER,
                label,
                FontId::proportional(30.),
                Color32::from_rgb(40, 55, 65),
            );
            let overlay = Overlay::from_size(size, 2., v, s, Target::Png);
            let anchor =
                Rect::from_min_max(pos2(64., 0.), pos2(64. + 2. * toolbar::width(s), top + 76.));
            toolbar::Toolbar::new(&overlay, anchor).paint(p, true);
        }
    })
    .unwrap();
    image.save("target/toolbar-features.png").unwrap();
}

#[test]
#[ignore = "仅渲染合成工具栏预览，不读屏"]
fn slider_preview() {
    let config = WgpuConfiguration::default();
    let instance = pollster::block_on(config.wgpu_setup.new_instance());
    let gpu = pollster::block_on(egui_wgpu::RenderState::create(
        &config,
        &instance,
        None,
        RendererOptions::default(),
    ))
    .unwrap();
    let size = (1716, 768);
    let v = View::new(size, size, false);
    let ctx = fonts::context();
    let cases = [(Tool::Text, 16, 2), (Tool::Pen, 5, 0), (Tool::Mosaic, 8, 1)];
    let mut selections = Vec::new();
    for (tool, value, color) in cases {
        let mut sel = Selection::full(size);
        sel.action(Action::Tool(tool));
        sel.action(Action::SetColor(color));
        sel.set_size(value);
        sel.toolbar_hover = None;
        if tool == Tool::Text {
            sel.action(Action::ToggleBold);
        }
        fonts::prepare(&ctx, &sel);
        selections.push(sel);
    }
    let image = render_image(&ctx, &gpu, size, |p| {
        p.rect_filled(
            Rect::from_min_size(Pos2::ZERO, vec2(1716., 768.)),
            0.,
            Color32::from_rgb(224, 230, 236),
        );
        for (i, s) in selections.iter().enumerate() {
            let overlay = Overlay::from_size(size, 2., v, s, Target::Png);
            let anchor = Rect::from_min_max(pos2(50., 0.), pos2(1656., 20. + 256. * i as f32));
            toolbar::Toolbar::new(&overlay, anchor).paint(p, true);
        }
    })
    .unwrap();
    image.save("target/slider-preview.png").unwrap();
}

#[test]
#[ignore = "需要本地 GPU；只绘制合成色块，不读屏"]
fn magnifier_pixels() {
    let config = WgpuConfiguration::default();
    let instance = pollster::block_on(config.wgpu_setup.new_instance());
    let gpu = pollster::block_on(egui_wgpu::RenderState::create(
        &config,
        &instance,
        None,
        RendererOptions::default(),
    ))
    .unwrap();
    let size = (1280, 720);
    let frame = RgbaImage::from_fn(size.0, size.1, |x, y| {
        if (80..400).contains(&x) && (170..260).contains(&y) {
            image::Rgba([0, 190, 124, 255])
        } else {
            image::Rgba([235, 240, 244, 255])
        }
    });
    let view = View::new(size, size, false);
    let ctx = fonts::context();
    let mut sel = Selection::default();
    let texture = Renderer::upload_to(&gpu, &frame).unwrap();
    let picker = ColorPicker::default();
    let rendered = |s: &Selection, x| {
        let overlay = picker.preview(
            Overlay::from_size(size, 2., view, s, Target::Png),
            &frame,
            (x, 170.),
        );
        let image = render_image(&ctx, &gpu, size, |p| overlay.paint(p, texture)).unwrap();
        picker.presented(&overlay);
        image
    };
    let preview = rendered(&sel, 399.);
    // 光标在绿色区域的右上角，中心与右邻像素必须与未加遮罩的原图完全一致。
    let (x, y) = (399 + 36 + 168, 170 + 36 + 104);
    assert_eq!(preview.get_pixel(x, y), frame.get_pixel(399, 170));
    // 避开十字线本身，在相邻像素格内部取样。
    assert_eq!(preview.get_pixel(x + 16, y + 5), frame.get_pixel(400, 170));
    assert_eq!(preview.get_pixel(x + 5, y - 16), frame.get_pixel(399, 169));
    assert_ne!(preview.get_pixel(399, 170), frame.get_pixel(399, 170));
    preview.save("target/magnifier-preview.png").unwrap();
    // 在绿、灰边界按下 C，松开前提交另一帧，仍应复制按下时的绿色。
    assert!(picker.key(ColorKey::Copy, true, false).is_none());
    let next = rendered(&sel, 400.);
    assert_eq!(next.get_pixel(x + 1, y), frame.get_pixel(400, 170));
    assert_eq!(
        picker.key(ColorKey::Copy, false, false).as_deref(),
        Some("#00BE7C")
    );
    picker.key(ColorKey::Shift, true, false);
    picker.key(ColorKey::Shift, false, false);
    let rgb = rendered(&sel, 400.);
    rgb.save("target/magnifier-rgb-preview.png").unwrap();
    assert!(picker.key(ColorKey::Copy, true, false).is_none());
    assert_eq!(
        picker.key(ColorKey::Copy, false, false).as_deref(),
        Some("rgb(235, 240, 244)")
    );
    sel.begin(view, (780., 440.));
    sel.drag(view, (399., 170.));
    assert_eq!(
        rendered(&sel, 399.).get_pixel(x, y),
        frame.get_pixel(399, 170)
    );
    assert!(picker.key(ColorKey::Copy, true, false).is_none());
    assert!(picker.key(ColorKey::Copy, false, false).is_none());
    sel.release();
    let region = sel.confirmed().unwrap();
    let plain = Overlay::from_size(size, 2., view, &sel, Target::Png);
    let no_lens = render_image(&ctx, &gpu, size, |p| plain.paint(p, texture)).unwrap();
    assert_eq!(rendered(&sel, 399.), no_lens);
    let result = compose(&ctx, &gpu, texture, size, &sel, region).unwrap();
    assert_eq!(result, region.crop(frame.clone()));

    // 绿框从 x=360 拖到 x=400；准星应为框内最后一列 x=399，而非灰色的 x=400。
    let mut crop = Selection::default();
    crop.begin(view, (80., 170.));
    crop.drag(view, (360., 260.));
    crop.release();
    crop.begin(view, (360., 215.));
    crop.drag(view, (400., 215.));
    let overlay = picker.preview(
        Overlay::from_size(size, 2., view, &crop, Target::Png),
        &frame,
        (400., 215.),
    );
    let resize = render_image(&ctx, &gpu, size, |p| overlay.paint(p, texture)).unwrap();
    picker.presented(&overlay);
    assert_eq!(
        resize.get_pixel(400 + 36 + 168, 215 + 36 + 104),
        frame.get_pixel(399, 215)
    );
    assert!(picker.key(ColorKey::Copy, true, false).is_none());
    assert!(picker.key(ColorKey::Copy, false, false).is_none());
    resize.save("target/magnifier-resize-preview.png").unwrap();
    crop.release();
    assert_eq!(crop.confirmed().unwrap().width, 320);
    assert!(!crop.framing());
}

#[test]
#[ignore = "需要本地 GPU；使用合成图，不读屏"]
fn export_pixels() {
    let config = WgpuConfiguration::default();
    let instance = pollster::block_on(config.wgpu_setup.new_instance());
    let gpu = pollster::block_on(egui_wgpu::RenderState::create(
        &config,
        &instance,
        None,
        RendererOptions::default(),
    ))
    .unwrap();
    let source = RgbaImage::from_fn(141, 100, |x, y| image::Rgba([x as u8, y as u8, 180, 255]));
    let texture = Renderer::upload_to(&gpu, &source).unwrap();
    let ctx = egui::Context::default();
    let mut s = Selection::default();
    let r = Region {
        x: 10,
        y: 15,
        width: 105,
        height: 76,
    };
    s.region = Some(r);
    let mut mark = Mark {
        tool: Tool::Pen,
        points: vec![(20., 50.), (100., 50.)],
        color: 0,
        width: 5.,
        font: Default::default(),
        pixels_per_point: 1.,
        #[cfg(target_os = "macos")]
        glyphs: None,
        filled: false,
        text: String::new(),
        text_size: Default::default(),
        cells: Default::default(),
    };
    s.marks.push(mark.clone());
    let image = compose(&ctx, &gpu, texture, source.dimensions(), &s, r).unwrap();
    assert_eq!(image.dimensions(), (105, 76));
    assert_eq!(image.get_pixel(0, 0), source.get_pixel(10, 15));
    assert_eq!(image.get_pixel(104, 75), source.get_pixel(114, 90));
    assert_eq!(image.get_pixel(40, 35).0, COLORS[0].to_array());
    mark.tool = Tool::Erase;
    mark.points = vec![(50., 50.)];
    s.marks.push(mark.clone());
    let image = compose(&ctx, &gpu, texture, source.dimensions(), &s, r).unwrap();
    assert_eq!(image.get_pixel(40, 35), source.get_pixel(50, 50));
    mark.tool = Tool::Mosaic;
    s.marks.push(mark);
    let image = compose(&ctx, &gpu, texture, source.dimensions(), &s, r).unwrap();
    assert_eq!(image.get_pixel(40, 35), image.get_pixel(41, 36));
    // 选区两边都只与网格相交一小部分。边缘的采样中心也不得落在红色外区。
    let edge = Region {
        x: 8,
        y: 8,
        width: 12,
        height: 12,
    };
    let source2 = RgbaImage::from_fn(40, 40, |x, y| {
        if edge.contains((x.into(), y.into())) {
            image::Rgba([0, 255, 0, 255])
        } else {
            image::Rgba([255, 0, 0, 255])
        }
    });
    let texture2 = Renderer::upload_to(&gpu, &source2).unwrap();
    let mut mosaic = Selection::default();
    mosaic.region = Some(edge);
    mosaic.action(Action::Tool(Tool::Mosaic));
    mosaic.begin(View::new((40, 40), (40, 40), false), (12., 12.));
    mosaic.release();
    let clipped = compose(&ctx, &gpu, texture2, (40, 40), &mosaic, edge).unwrap();
    assert!(clipped.pixels().all(|p| p.0 == [0, 255, 0, 255]));
    let v = View::new(source.dimensions(), source.dimensions(), false);
    for tool in [Tool::Rectangle, Tool::Ellipse] {
        s.marks.clear();
        s.action(Action::Tool(tool));
        s.action(Action::SetColor(5));
        s.action(Action::SetWidth(3));
        for fill in [false, true] {
            if fill {
                s.action(Action::ToggleFill);
            }
            // 第二轮从已有轮廓上叠画，显式请求新图形。
            s.press_new(v, (30., 35.), 1.);
            s.drag(v, (90., 75.));
            s.release();
            let image = compose(&ctx, &gpu, texture, source.dimensions(), &s, r).unwrap();
            let pixel = if fill {
                COLORS[5].to_array()
            } else {
                source.get_pixel(60, 55).0
            };
            assert_eq!(image.get_pixel(50, 40).0, pixel);
            assert_eq!(image.get_pixel(0, 0), source.get_pixel(10, 15));
        }
    }
    // 全屏时主栏位于选区内。相同位置的导出像素仍应来自原图。
    let size = (800, 550);
    let base = RgbaImage::from_pixel(size.0, size.1, image::Rgba([80, 90, 100, 255]));
    let texture = Renderer::upload_to(&gpu, &base).unwrap();
    let mut s = Selection::full(size);
    let v = View::new(size, size, false);
    s.action(Action::Tool(Tool::Ellipse));
    s.begin(v, (80., 60.));
    s.drag(v, (200., 100.));
    s.release();
    let overlay = Overlay::from_size(size, 1., v, &s, Target::Png);
    let preview = render_image(&ctx, &gpu, size, |p| overlay.paint(p, texture)).unwrap();
    let image = compose(&ctx, &gpu, texture, size, &s, s.region.unwrap()).unwrap();
    for (x, y) in [(380, 510), (380, 470)] {
        assert!(overlay.hit((x.into(), y.into())).is_some());
        assert_ne!(preview.get_pixel(x, y), base.get_pixel(x, y));
        assert_eq!(image.get_pixel(x, y), base.get_pixel(x, y));
    }
    // 同一条横向箭头：尾部细、接近箭头处变宽，头部实心且接缝不漏底。
    s.action(Action::Tool(Tool::Arrow));
    s.action(Action::SetWidth(5));
    s.action(Action::SetColor(1));
    s.begin(v, (80., 240.));
    s.drag(v, (590., 240.));
    s.release();
    let image = compose(&ctx, &gpu, texture, size, &s, s.region.unwrap()).unwrap();
    let yellow = COLORS[1].to_array();
    assert_eq!(image.get_pixel(110, 246), base.get_pixel(110, 246));
    assert_eq!(image.get_pixel(470, 246).0, yellow);
    assert_eq!(image.get_pixel(515, 262).0, yellow);
    for x in 100..584 {
        assert_eq!(image.get_pixel(x, 240).0, yellow);
    }

    // 改第一支箭头的端点，再修改文字。撤销文字后不回退箭头，不把蓝色控制点写进 PNG。
    s.action(Action::Tool(Tool::Text));
    s.begin(v, (40., 305.));
    s.append_text("SnapKit");
    s.commit_text();
    s.action(Action::Tool(Tool::Select));
    s.begin(v, (300., 240.));
    s.release();
    s.begin(v, (590., 240.));
    s.drag(v, (650., 240.));
    s.release();
    let ctx = fonts::context();
    fonts::prepare(&ctx, &s);
    let overlay = Overlay::from_size(size, 1., v, &s, Target::Png);
    let preview = render_image(&ctx, &gpu, size, |p| overlay.paint(p, texture)).unwrap();
    let edited = compose(&ctx, &gpu, texture, size, &s, s.region.unwrap()).unwrap();
    assert_ne!(preview.get_pixel(650, 240), edited.get_pixel(650, 240));
    assert_eq!(edited.get_pixel(650, 240), base.get_pixel(650, 240));
    assert_eq!(edited.get_pixel(610, 240).0, yellow);
    for _ in 0..2 {
        s.begin(v, (65., 315.));
        s.release();
    }
    assert!(s.editing_text());
    s.append_text(" 2");
    s.commit_text();
    assert_ne!(
        compose(&ctx, &gpu, texture, size, &s, s.region.unwrap()).unwrap(),
        edited
    );
    s.action(Action::Undo);
    assert_eq!(
        compose(&ctx, &gpu, texture, size, &s, s.region.unwrap()).unwrap(),
        edited
    );

    // 从矩形露出的部分重编下层文字。编辑中和提交后的遮挡关系要完全一致。
    let mut layered = Selection::full(size);
    layered.action(Action::Tool(Tool::Text));
    layered.action(Action::SetFontSize(32));
    layered.begin(v, (40., 100.));
    layered.append_text("SnapKit ABCD");
    layered.commit_text();
    layered.action(Action::Tool(Tool::Rectangle));
    layered.action(Action::SetColor(2));
    layered.action(Action::ToggleFill);
    layered.begin(v, (80., 60.));
    layered.drag(v, (370., 210.));
    layered.release();
    let before = compose(&ctx, &gpu, texture, size, &layered, layered.region.unwrap()).unwrap();
    for _ in 0..2 {
        layered.begin(v, (52., 112.));
        layered.release();
    }
    assert!(layered.editing_text());
    layered.append_text(" EFG");
    let overlay = Overlay::from_size(size, 1., v, &layered, Target::Png);
    let preview = render_image(&ctx, &gpu, size, |p| overlay.paint(p, texture)).unwrap();
    layered.commit_text();
    let after = compose(&ctx, &gpu, texture, size, &layered, layered.region.unwrap()).unwrap();
    for y in 85..155 {
        for x in 85..350 {
            assert_eq!(before.get_pixel(x, y), preview.get_pixel(x, y));
            assert_eq!(after.get_pixel(x, y), preview.get_pixel(x, y));
        }
    }

    // 用同一段中英混排文本比较预览和实际导出，避开工具栏及选区边界。
    let ctx = fonts::context();
    let mut ink = Vec::new();
    for bold in [false, true] {
        let mut text = Selection::full(size);
        text.action(Action::Tool(Tool::Text));
        text.action(Action::SetFontSize(32));
        text.action(Action::SetColor(3));
        if bold {
            text.action(Action::ToggleBold);
        }
        text.begin(v, (60., 100.));
        text.append_text("中文加粗 SnapKit 123");
        text.commit_text();
        fonts::prepare(&ctx, &text);
        let overlay = Overlay::from_size(size, 1., v, &text, Target::Png);
        let preview = render_image(&ctx, &gpu, size, |p| overlay.paint(p, texture)).unwrap();
        let image = compose(&ctx, &gpu, texture, size, &text, text.region.unwrap()).unwrap();
        let mut count = 0;
        for y in 90..170 {
            for x in 40..550 {
                assert_eq!(image.get_pixel(x, y), preview.get_pixel(x, y));
                count += usize::from(image.get_pixel(x, y)[0] > 140);
            }
        }
        assert!(count > 100);
        ink.push(count);
    }
    let real_bold = ctx.fonts(|f| f.definitions().font_data.contains_key("snapkit-latin-bold"));
    if real_bold {
        assert!(ink[1] > ink[0], "常规/粗体着色像素：{ink:?}");
    }
}
