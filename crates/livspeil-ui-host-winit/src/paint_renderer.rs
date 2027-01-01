// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! [`PaintRenderer`]: the standard [`SceneRenderer`] (feature `widgets`).
//! Scenes go through the `livspeil-ui-paint` bridge (display list plus
//! glyph atlas uploads) into a `livspeil-ui-render` GPU renderer.

use livspeil_ui_core::{App, Scene};
use livspeil_ui_paint::PaintBridge;
use livspeil_ui_render as render;
use livspeil_ui_theme::Theme;

use std::time::Instant;

use crate::{HostError, Pictures, RenderTarget, RenderTimings, SceneRenderer};

/// Observer of blur path changes.
type BlurObserver = Box<dyn FnMut(&render::BlurPath)>;

/// Draws scenes with the paint bridge: each scene becomes a display list
/// plus glyph atlas uploads, applied to the GPU renderer before the frame.
///
/// - The GPU renderer is (re)built for the surface format; a new renderer
///   has no atlas texture, so the whole glyph atlas is uploaded again.
/// - Backdrop blur samples what was drawn so far. A surface that can be
///   sampled (Vulkan) is drawn into directly; a render-only one (Metal
///   drawables) goes through an internal texture and a blit
///   ([`BlurPath`](crate::BlurPath)). When blur cannot run at all (the device rejected the
///   blur pipelines, or the surface is not renderable), every backdrop
///   becomes an opaque quad of its own colour, one warning is logged with
///   the reason, and [`PaintRenderer::on_blur_path`] observers are told
///   (decision D63).
///
/// Give the app the bridge's text measurer
/// (`app.set_text_measurer(renderer.bridge().text.measurer())`) so labels
/// are shaped once for layout and painting.
pub struct PaintRenderer {
    bridge: PaintBridge,
    clear: render::Color,
    renderer: Option<(wgpu::TextureFormat, render::Renderer)>,
    blur_path: Option<render::BlurPath>,
    on_blur_path: Option<BlurObserver>,
    list: render::DisplayList,
    frame: render::Frame,
    timings: RenderTimings,
    gpu_timing: bool,
}

impl std::fmt::Debug for PaintRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PaintRenderer")
            .field("clear", &self.clear)
            .field("format", &self.renderer.as_ref().map(|(f, _)| *f))
            .field("blur_path", &self.blur_path)
            .finish_non_exhaustive()
    }
}

impl PaintRenderer {
    /// A renderer drawing through `bridge`, clearing each frame to `clear`.
    #[must_use]
    pub fn new(bridge: PaintBridge, clear: render::Color) -> Self {
        PaintRenderer {
            bridge,
            clear,
            renderer: None,
            blur_path: None,
            on_blur_path: None,
            list: render::DisplayList::new(),
            frame: render::Frame::new(render::FrameOptions {
                width: 1,
                height: 1,
                scale: 1.0,
                clear,
            }),
            timings: RenderTimings::default(),
            gpu_timing: false,
        }
    }

    /// Call `f` with the blur path whenever it is first known or changes
    /// (the first frame, a new surface format). The gallery uses this to
    /// show a note on its Materials page when blur is in fallback.
    pub fn on_blur_path(&mut self, f: impl FnMut(&render::BlurPath) + 'static) {
        self.on_blur_path = Some(Box::new(f));
    }

    /// The blur path chosen for the last frame (`None` before the first).
    #[must_use]
    pub fn blur_path(&self) -> Option<&render::BlurPath> {
        self.blur_path.as_ref()
    }

    /// A renderer clearing to the theme's `surface.0`.
    #[must_use]
    pub fn for_theme(bridge: PaintBridge, theme: &Theme) -> Self {
        Self::new(bridge, clear_color(theme))
    }

    /// Install the bridge's text measurer into `app` (shared shaping cache).
    pub fn install_measurer(&self, app: &mut App) {
        app.set_text_measurer(self.bridge.text.measurer());
    }

    /// The paint bridge.
    #[must_use]
    pub fn bridge(&self) -> &PaintBridge {
        &self.bridge
    }

    /// The clear color.
    #[must_use]
    pub fn clear(&self) -> render::Color {
        self.clear
    }

    /// Change the clear color.
    pub fn set_clear(&mut self, clear: render::Color) {
        self.clear = clear;
    }
}

/// The theme's `surface.0` as a render color.
#[must_use]
pub fn clear_color(theme: &Theme) -> render::Color {
    let bg = theme.colors().surface[0];
    render::Color::oklab(bg.l, bg.a, bg.b).with_alpha(bg.alpha)
}

/// Give every text run one more logical pixel of width.
///
/// Layout rounds element sizes to whole pixels, so a label measured at
/// 65.8 px can get a 65 px box; the paint bridge wraps text whose natural
/// width exceeds its box by more than half a pixel, which would break such
/// a label (text fields lay out their text at its measured width) onto two
/// lines. One extra pixel absorbs the rounding; text given a real width
/// (paragraphs) still wraps where it should. [`PaintRenderer`] gets the
/// same effect without copying the scene from
/// `TextContext::width_slack`; this function is for other renderers.
pub fn widen_text_runs(scene: &Scene) -> std::borrow::Cow<'_, Scene> {
    use livspeil_ui_core::PaintCmd;
    if !scene
        .commands
        .iter()
        .any(|c| matches!(c, PaintCmd::Text(t) if t.rect.width > 0.0))
    {
        return std::borrow::Cow::Borrowed(scene);
    }
    let mut s = scene.clone();
    for c in &mut s.commands {
        if let PaintCmd::Text(t) = c
            && t.rect.width > 0.0
        {
            t.rect.width += 1.0;
        }
    }
    std::borrow::Cow::Owned(s)
}

fn renderer_error(e: impl std::error::Error + Send + Sync + 'static) -> HostError {
    HostError::Renderer(Box::new(e))
}

/// Replace every backdrop with an opaque quad of its own colour (blur
/// unavailable; what T0 and "Reduce transparency" look like).
pub fn without_backdrops(list: &mut render::DisplayList) {
    list.without_backdrops();
}

impl SceneRenderer for PaintRenderer {
    fn render(
        &mut self,
        gpu: &render::GpuContext,
        target: &RenderTarget<'_>,
        scene: &Scene,
    ) -> Result<(), HostError> {
        self.render_with_surfaces(gpu, target, scene, &mut |_| None)
    }

    fn render_with_surfaces(
        &mut self,
        gpu: &render::GpuContext,
        target: &RenderTarget<'_>,
        scene: &Scene,
        pictures: &mut Pictures<'_>,
    ) -> Result<(), HostError> {
        self.draw(gpu, target, scene, pictures, None)
    }

    /// Damage becomes scissors in physical pixels (rounded out), and the
    /// frame starts with an opaque cover of the clear colour instead of a
    /// clear. A clear colour that is not opaque draws whole (a cover
    /// would not show what is under the window).
    fn render_damaged(
        &mut self,
        gpu: &render::GpuContext,
        target: &RenderTarget<'_>,
        scene: &Scene,
        pictures: &mut Pictures<'_>,
        damage: &livspeil_ui_core::Damage,
    ) -> Result<(), HostError> {
        let rects = match damage {
            livspeil_ui_core::Damage::Rects(r) if self.clear.alpha >= 1.0 => r,
            _ => return self.draw(gpu, target, scene, pictures, None),
        };
        if rects.is_empty() {
            return Ok(());
        }
        let s = target.scale;
        let (w, h) = target.size_px;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let px = |v: f32, max: u32| (v.max(0.0) as u32).min(max);
        let scissors: Vec<[u32; 4]> = rects
            .iter()
            .map(|r| {
                [
                    px((r.x * s).floor(), w),
                    px((r.y * s).floor(), h),
                    px((r.right() * s).ceil(), w),
                    px((r.bottom() * s).ceil(), h),
                ]
            })
            .collect();
        self.draw(gpu, target, scene, pictures, Some(&scissors))
    }

    fn set_gpu_timing(&mut self, on: bool) {
        self.gpu_timing = on;
    }

    fn take_timings(&mut self) -> RenderTimings {
        std::mem::take(&mut self.timings)
    }
}

impl PaintRenderer {
    /// Draw `scene`: whole, or only inside `scissors` over what `target`
    /// shows.
    fn draw(
        &mut self,
        gpu: &render::GpuContext,
        target: &RenderTarget<'_>,
        scene: &Scene,
        pictures: &mut Pictures<'_>,
        scissors: Option<&[[u32; 4]]>,
    ) -> Result<(), HostError> {
        if self.renderer.as_ref().map(|(f, _)| *f) != Some(target.format) {
            self.renderer = Some((
                target.format,
                render::Renderer::new(&gpu.device, target.format),
            ));
            // A new renderer has no atlas texture: upload everything again.
            // The atlas grows no larger than the device's textures.
            self.bridge
                .text
                .set_max_atlas_size(gpu.device.limits().max_texture_dimension_2d);
            self.bridge.text.clear_atlas();
        }
        let Some((_, renderer)) = &mut self.renderer else {
            return Ok(());
        };
        // Buffers are reused frame to frame (the list and the encoded
        // instances are megabytes in a busy scene).
        let t0 = Instant::now();
        self.list.items.clear();
        self.bridge.text.width_slack = 1.0;
        let updates = self
            .bridge
            .paint_scene(scene, target.scale, &mut self.list)
            .map_err(renderer_error)?;
        let path = renderer.blur_path(target.usage);
        if self.blur_path.as_ref() != Some(&path) {
            match &path {
                render::BlurPath::Direct => {
                    log::info!("backdrop blur: direct (surface is sampled)")
                }
                render::BlurPath::Offscreen => log::info!(
                    "backdrop blur: through an offscreen texture (the surface cannot be sampled, usage {:?})",
                    target.usage
                ),
                render::BlurPath::Fallback(why) => log::warn!(
                    "backdrop blur disabled, drawing plain opaque colours instead: {why}"
                ),
            }
            if let Some(f) = &mut self.on_blur_path {
                f(&path);
            }
            self.blur_path = Some(path.clone());
        }
        if matches!(path, render::BlurPath::Fallback(_)) {
            self.list.without_backdrops();
        }
        if scissors.is_some() {
            #[allow(clippy::cast_precision_loss)]
            let (w, h) = (
                target.size_px.0 as f32 / target.scale,
                target.size_px.1 as f32 / target.scale,
            );
            self.list.cover(w, h, self.clear);
        }
        renderer.set_timing(&gpu.device, &gpu.queue, self.gpu_timing);
        renderer.update_atlases(&gpu.device, &gpu.queue, &updates)?;
        let t1 = Instant::now();
        render::encode_into(
            &self.list,
            render::FrameOptions {
                width: target.size_px.0,
                height: target.size_px.1,
                scale: target.scale,
                clear: self.clear,
            },
            &mut self.frame,
        )?;
        let t2 = Instant::now();
        // Drawn before the frame that shows them; their time is their own.
        let views: Vec<_> = self
            .frame
            .surfaces()
            .filter_map(|request| Some((request.id, pictures(request)?)))
            .collect();
        renderer.set_surfaces(&gpu.device, views);
        let t3 = Instant::now();
        match scissors {
            Some(scissors) => renderer.render_damaged(
                &gpu.device,
                &gpu.queue,
                &self.frame,
                target.texture,
                scissors,
            )?,
            None => renderer.render(&gpu.device, &gpu.queue, &self.frame, target.texture)?,
        }
        self.timings = RenderTimings {
            paint: t1 - t0,
            encode: t2 - t1,
            submit: t3.elapsed(),
            items: self.list.items.len(),
            instances: self.frame.instances.len(),
            draw_calls: self.frame.draw_calls(),
            upload_bytes: self.frame.instance_byte_len(),
            gpu: renderer.gpu_time(),
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backdrops_become_opaque_quads() {
        let mut list = render::DisplayList::new();
        let tint = render::Color::oklab(0.5, 0.0, 0.0).with_alpha(0.5);
        let rect = render::Rect {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
        };
        list.push(
            0,
            render::Primitive::Backdrop(render::Backdrop::new(rect, 8.0, tint)),
        );
        without_backdrops(&mut list);
        match &list.items[0].primitive {
            render::Primitive::Quad(q) => {
                assert_eq!(q.fill, render::Quad::new(rect, tint.with_alpha(1.0)).fill);
            }
            other => panic!("expected a quad, got {other:?}"),
        }
    }

    #[test]
    fn clear_follows_theme() {
        let theme = Theme::default();
        let c = clear_color(&theme);
        assert_eq!(
            c,
            PaintRenderer::for_theme(
                PaintBridge::new(livspeil_ui_paint::FontSystem::test()),
                &theme
            )
            .clear()
        );
    }

    #[test]
    fn a_surface_is_asked_for_at_its_size_and_shown() {
        use livspeil_ui_core::{PaintCmd, SurfaceId, SurfaceRun, div};
        use livspeil_ui_layout::{Corners, Rect};

        let gpu = match render::GpuContext::headless() {
            Ok(gpu) => gpu,
            Err(e) => {
                eprintln!("SKIPPING GPU test: {e}");
                return;
            }
        };
        // An element to paint it.
        let mut app = App::new();
        struct One;
        impl livspeil_ui_core::Render for One {
            fn render(
                &mut self,
                _: &mut livspeil_ui_core::ViewContext<'_, Self>,
            ) -> livspeil_ui_core::Element {
                div().size(20.0, 20.0).surface(SurfaceId(3))
            }
        }
        let view = app.new_view(One);
        app.set_root(view);
        app.set_viewport(livspeil_ui_layout::Size::new(32.0, 32.0));
        let scene = app.draw_frame(0.0).scene;
        assert!(scene.commands.iter().any(|c| matches!(
            c,
            PaintCmd::Surface(SurfaceRun { surface: SurfaceId(3), rect, radii, .. })
                if *rect == Rect::new(0.0, 0.0, 20.0, 20.0) && *radii == Corners::default()
        )));

        let size = wgpu::Extent3d {
            width: 64,
            height: 64,
            depth_or_array_layers: 1,
        };
        let texture = |usage| {
            gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage,
                view_formats: &[],
            })
        };
        let target = texture(
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
        let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());
        // The source's picture: cleared to green.
        let picture =
            texture(wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING)
                .create_view(&wgpu::TextureViewDescriptor::default());
        let mut asked = Vec::new();
        let mut pictures = |request: render::SurfaceRequest| {
            asked.push(request);
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &picture,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::GREEN),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            }));
            gpu.queue.submit([encoder.finish()]);
            Some(picture.clone().into())
        };
        let mut renderer = PaintRenderer::new(
            PaintBridge::new(livspeil_ui_paint::FontSystem::test()),
            render::Color::BLACK,
        );
        renderer
            .render_with_surfaces(
                &gpu,
                &RenderTarget {
                    texture: &target,
                    view: &target_view,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: target.usage(),
                    size_px: (64, 64),
                    scale: 2.0,
                },
                &scene,
                &mut pictures,
            )
            .unwrap();
        assert_eq!(
            asked,
            [render::SurfaceRequest {
                id: 3,
                width: 40,
                height: 40
            }]
        );
        let image = gpu.read_texture(&target, 64, 64).unwrap();
        assert_eq!(image.pixel(20, 20), Some([0, 255, 0, 255]));
        assert_eq!(image.pixel(50, 50), Some([0, 0, 0, 255]));
    }
}
