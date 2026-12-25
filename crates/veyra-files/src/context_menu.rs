//! Files context menu presentation. All optical sampling stays inside the
//! application buffer: there is no attempt to read another client's pixels.
use std::hash::{DefaultHasher, Hash, Hasher};
use veyra_shell::{
    ControlGlassTile, FileContextMenuItem, FileContextMenuKind, FileContextMenuPaint,
    FileContextMenuRights, Layer, Layout, Rect, file_context_menu_optics,
    files_context_menu_bounds, files_context_menu_hit_with_rights, files_context_menu_patch,
    render_files_context_menu,
};
use veyra_ui::{Fonts, Pixmap};

#[derive(Clone, Copy)]
pub struct FileContext {
    pub kind: FileContextMenuKind,
    pub clipboard_enabled: bool,
    pub move_enabled: bool,
    pub trash_enabled: bool,
    pub multi_selection: bool,
    pub batch_copy: bool,
    pub batch_rename_enabled: bool,
    pub recursive_search_enabled: bool,
    pub empty_trash_enabled: bool,
    pub tags_enabled: bool,
    pub open_with_enabled:bool,
    pub tag_mask:u8,
    pub tag_mixed_mask:u8,
    pub favorite_enabled: bool,
    pub anchor: (f64, f64),
    pub hovered: Option<FileContextMenuItem>,
    pub pressed: Option<FileContextMenuItem>,
}

impl FileContext {
    pub fn bounds(self, size: (u32, u32)) -> Option<Rect> {
        files_context_menu_bounds(
            &Layout::new(size.0, size.1),
            self.kind,
            self.anchor.0,
            self.anchor.1,
        )
    }

    pub fn hit(self, size: (u32, u32), point: (f64, f64)) -> Option<FileContextMenuItem> {
        files_context_menu_hit_with_rights(
            &Layout::new(size.0, size.1),
            self.kind,
            self.anchor,
            point,
            FileContextMenuRights {
                clipboard_enabled: self.clipboard_enabled,
                move_enabled: self.move_enabled,
                trash_enabled: self.trash_enabled,
                multi_selection: self.multi_selection,
                batch_copy: self.batch_copy,
                batch_rename_enabled: self.batch_rename_enabled,
                recursive_search_enabled: self.recursive_search_enabled,
                empty_trash_enabled: self.empty_trash_enabled,
                tags_enabled: self.tags_enabled,
                open_with_enabled:self.open_with_enabled,
                favorite_enabled: self.favorite_enabled,
            },
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Crop {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

#[derive(Default)]
pub struct ContextBackdrop {
    key: Option<u64>,
    blurred_rgb: Vec<u8>,
}

fn box_radii(sigma: f32) -> [usize; 3] {
    // Three running box filters approximate a Gaussian of the CSS sigma.
    // Enforce odd widths; their variances add in a separable blur.
    let mut small = (4. * sigma * sigma + 1.).sqrt().floor() as usize;
    if small & 1 == 0 {
        small = small.saturating_sub(1);
    }
    let r = small / 2;
    let a = (r * (r + 1)) as f32 / 3.;
    let b = ((r + 1) * (r + 2)) as f32 / 3.;
    let large = ((sigma * sigma - 3. * a) / (b - a)).round().clamp(0., 3.) as usize;
    std::array::from_fn(|i| r + usize::from(i < large))
}

fn aperture(tile: ControlGlassTile, scale: u32, w: usize, h: usize) -> Option<Crop> {
    let scale = scale as f32;
    let x = (tile.x * scale).floor() as usize;
    let y = (tile.y * scale).floor() as usize;
    let x1 = ((tile.x + tile.width) * scale).ceil() as usize;
    let y1 = ((tile.y + tile.height) * scale).ceil() as usize;
    (x1 > x && y1 > y && x1 <= w && y1 <= h).then_some(Crop {
        x,
        y,
        w: x1.saturating_sub(x),
        h: y1.saturating_sub(y),
    })
}

fn padded(r: Crop, pad: usize, width: usize, height: usize) -> Crop {
    let x = r.x.saturating_sub(pad);
    let y = r.y.saturating_sub(pad);
    Crop {
        x,
        y,
        w: (r.x + r.w + pad).min(width) - x,
        h: (r.y + r.h + pad).min(height) - y,
    }
}

fn copied_pixel(src: &[u8], width: usize, height: usize, x: usize, y: usize) -> [u8; 3] {
    let i = (y * width + x) * 4;
    if src[i + 3] == 255 {
        return [src[i], src[i + 1], src[i + 2]];
    }
    // Rounded window corners are transparent. Extend the nearest opaque
    // client color instead of admitting the zeroed pixels as a black halo.
    let pad_x = 16.min(width / 2);
    let pad_y = 16.min(height / 2);
    let sx = x.clamp(pad_x, width.saturating_sub(pad_x + 1).max(pad_x));
    let sy = y.clamp(pad_y, height.saturating_sub(pad_y + 1).max(pad_y));
    let j = (sy * width + sx) * 4;
    [src[j], src[j + 1], src[j + 2]]
}

impl ContextBackdrop {
    fn prepare(&mut self, image: &Pixmap, crop: Crop, radii: [usize; 3]) {
        let w = image.width() as usize;
        let h = image.height() as usize;
        let bytes = image.data();
        let mut hasher = DefaultHasher::new();
        (crop, w, h, radii).hash(&mut hasher);
        // Hash the complete dependency of the regional blur, including
        // corner extension. Hover-only edits do not change this source.
        let extra = padded(crop, 16, w, h);
        for y in extra.y..extra.y + extra.h {
            bytes[(y * w + extra.x) * 4..(y * w + extra.x + extra.w) * 4].hash(&mut hasher);
        }
        let key = hasher.finish();
        if self.key == Some(key) {
            return;
        }
        let n = crop.w * crop.h * 3;
        self.blurred_rgb.resize(n, 0);
        for y in 0..crop.h {
            for x in 0..crop.w {
                let i = (y * crop.w + x) * 3;
                self.blurred_rgb[i..i + 3].copy_from_slice(&copied_pixel(
                    bytes,
                    w,
                    h,
                    crop.x + x,
                    crop.y + y,
                ));
            }
        }
        let mut scratch = vec![0; n];
        for radius in radii {
            crate::view::blur_pass(
                &self.blurred_rgb,
                &mut scratch,
                crop.w,
                crop.h,
                radius,
                false,
            );
            crate::view::blur_pass(
                &scratch,
                &mut self.blurred_rgb,
                crop.w,
                crop.h,
                radius,
                true,
            );
        }
        self.key = Some(key);
    }
}

fn mask(tile: ControlGlassTile, x: usize, y: usize, scale: u32) -> f32 {
    let k = scale as f32;
    let hx = tile.width * 0.5;
    let hy = tile.height * 0.5;
    let radius = tile.radius.min(hx).min(hy);
    let dx = ((x as f32 + 0.5) / k - tile.x - hx).abs() - (hx - radius);
    let dy = ((y as f32 + 0.5) / k - tile.y - hy).abs() - (hy - radius);
    let signed = dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.) - radius;
    (0.5 - signed * k).clamp(0., 1.)
}

fn over_window(image: &mut Pixmap, layer: &Layer, scale: u32) {
    let w = image.width() as i32;
    let h = image.height() as i32;
    let sx = layer.x * scale as i32;
    let sy = layer.y * scale as i32;
    let sw = layer.pixmap.width() as i32;
    let sh = layer.pixmap.height() as i32;
    for y in sy.max(0)..(sy + sh).min(h) {
        for x in sx.max(0)..(sx + sw).min(w) {
            let src = ((y - sy) * sw + x - sx) as usize * 4;
            let out = (y * w + x) as usize * 4;
            let rgba = &layer.pixmap.data()[src..src + 4];
            let old = &mut image.data_mut()[out..out + 4];
            let alpha = u32::from(old[3]);
            let inv = 255 - u32::from(rgba[3]);
            for c in 0..3 {
                old[c] = ((u32::from(rgba[c]) * alpha + u32::from(old[c]) * inv + 127) / 255) as u8;
            }
        }
    }
}

pub(crate) fn blur_menu_surface(image:&mut Pixmap,tile:ControlGlassTile,scale:u32,dark:bool,cache:&mut ContextBackdrop)->bool {
    let (w,h)=(image.width() as usize,image.height() as usize);
    let Some(rect)=aperture(tile,scale,w,h) else{return false};
    let optics = file_context_menu_optics(dark);
    let radii = box_radii(optics.blur_px * scale as f32);
    let crop = padded(rect, radii.iter().sum(), w, h);
    cache.prepare(image, crop, radii);
    for y in rect.y..rect.y + rect.h {
        for x in rect.x..rect.x + rect.w {
            let amount = mask(tile, x, y, scale);
            if amount <= 0. {
                continue;
            }
            let i = ((y - crop.y) * crop.w + x - crop.x) * 3;
            let color = &cache.blurred_rgb[i..i + 3];
            let luma = 0.213 * f32::from(color[0])
                + 0.715 * f32::from(color[1])
                + 0.072 * f32::from(color[2]);
            let old = &mut image.data_mut()[(y * w + x) * 4..][..4];
            let alpha = f32::from(old[3]) / 255.;
            for c in 0..3 {
                let adjusted = ((luma + (f32::from(color[c]) - luma) * optics.saturation)
                    * optics.brightness)
                    .clamp(0., 255.)
                    * alpha;
                old[c] =
                    (f32::from(old[c]) + (adjusted - f32::from(old[c])) * amount).round() as u8;
            }
        }
    }
    true
}

pub fn render(
    image: &mut Pixmap,
    size: (u32, u32),
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    menu: FileContext,
    cache: &mut ContextBackdrop,
) {
    let layout = Layout::new(size.0, size.1);
    let (w, h) = (image.width() as usize, image.height() as usize);
    let patch = files_context_menu_patch(&layout, menu.kind, menu.anchor.0, menu.anchor.1);
    let region = patch.and_then(|tile| aperture(tile, scale, w, h).map(|rect| (tile, rect)));
    let Some(layer) = render_files_context_menu(
        &layout,
        menu.anchor,
        scale,
        dark,
        fonts,
        menu.kind,
        FileContextMenuPaint {
            hovered: menu.hovered,
            live_backdrop: region.is_some(),
            clipboard_enabled: menu.clipboard_enabled,
            move_enabled: menu.move_enabled,
            trash_enabled: menu.trash_enabled,
            multi_selection: menu.multi_selection,
            batch_copy: menu.batch_copy,
            batch_rename_enabled: menu.batch_rename_enabled,
            recursive_search_enabled: menu.recursive_search_enabled,
            empty_trash_enabled: menu.empty_trash_enabled,
            tags_enabled: menu.tags_enabled,
            open_with_enabled:menu.open_with_enabled,
            tag_mask:menu.tag_mask,
            tag_mixed_mask:menu.tag_mixed_mask,
            favorite_enabled: menu.favorite_enabled,
        },
    ) else {
        return;
    };
    if let Some((tile,_)) = region {
        blur_menu_surface(image,tile,scale,dark,cache);
    }
    over_window(image, &layer, scale);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaussian_approximation_has_css_variance_for_both_themes() {
        for dark in [false, true] {
            for scale in [1, 2, 3] {
                let sigma = file_context_menu_optics(dark).blur_px * scale as f32;
                let sum = box_radii(sigma)
                    .iter()
                    .map(|&r| (r * (r + 1)) as f32 / 3.)
                    .sum::<f32>();
                assert!((sum.sqrt() / sigma - 1.).abs() < 0.02, "{sigma} {sum}");
            }
        }
    }

    #[test]
    fn real_background_is_filtered_only_inside_the_card_and_reused() {
        let Ok(fonts) = Fonts::load() else { return };
        let size = (540, 340);
        let mut original = Pixmap::new(size.0, size.1).unwrap();
        for (i, px) in original.data_mut().chunks_exact_mut(4).enumerate() {
            let c = if i % (size.0 as usize) < 200 { 10 } else { 235 };
            px.copy_from_slice(&[c, c, c, 255]);
        }
        let mut frame = original.clone();
        let mut cache = ContextBackdrop::default();
        let mut context = FileContext {
            kind: FileContextMenuKind::File,
            clipboard_enabled: false,
            move_enabled: false,
            trash_enabled: false,
            multi_selection: false,
            batch_copy: false,
            batch_rename_enabled: false,
            recursive_search_enabled: false,
            empty_trash_enabled: false,
            tags_enabled: false,
            open_with_enabled:false,
            tag_mask:0,tag_mixed_mask:0,
            favorite_enabled: false,
            anchor: (155., 130.),
            hovered: None,
            pressed: None,
        };
        render(&mut frame, size, 1, true, &fonts, context, &mut cache);
        let at = |p: &Pixmap, x, y| p.pixel(x, y).unwrap().red();
        assert_eq!(at(&frame, 50, 150), at(&original, 50, 150));
        let sample_y=(context.bounds(size).unwrap().y+49) as u32; // empty padding under Preview
        assert!(at(&frame, 199, sample_y).abs_diff(at(&frame, 200, sample_y)) < 25);
        let key = cache.key.unwrap();
        let start = cache.blurred_rgb.as_ptr();
        context.hovered = Some(FileContextMenuItem::Preview);
        render(&mut original, size, 1, true, &fonts, context, &mut cache);
        assert_eq!(cache.key, Some(key));
        assert_eq!(cache.blurred_rgb.as_ptr(), start);
    }
}
