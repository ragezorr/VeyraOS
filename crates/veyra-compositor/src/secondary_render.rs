//! Independent secondary scanout scene. The primary desktop retains its
//! existing shell/material pipeline; a secondary paints its own centered
//! wallpaper and the local viewport of the shared global window stack.
//! Never call this path for protected session or modal frames.
use crate::{
    native_cursor::CursorAtlas,
    state::State,
    window_motion::{self as windows, ExternalHeaders, SceneElement},
};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{AsRenderElements, surface::WaylandSurfaceRenderElement},
            gles::{GlesRenderer, GlesTarget, GlesTexture},
            utils::draw_render_elements,
            Color32F, Frame, ImportMem, Renderer, Texture,
        },
    },
    utils::{Buffer, Logical, Physical, Point, Rectangle, Size, Transform},
};
use std::error::Error;
use tiny_skia::Pixmap;
use winit::window::CursorIcon;

/// A cache for one renderer context only, deliberately independent of the
/// primary shell layers and their damage history.
pub(crate) struct SecondaryRender {
    wallpapers: [Option<GlesTexture>; 2],
    headers: ExternalHeaders,
    cursor: CursorAtlas,
}

impl Default for SecondaryRender {
    fn default() -> Self {
        Self {
            wallpapers: Default::default(),
            headers: ExternalHeaders::new(),
            cursor: CursorAtlas::default(),
        }
    }
}

fn cover_source(
    original: Size<i32, Buffer>,
    target: Size<i32, Physical>,
) -> Rectangle<f64, Buffer> {
    let original = original.to_f64();
    let ratio = (f64::from(target.w) / original.w).max(f64::from(target.h) / original.h);
    let visible = Size::from((f64::from(target.w) / ratio, f64::from(target.h) / ratio));
    Rectangle::new(
        ((original.w - visible.w) / 2., (original.h - visible.h) / 2.).into(),
        visible,
    )
}

impl SecondaryRender {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw(
        &mut self,
        renderer: &mut GlesRenderer,
        target: &mut GlesTarget<'_>,
        state: &State,
        origin: Point<i32, Logical>,
        size: Size<i32, Physical>,
        scale: f64,
        transform: Transform,
        cursor: CursorIcon,
    ) -> Result<(), Box<dyn Error>> {
        // A caller choosing the wrong route must not sample a client's tree
        // while a secure frame ought to replace it. Leave hiding/blanking and
        // retirement of all scanouts to the backend's existing secure path.
        if state.session_screen() != veyra_shell::SessionScreen::Desktop
            || state.power_dialog_view().is_some()
        {
            return Err("Independent window scene forbidden during secure or power modal presentation".into());
        }
        if size.w <= 0 || size.h <= 0 || !scale.is_finite() || scale <= 0. {
            return Err("Invalid secondary output geometry".into());
        }
        let logical: Size<i32, Logical> = (
            (f64::from(size.w) / scale).round() as i32,
            (f64::from(size.h) / scale).round() as i32,
        ).into();
        if logical.w <= 0 || logical.h <= 0 {
            return Err("Empty secondary output geometry".into());
        }
        let viewport = Rectangle::new(origin, logical);
        let selected = veyra_ui::theme::load()
            .ok().flatten().unwrap_or(veyra_ui::theme::ThemeChoice::Auto);
        let dark = veyra_ui::theme::is_dark(selected);
        let slot = &mut self.wallpapers[usize::from(dark)];
        if slot.is_none() {
            let png: &[u8] = if dark {
                include_bytes!("../../../design/reference/v41/wallpaper-dark.png")
            } else {
                include_bytes!("../../../design/reference/v41/wallpaper-light.png")
            };
            let image = Pixmap::decode_png(png)?;
            *slot = Some(renderer.import_memory(
                image.data(), Fourcc::Abgr8888,
                (image.width() as i32, image.height() as i32).into(), false,
            )?);
        }
        let wallpaper = slot.as_ref().ok_or("Missing secondary wallpaper")?;
        self.headers.prune(&state.tiles);
        let mut elements: Vec<SceneElement> = Vec::new();
        for tile in state.tiles.iter().rev().filter(|tile| state.tile_visible_on_output(tile, origin)) {
            // Include popup and subsurface bounds. SSD chrome can intersect
            // the display even when the client body does not.
            let decoration = state.external_decoration(tile);
            let mut bbox = tile.window.bbox_with_popups();
            bbox.loc += tile.pos;
            if bbox.intersection(viewport).is_none()
                && decoration.as_ref().is_none_or(|d| d.bounds.intersection(viewport).is_none())
            {
                continue;
            }
            let mut local = tile.clone();
            local.pos -= origin;
            if let Some(mut decoration) = decoration {
                decoration.bounds.loc -= origin;
                if let Some(header) = self.headers.element(
                    renderer, &tile.window, &decoration, scale, dark,
                ) {
                    windows::external_tile(renderer, &local, scale, header, &mut elements);
                    continue;
                }
            }
            let normal: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                local.window.render_elements(
                    renderer,
                    local.pos.to_physical_precise_round(scale),
                    scale.into(),
                    1.,
                );
            elements.extend(normal.into_iter().map(windows::ordinary).map(SceneElement::from));
        }
        // A cursor has one owning viewport. CursorAtlas additionally clips
        // the icon to that viewport's scanout target.
        let pointer = state.pointer_screen_position();
        let pointer_here = viewport.to_f64().contains(pointer);
        if pointer_here {
            self.cursor.prepare(renderer, scale, cursor)?;
        }
        let mut frame = renderer.render(target, size, transform)?;
        let damage = Rectangle::from_size(size);
        frame.clear(Color32F::new(0.065, 0.081, 0.12, 1.0), &[damage])?;
        Frame::render_texture_from_to(
            &mut frame, wallpaper, cover_source(wallpaper.size(), size), damage,
            &[damage], &[], Transform::Normal, 1.0,
        )?;
        draw_render_elements(&mut frame, scale, &elements, &[damage])?;
        if pointer_here {
            self.cursor.draw(
                &mut frame, pointer - origin.to_f64(), scale, size, cursor,
            )?;
        }
        frame.finish()?.wait()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wallpaper_is_center_cropped_not_stretched_for_different_output_ratios() {
        let original = (1920, 1080).into();
        let wide = cover_source(original, (1920, 720).into());
        assert_eq!(wide.loc, (0., 180.).into());
        assert_eq!(wide.size, (1920., 720.).into());
        let portrait = cover_source(original, (540, 1080).into());
        assert_eq!(portrait.loc, (690., 0.).into());
        assert_eq!(portrait.size, (540., 1080.).into());
    }
}
