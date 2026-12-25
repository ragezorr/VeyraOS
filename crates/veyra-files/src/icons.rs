//! Native vector transcription of the approved V41 symbols:
//! v33-art-folder / doc / photo / box and i-photo / more / list / grid.
use std::{cell::RefCell, collections::HashMap, ffi::OsStr, path::Path as FsPath};
use tiny_skia::{
    Color, FillRule, GradientStop, LineCap, LineJoin, LinearGradient, Paint, Path, PathBuilder,
    Pixmap, PixmapPaint, Point, SpreadMode, Stroke, Transform,
};
use veyra_ui::{
    Box2, ChromePalette, Painter,
    file_art::{self, FileArt, FolderRole},
};

use super::{rounded_distance, shadow_coverage};

#[path = "icons/finder_toolbar.rs"]
pub mod finder_toolbar;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Art {
    Folder,
    Document,
    Photo,
    Archive,
}

impl Art {
    pub fn for_entry(name: &str, folder: bool) -> Self {
        if folder {
            return Self::Folder;
        }
        let name = name.to_ascii_lowercase();
        let extension = name.rsplit_once('.').map(|(_, s)| s).unwrap_or("");
        if matches!(
            extension,
            "png"
                | "apng"
                | "jpg"
                | "jpeg"
                | "webp"
                | "gif"
                | "bmp"
                | "tif"
                | "tiff"
                | "svg"
                | "avif"
                | "heic"
                | "jxl"
        ) {
            Self::Photo
        } else if matches!(
            extension,
            "zip"
                | "7z"
                | "rar"
                | "tar"
                | "gz"
                | "bz2"
                | "xz"
                | "zst"
                | "tgz"
                | "tbz"
                | "tbz2"
                | "txz"
        ) {
            Self::Archive
        } else {
            Self::Document
        }
    }
}

/// Old approved semantic artwork is kept independently. New category art
/// comes from the shared explicitly selected Colloid pack, never inferred
/// from a localized/truncated display label or arbitrary folder basename.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EntryArtwork {
    legacy: Art,
    themed: Option<FileArt>,
    kind: FileArt,
    volume: Option<bool>,
}
impl EntryArtwork {
    pub(crate) fn legacy(name: &str, folder: bool) -> Self {
        Self {
            legacy: Art::for_entry(name, folder),
            themed: None,
            kind: file_art::classify(OsStr::new(name), folder, false, None),
            volume: None,
        }
    }
    pub(crate) fn observed(
        display: &str,
        name: &OsStr,
        folder: bool,
        executable: bool,
        path: Option<&FsPath>,
    ) -> Self {
        Self::classified(
            display,
            name,
            folder,
            executable,
            path,
            veyra_ui::colloid_icons::enabled(),
        )
    }
    fn classified(
        display: &str,
        name: &OsStr,
        folder: bool,
        executable: bool,
        path: Option<&FsPath>,
        enabled: bool,
    ) -> Self {
        let mut result = Self::legacy(display, folder);
        // Preserve the exact observed folder role independently of the
        // optional external theme. Never decorate an arbitrary basename.
        result.kind = if folder {
            FileArt::Folder(path.map_or(FolderRole::Generic, file_art::native_known_folder_role))
        } else {
            file_art::classify(name, false, executable, None)
        };
        if enabled {
            result.themed = Some(result.kind);
        }
        result
    }
    pub(crate) fn kind_label(name: &OsStr, folder: bool, executable: bool) -> &'static str {
        Self::label_for(file_art::classify(name, folder, executable, None))
    }
    fn label_for(kind: FileArt) -> &'static str {
        // Extension/observed executable metadata, not MIME verification.
        match kind {
            FileArt::Folder(_) => "Папка",
            FileArt::Generic => "Файл",
            FileArt::Text => "Текст",
            FileArt::Code => "Код",
            FileArt::Image => "Изображение",
            FileArt::Pdf => "PDF",
            FileArt::Archive => "Архив",
            FileArt::Package => "Пакет",
            FileArt::Audio => "Аудио",
            FileArt::Video => "Видео",
            FileArt::OfficeDocument => "Документ",
            FileArt::Spreadsheet => "Таблица",
            FileArt::Presentation => "Презентация",
            FileArt::Executable => "Программа",
            FileArt::DesktopEntry => "Ярлык",
            FileArt::Font => "Шрифт",
            FileArt::DiskImage => "Образ диска",
        }
    }
    pub(crate) fn volume(mounted: bool) -> Self {
        let mut art = Self::legacy("volume", false);
        art.volume = Some(mounted);
        art
    }
    pub(crate) fn label(self) -> &'static str {
        if self.volume.is_some() { "Накопитель" } else { Self::label_for(self.kind) }
    }
}
pub(crate) fn try_themed(
    p: &mut Painter<'_>,
    b: Box2,
    art: EntryArtwork,
    scale: u32,
    dark: bool,
) -> bool {
    if let FileArt::Folder(role) = art.kind {
        if native_role_symbol(role) {
            role_folder(p, b, role, scale);
            return true;
        }
    }
    art.themed
        .is_some_and(|art| file_art::paint_file_art(p.pixmap_mut(), b, scale, dark, art))
}
pub(crate) fn file(p: &mut Painter<'_>, b: Box2, art: EntryArtwork, scale: u32, dark: bool) {
    if let Some(mounted) = art.volume {
        // Files-only drive glyph: silver enclosure, darker lower face,
        // separator and green status light. No shared Dock assets changed.
        use veyra_ui::rgb;
        let w = b.w.min(b.h * 1.25) * 0.86;
        let h = w * 0.69;
        let x = b.x + (b.w - w) * 0.5;
        let y = b.y + (b.h - h) * 0.5;
        p.fill(Box2::at(x, y, w, h), w * 0.09, rgb(if dark { 0x5e6268 } else { 0x9299a3 }));
        p.fill(Box2::at(x + w*0.035, y + h*0.035, w*0.93, h*0.65), w*0.07, rgb(if dark { 0xadb2b9 } else { 0xe5e8ec }));
        p.fill(Box2::at(x + w*0.04, y + h*0.71, w*0.92, h*0.23), w*0.035, rgb(if dark { 0x777d85 } else { 0xc6ccd3 }));
        p.fill(Box2::at(x+w*0.76,y+h*0.78,w*0.08,h*0.078), w*0.035, rgb(if mounted { 0x27ad64 } else { 0x7b8289 }));
        return;
    }
    if !try_themed(p, b, art, scale, dark) {
        legacy_file(p, b, art.legacy, scale);
    }
}
/// Worker already decoded the actual image and resized it aspect-fit to
/// physical icon-box pixels. Blit at identity scale, center it, preserve
/// genuine transparent content; no artificial cover, stretch, or plate.
pub(crate) fn thumbnail(p: &mut Painter<'_>, b: Box2, image: &Pixmap, scale: u32) -> bool {
    let width = (b.w * scale as f32).round() as u32;
    let height = (b.h * scale as f32).round() as u32;
    if width == 0 || height == 0 || image.width() > width || image.height() > height {
        return false;
    }
    let x = (b.x * scale as f32).round() as i32 + ((width - image.width()) / 2) as i32;
    let y = (b.y * scale as f32).round() as i32 + ((height - image.height()) / 2) as i32;
    p.pixmap_mut().draw_pixmap(
        x,
        y,
        image.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
    true
}

fn rgba(hex: u32, a: u8) -> Color {
    Color::from_rgba8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8, a)
}
fn path(f: impl FnOnce(&mut PathBuilder)) -> Path {
    let mut p = PathBuilder::new();
    f(&mut p);
    p.finish().expect("nonempty static V41 paths")
}
fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> Path {
    let r = r.min(w / 2.).min(h / 2.);
    let k = r * 0.5522848;
    path(|p| {
        p.move_to(x + r, y);
        p.line_to(x + w - r, y);
        p.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
        p.line_to(x + w, y + h - r);
        p.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
        p.line_to(x + r, y + h);
        p.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
        p.line_to(x, y + r);
        p.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
        p.close();
    })
}
fn circle(x: f32, y: f32, r: f32) -> Path {
    path(|p| p.push_circle(x, y, r))
}
fn fill(p: &mut Pixmap, shape: &Path, color: Color, tf: Transform) {
    let mut paint = Paint::default();
    paint.set_color(color);
    p.fill_path(shape, &paint, FillRule::Winding, tf, None);
}
fn stroke(p: &mut Pixmap, shape: &Path, color: Color, width: f32, round: bool, tf: Transform) {
    let mut paint = Paint::default();
    paint.set_color(color);
    p.stroke_path(
        shape,
        &paint,
        &Stroke {
            width,
            line_cap: if round { LineCap::Round } else { LineCap::Butt },
            line_join: if round {
                LineJoin::Round
            } else {
                LineJoin::Miter
            },
            ..Stroke::default()
        },
        tf,
        None,
    );
}
fn gradient(p: &mut Pixmap, shape: &Path, stops: &[(f32, u32, u8)], tf: Transform) {
    let b = shape.bounds();
    if let Some(shader) = LinearGradient::new(
        Point::from_xy(0., b.top()),
        Point::from_xy(0., b.bottom()),
        stops
            .iter()
            .map(|&(t, c, a)| GradientStop::new(t, rgba(c, a)))
            .collect(),
        SpreadMode::Pad,
        Transform::identity(),
    ) {
        p.fill_path(
            shape,
            &Paint {
                shader,
                ..Paint::default()
            },
            FillRule::Winding,
            tf,
            None,
        );
    }
}

fn folder(p: &mut Pixmap, t: Transform) {
    let back = path(|p| {
        p.move_to(5., 17.);
        p.cubic_to(5., 14.79, 6.79, 13., 9., 13.);
        p.line_to(25., 13.);
        p.cubic_to(28., 13., 29., 17., 32., 17.);
        p.line_to(54., 17.);
        p.cubic_to(56.76, 17., 59., 19.24, 59., 22.);
        p.line_to(59., 47.);
        p.cubic_to(59., 49.76, 56.76, 52., 54., 52.);
        p.line_to(10., 52.);
        p.cubic_to(7.24, 52., 5., 49.76, 5., 47.);
        p.close();
    });
    gradient(p, &back, &[(0., 0x8ad9fa, 255), (1., 0x2599dc, 255)], t);
    stroke(p, &back, rgba(0x3186b8, 150), 1., false, t);
    let crease = path(|p| {
        p.move_to(8., 19.);
        p.cubic_to(8., 17.90, 8.90, 17., 10., 17.);
        p.line_to(25., 17.);
        p.cubic_to(28., 17., 29., 21., 32., 21.);
        p.line_to(55., 21.);
    });
    stroke(p, &crease, rgba(0xbfeaff, 148), 1.25, true, t);
    let front = rounded(5., 23., 54., 29., 5.);
    gradient(
        p,
        &front,
        &[
            (0., 0x7ad2f7, 255),
            (0.12, 0x66c6f3, 255),
            (1., 0x35a4e7, 255),
        ],
        t,
    );
    stroke(p, &front, rgba(0x3395ca, 160), 0.85, false, t);
    stroke(
        p,
        &path(|p| {
            p.move_to(9., 27.);
            p.line_to(55., 27.);
        }),
        rgba(0xbdeaff, 140),
        1.2,
        true,
        t,
    );
}

fn native_role_symbol(role: FolderRole) -> bool {
    matches!(role, FolderRole::Home | FolderRole::Desktop | FolderRole::Documents
        | FolderRole::Downloads | FolderRole::Pictures | FolderRole::Music
        | FolderRole::Videos | FolderRole::PublicShare | FolderRole::Templates)
}

/// An original, Files-local family of engraved role symbols on the approved
/// blue folder material. Shapes describe the actual XDG role, not brand art.
fn role_symbol(role: FolderRole) -> Option<Path> {
    if !native_role_symbol(role) { return None; }
    let s = match role {
        FolderRole::Home => path(|b| {
            b.move_to(21., 36.); b.line_to(32., 27.); b.line_to(43., 36.);
            b.move_to(24., 35.); b.line_to(24., 47.); b.line_to(29., 47.);
            b.line_to(29., 40.); b.line_to(35., 40.); b.line_to(35., 47.);
            b.line_to(40., 47.); b.line_to(40., 35.);
        }),
        FolderRole::Desktop => path(|b| {
            b.move_to(21., 30.); b.line_to(43., 30.); b.line_to(43., 43.);
            b.line_to(21., 43.); b.close();
            b.move_to(32., 43.); b.line_to(32., 47.);
            b.move_to(27., 47.); b.line_to(37., 47.);
            b.move_to(22.5, 33.5); b.line_to(41.5, 33.5);
        }),
        FolderRole::Documents => path(|b| {
            b.move_to(24., 28.); b.line_to(34., 28.); b.line_to(40., 34.);
            b.line_to(40., 47.); b.line_to(24., 47.); b.close();
            b.move_to(34., 28.); b.line_to(34., 34.); b.line_to(40., 34.);
            for y in [38., 42.] { b.move_to(28., y); b.line_to(36., y); }
        }),
        FolderRole::Downloads => path(|b| {
            b.move_to(32., 27.); b.line_to(32., 41.);
            b.move_to(25.5, 35.); b.line_to(32., 41.5); b.line_to(38.5, 35.);
            b.move_to(22., 42.); b.line_to(22., 47.); b.line_to(42., 47.); b.line_to(42., 42.);
        }),
        FolderRole::Pictures => path(|b| {
            b.move_to(20., 29.); b.line_to(44., 29.); b.line_to(44., 47.);
            b.line_to(20., 47.); b.close();
            b.push_circle(37.5, 34.5, 2.5);
            b.move_to(21., 44.); b.line_to(28., 36.); b.line_to(34.5, 43.);
            b.line_to(39., 39.); b.line_to(43., 44.);
        }),
        FolderRole::Music => path(|b| {
            b.move_to(28., 42.); b.line_to(28., 30.); b.line_to(40., 27.5);
            b.line_to(40., 39.5); b.move_to(28., 34.5); b.line_to(40., 32.);
            b.push_circle(25., 43.5, 3.);
            b.push_circle(37., 41., 3.);
        }),
        FolderRole::Videos => path(|b| {
            b.move_to(20., 29.); b.line_to(44., 29.); b.line_to(44., 47.);
            b.line_to(20., 47.); b.close();
            b.move_to(25., 29.); b.line_to(25., 47.);
            b.move_to(39., 29.); b.line_to(39., 47.);
            for y in [35., 41.] { b.move_to(20., y); b.line_to(25., y);
                b.move_to(39., y); b.line_to(44., y); }
            b.move_to(30., 34.); b.line_to(35.5, 38.); b.line_to(30., 42.); b.close();
        }),
        FolderRole::PublicShare => path(|b| {
            b.push_circle(32., 31.5, 3.5);
            b.move_to(24., 40.); b.cubic_to(25., 36., 39., 36., 40., 40.);
            b.line_to(40., 44.); b.line_to(24., 44.); b.close();
            b.move_to(18.5, 34.); b.line_to(22., 34.);
            b.move_to(20.25, 32.25); b.line_to(20.25, 35.75);
            b.move_to(42., 34.); b.line_to(45.5, 34.);
            b.move_to(43.75, 32.25); b.line_to(43.75, 35.75);
        }),
        FolderRole::Templates => path(|b| {
            b.move_to(22., 29.); b.line_to(42., 29.); b.line_to(42., 47.);
            b.line_to(22., 47.); b.close();
            b.move_to(22., 35.5); b.line_to(42., 35.5);
            b.move_to(31., 35.5); b.line_to(31., 47.);
        }),
        _ => return None,
    };
    Some(s)
}

type RoleArtCache = HashMap<(FolderRole, u32, u32), Pixmap>;
thread_local! {
    static ROLE_CACHE: RefCell<RoleArtCache> = RefCell::new(HashMap::new());
}

fn role_folder(p: &mut Painter<'_>, b: Box2, role: FolderRole, scale: u32) {
    let w = (b.w * scale as f32).round() as u32;
    let h = (b.h * scale as f32).round() as u32;
    if w == 0 || h == 0 { return; }
    ROLE_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() > 100 { cache.clear(); }
        let icon = cache.entry((role, w, h)).or_insert_with(|| {
            let mut px = Pixmap::new(w, h).expect("bounded Files role icon size");
            let k = (w as f32 / 64.).min(h as f32 / 56.);
            let t = Transform::from_row(k, 0., 0., k,
                (w as f32 - 64. * k) * 0.5, (h as f32 - 56. * k) * 0.5);
            folder(&mut px, t);
            if let Some(symbol) = role_symbol(role) {
                // A bright lower edge and a restrained blue recess. Both
                // widths scale with the artwork so the role survives 2× and
                // the modest list-view icon without a thick black outline.
                stroke(&mut px, &symbol, rgba(0xade8ff, 154), 1.85, true,
                    t.pre_translate(0., 0.75));
                stroke(&mut px, &symbol, rgba(0x156b9c, 150), 1.55, true, t);
            }
            px
        });
        p.pixmap_mut().draw_pixmap(
            (b.x * scale as f32).round() as i32, (b.y * scale as f32).round() as i32,
            icon.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
    });
}

fn sheet(p: &mut Pixmap, t: Transform, archive: bool) {
    let t = t.pre_concat(Transform::from_row(1., 0., 0., 0.92, 0., 4.16));
    let shell = path(|p| {
        p.move_to(17., 7.);
        p.line_to(37., 7.);
        p.line_to(48., 18.);
        p.line_to(48., 49.);
        p.cubic_to(48., 50.66, 46.66, 52., 45., 52.);
        p.line_to(17., 52.);
        p.cubic_to(15.34, 52., 14., 50.66, 14., 49.);
        p.line_to(14., 10.);
        p.cubic_to(14., 8.34, 15.34, 7., 17., 7.);
        p.close();
    });
    let (top, bottom, edge, fold) = if archive {
        (0xfff9e9, 0xe8e4da, 0xa39b8e, 0xddd6c8)
    } else {
        (0xffffff, 0xe5edf6, 0x8f9eb0, 0xcdd8e5)
    };
    gradient(p, &shell, &[(0., top, 255), (1., bottom, 255)], t);
    stroke(p, &shell, rgba(edge, 255), 1., false, t);
    let fold_path = path(|p| {
        p.move_to(37., 7.);
        p.line_to(37., 15.);
        p.cubic_to(37., 16.66, 38.34, 18., 40., 18.);
        p.line_to(48., 18.);
    });
    fill(p, &fold_path, rgba(fold, 255), t);
    stroke(p, &fold_path, rgba(edge, 255), 1., false, t);
    if archive {
        let zipped = path(|p| {
            for i in 0..9 {
                let y = 8. + 3. * i as f32;
                p.move_to(30., y);
                p.line_to(30., y + 2.);
            }
        });
        stroke(p, &zipped, rgba(0x968461, 255), 2., false, t);
        let tab = path(|p| {
            p.move_to(28., 29.);
            p.line_to(33., 29.);
            p.line_to(33., 37.);
            p.cubic_to(33., 38.10, 32.10, 39., 31., 39.);
            p.line_to(30., 39.);
            p.cubic_to(28.90, 39., 28., 38.10, 28., 37.);
            p.close();
        });
        fill(p, &tab, rgba(0xad965f, 255), t);
        stroke(p, &tab, rgba(0x937b52, 255), 0.8, false, t);
        stroke(
            p,
            &path(|p| {
                p.move_to(30., 36.);
                p.line_to(31., 36.);
            }),
            rgba(0xeee8d8, 255),
            1.,
            true,
            t,
        );
    } else {
        let rules = path(|p| {
            for (y, x) in [(23., 40.), (28., 40.), (33., 40.), (38., 35.)] {
                p.move_to(21., y);
                p.line_to(x, y);
            }
        });
        stroke(p, &rules, rgba(0x7d8ca3, 204), 1.4, true, t);
        stroke(
            p,
            &path(|p| {
                p.move_to(21., 45.);
                p.line_to(29., 45.);
            }),
            rgba(0x46769d, 255),
            1.7,
            true,
            t,
        );
    }
}

fn photo(p: &mut Pixmap, t: Transform) {
    let t = t.pre_concat(Transform::from_translate(0., 2.));
    let frame = rounded(8., 13., 48., 37., 4.);
    fill(p, &frame, rgba(0xf0f5fb, 255), t);
    stroke(p, &frame, rgba(0x8190a0, 255), 1., false, t);
    fill(p, &rounded(12., 17., 40., 28., 2.), rgba(0xd7e0ed, 255), t);
    let left = path(|p| {
        p.move_to(12., 19.);
        p.cubic_to(12., 17.90, 12.90, 17., 14., 17.);
        p.line_to(25.5, 17.);
        p.line_to(25.5, 45.);
        p.line_to(14., 45.);
        p.cubic_to(12.90, 45., 12., 44.10, 12., 43.);
        p.close();
    });
    fill(p, &left, rgba(0x345d80, 255), t);
    fill(p, &rounded(25.5, 17., 13., 28., 0.), rgba(0x937a9b, 255), t);
    let right = path(|p| {
        p.move_to(38.5, 17.);
        p.line_to(50., 17.);
        p.cubic_to(51.10, 17., 52., 17.90, 52., 19.);
        p.line_to(52., 43.);
        p.cubic_to(52., 44.10, 51.10, 45., 50., 45.);
        p.line_to(38.5, 45.);
        p.close();
    });
    fill(p, &right, rgba(0xe5a587, 255), t);
    stroke(
        p,
        &path(|p| {
            p.move_to(13., 18.);
            p.line_to(51., 18.);
        }),
        rgba(0xffffff, 77),
        1.,
        false,
        t,
    );
}

type ArtCache = HashMap<(Art, u32, u32), Pixmap>;
thread_local! {
    static CACHE:RefCell<ArtCache>=RefCell::new(HashMap::new());
}

fn legacy_file(p: &mut Painter<'_>, b: Box2, art: Art, scale: u32) {
    let (w, h) = (
        (b.w * scale as f32).round() as u32,
        (b.h * scale as f32).round() as u32,
    );
    if w == 0 || h == 0 {
        return;
    }
    CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        // Only the fixed grid/list/preview sizes normally enter this cache.
        if cache.len() > 80 {
            cache.clear();
        }
        let icon = cache.entry((art, w, h)).or_insert_with(|| {
            let mut px = Pixmap::new(w, h).expect("bounded V41 icon size");
            let scale = (w as f32 / 64.).min(h as f32 / 56.);
            let t = Transform::from_row(
                scale,
                0.,
                0.,
                scale,
                (w as f32 - 64. * scale) / 2.,
                (h as f32 - 56. * scale) / 2.,
            );
            match art {
                Art::Folder => folder(&mut px, t),
                Art::Photo => photo(&mut px, t),
                Art::Document => sheet(&mut px, t, false),
                Art::Archive => sheet(&mut px, t, true),
            }
            px
        });
        p.pixmap_mut().draw_pixmap(
            (b.x * scale as f32).round() as i32,
            (b.y * scale as f32).round() as i32,
            icon.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
    });
}

/// Source-over mix of a translucent V41 toolbar state into its glass.
pub fn toolbar_state(p: &mut Painter<'_>, r: Box2, color: u32, alpha: u8, scale: u32) {
    if r.w > 0. && r.h > 0. {
        fill(
            p.pixmap_mut(),
            &rounded(r.x, r.y, r.w, r.h, 999.),
            rgba(color, alpha),
            Transform::from_scale(scale as f32, scale as f32),
        );
    }
}

pub fn toolbar_divider(p: &mut Painter<'_>, x: f32, y: f32, color: u32, alpha: u8, scale: u32) {
    fill(
        p.pixmap_mut(),
        &rounded(x, y, 1., 15., 0.),
        rgba(color, alpha),
        Transform::from_scale(scale as f32, scale as f32),
    );
}

#[derive(Clone, Copy)]
pub enum ToolbarCapsule {
    Buttons,
    Search { focused: bool, expansion: f32 },
}

fn capsule_distance(r: Box2, x: f32, y: f32) -> f32 {
    let radius = r.w.min(r.h) * 0.5;
    let qx = (x - r.x - r.w * 0.5).abs() - r.w * 0.5 + radius;
    let qy = (y - r.y - r.h * 0.5).abs() - r.h * 0.5 + radius;
    qx.max(0.).hypot(qy.max(0.)) + qx.max(qy).min(0.) - radius
}

fn toolbar_depth(pix: &mut Pixmap, r: Box2, color: [u8; 3], alpha: f32, inset: bool, scale: u32) {
    let k = scale as f32;
    let (w, h) = (pix.width() as usize, pix.height() as usize);
    let x0 = ((r.x - 4.) * k).floor().max(0.) as usize;
    let x1 = (((r.x + r.w + 4.) * k).ceil() as usize).min(w);
    let y0 = ((r.y - 4.) * k).floor().max(0.) as usize;
    let y1 = (((r.y + r.h + 4.) * k).ceil() as usize).min(h);
    for py in y0..y1 {
        for px in x0..x1 {
            let x = (px as f32 + 0.5) / k;
            let y = (py as f32 + 0.5) / k;
            let d = capsule_distance(r, x, y);
            let full = (0.5 - d * k).clamp(0., 1.);
            if (!inset && full == 1.) || (inset && (full == 0. || d < -4.)) {
                continue;
            }
            let shifted = capsule_distance(r, x, y - 1.);
            // CSS 2px blur is a ~1px Gaussian. Normal-CDF approximation
            // stays smooth across the narrow bounds and both raster scales.
            let t = shifted.abs();
            let q = (1. + 0.2316419 * t).recip();
            let tail = (-0.5 * t * t).exp()
                * 0.3989423
                * q
                * (0.31938153
                    + q * (-0.35656378 + q * (1.781478 + q * (-1.821256 + q * 1.3302745))));
            let shadow = if shifted < 0. { 1. - tail } else { tail };
            let opacity = alpha
                * if inset {
                    full * (1. - shadow)
                } else {
                    (1. - full) * shadow
                };
            if opacity < 0.5 / 255. {
                continue;
            }
            let index = (py * w + px) * 4;
            for (c, part) in pix.data_mut()[index..index + 4]
                .iter_mut()
                .zip([color[0], color[1], color[2], 255])
            {
                *c = (f32::from(part) * opacity + f32::from(*c) * (1. - opacity)).round() as u8;
            }
        }
    }
}

/// Render the optical surface from a bounded snapshot of the pane immediately
/// beneath this pill. The capsule is a shallow convex lens: only its rounded
/// shoulder bends the image, while the central area retains the blurred pane.
/// This uses the local, already blurred toolbar pixels, not desktop wallpaper,
/// and never samples the sidebar or previously drawn neighbouring controls.
fn toolbar_lens(pix: &mut Pixmap, r: Box2, dark: bool, scale: u32) -> bool {
    let k = scale as f32;
    let stride = pix.width() as usize;
    let x0 = (r.x * k).floor().max(0.) as usize;
    let y0 = (r.y * k).floor().max(0.) as usize;
    let x1 = ((r.x + r.w) * k).ceil().max(0.) as usize;
    let y1 = ((r.y + r.h) * k).ceil().max(0.) as usize;
    let x1 = x1.min(stride);
    let y1 = y1.min(pix.height() as usize);
    let w = x1.saturating_sub(x0);
    let h = y1.saturating_sub(y0);
    // A pathological window size must not incur an unbounded lens allocation.
    if w == 0 || h == 0 || w.saturating_mul(h) > 400_000 || scale == 0 {
        return false;
    }
    let mut source = Vec::with_capacity(w * h * 4);
    for py in y0..y1 {
        source.extend_from_slice(&pix.data()[(py * stride + x0) * 4..(py * stride + x1) * 4]);
    }
    // Bilinear sampling in physical-pixel coordinates prevents the edge warp
    // picking up staircase artifacts at either 1x or 2x. Sampling inward and
    // clamping to the saved rectangle keeps this effect independent of order.
    let sample = |sx: f32, sy: f32| -> [f32; 4] {
        let sx = sx.clamp(0., (w - 1) as f32);
        let sy = sy.clamp(0., (h - 1) as f32);
        let ix = sx as usize;
        let iy = sy as usize;
        let nx = (ix + 1).min(w - 1);
        let ny = (iy + 1).min(h - 1);
        let a = sx - ix as f32;
        let b = sy - iy as f32;
        let offset = |x, y| (y * w + x) * 4;
        std::array::from_fn(|c| {
            let top = f32::from(source[offset(ix, iy) + c]) * (1. - a)
                + f32::from(source[offset(nx, iy) + c]) * a;
            let bottom = f32::from(source[offset(ix, ny) + c]) * (1. - a)
                + f32::from(source[offset(nx, ny) + c]) * a;
            top * (1. - b) + bottom * b
        })
    };
    let cx = r.x + 0.5 * r.w;
    let cy = r.y + 0.5 * r.h;
    let radius = 0.5 * r.w.min(r.h);
    let hx = (0.5 * r.w - radius).max(0.);
    let hy = (0.5 * r.h - radius).max(0.);
    let shoulder = (radius * 0.34).clamp(1., 6.);
    let pixels = pix.data_mut();
    for py in y0..y1 {
        let y = (py as f32 + 0.5) / k;
        let v = ((y - r.y) / r.h).clamp(0., 1.);
        for px in x0..x1 {
            let x = (px as f32 + 0.5) / k;
            let dx = x - cx;
            let dy = y - cy;
            let nx = dx - dx.clamp(-hx, hx);
            let ny = dy - dy.clamp(-hy, hy);
            let length = nx.hypot(ny);
            let depth = radius - length;
            let coverage = (0.5 + depth * k).clamp(0., 1.);
            if coverage == 0. {
                continue;
            }
            // Smoothstep shoulder response falls all the way to zero in the
            // central area. Maximum travel is expressed in logical pixels.
            let u = (1. - depth / shoulder).clamp(0., 1.);
            let edge = u * u * (3. - 2. * u);
            let (nx, ny) = if length > 0.001 {
                (nx / length, ny / length)
            } else {
                (0., 0.)
            };
            let bend = edge * shoulder * 0.82 * k;
            let local_x = px - x0;
            let local_y = py - y0;
            let local = (local_y * w + local_x) * 4;
            let refracted = if bend > 0.005 {
                sample(local_x as f32 - nx * bend, local_y as f32 - ny * bend)
            } else {
                std::array::from_fn(|c| f32::from(source[local + c]))
            };
            // Upper and left shoulder catches light, lower shoulder gently
            // darkens. Keep the coloured image legible rather than coating
            // the entire capsule with a nearly opaque static gradient.
            let light = (-0.25 * nx - 0.75 * ny).clamp(0., 1.);
            let shade = (0.22 * nx + 0.78 * ny).clamp(0., 1.);
            // Measured light reference: slightly shaded upper interior,
            // nearly white lower interior; no broad dark bevel. Keep dark
            // glass similarly restrained instead of a metallic gradient.
            let tint = if dark { 0.079 - 0.018 * v } else { 0.34 - 0.10 * v };
            let specular = edge * light * if dark { 0.105 } else { 0.15 };
            let tint_luma = if dark { 255. } else { 241. + 14. * v };
            let attenuation = 1. - edge * shade * if dark { 0.022 } else { 0.014 };
            let dst = (py * stride + px) * 4;
            for c in 0..4 {
                // Source-over coat in premultiplied RGBA. Opaque toolbar
                // pixels remain opaque; partially covered edges stay valid.
                let lens = if c == 3 {
                    let coated = refracted[c] * (1. - tint) + 255. * tint;
                    coated * (1. - specular) + 255. * specular
                } else {
                    let coated = refracted[c] * (1. - tint) + tint_luma * tint;
                    (coated * (1. - specular) + 255. * specular) * attenuation
                };
                pixels[dst + c] = (lens * coverage
                    + f32::from(pixels[dst + c]) * (1. - coverage))
                    .round() as u8;
            }
        }
    }
    true
}

pub fn toolbar_capsule(p: &mut Painter<'_>, r: Box2, kind: ToolbarCapsule, dark: bool, scale: u32) {
    if r.w <= 2. || r.h <= 2. {
        return;
    }
    let tf = Transform::from_scale(scale as f32, scale as f32);
    let pix = p.pixmap_mut();
    let (focused, expansion)=match kind {
        ToolbarCapsule::Buttons=>(false,0.),
        ToolbarCapsule::Search{focused,expansion}=>(focused,expansion.clamp(0.,1.)),
    };
    // Dark mode retains its original outside shadow in both states.
    let inset_weight=if dark {0.}else{expansion};
    let (shadow, alpha) = if dark {
        ([2, 3, 7], 0.09)
    } else {
        ([22, 27, 37], 0.035)
    };
    if inset_weight < 1. {
        toolbar_depth(pix, r, shadow, alpha*(1.-inset_weight), false, scale);
    }
    if !toolbar_lens(pix, r, dark, scale) {
        // Cheap bounded fallback for a pathological dimension; normal Files
        // windows always use the sampled optical surface.
        let shape = rounded(r.x, r.y, r.w, r.h, 999.);
        if dark {
            gradient(pix, &shape, &[(0., 0xffffff, 20), (1., 0xffffff, 16)], tf);
        } else {
            gradient(pix, &shape, &[(0., 0xf1f1f1, 87), (1., 0xffffff, 61)], tf);
        }
    }
    if inset_weight > 0. {
        toolbar_depth(pix, r.inset(1.), shadow, alpha*inset_weight, true, scale);
    }
    let rim = if dark {
        rgba(0xffffff, 17)
    } else if focused {
        let lerp=|a:f32,b:f32|(a+(b-a)*expansion).round() as u8;
        tiny_skia::Color::from_rgba8(lerp(47.,22.),lerp(48.,117.),lerp(57.,220.),lerp(10.,255.))
    } else {
        rgba(0x2f3039, 10)
    };
    let inside = rounded(r.x + 0.5, r.y + 0.5, r.w - 1., r.h - 1., 999.);
    stroke(pix, &inside, rim, 1., false, tf);
}

/// Conflict-owned sheet, separate from toolbar / popup glass material.
pub fn conflict_panel(p: &mut Painter<'_>, r: Box2, pal: ChromePalette, dark: bool, scale: u32) {
    let k = scale as f32;
    let tf = Transform::from_scale(k, k);
    let px = p.pixmap_mut();
    // Same analytic shadow as Quick Look, on a bounded halo. Leave the
    // opaque interior untouched and preserve Files' premultiplied alpha.
    let width = px.width() as usize;
    let height = px.height() as usize;
    let x0 = ((r.x - 12.) * k).floor().max(0.) as usize;
    let y0 = ((r.y - 12.) * k).floor().max(0.) as usize;
    let x1 = ((r.x + r.w + 12.) * k).ceil().min(width as f32) as usize;
    let y1 = ((r.y + r.h + 16.) * k).ceil().min(height as f32) as usize;
    let pixels = px.data_mut();
    let strength = if dark { 0.51 } else { 0.28 };
    for py in y0..y1 {
        let y = (py as f32 + 0.5) / k;
        for x_pixel in x0..x1 {
            let x = (x_pixel as f32 + 0.5) / k;
            // No shadow calculation over the central body that is repainted.
            if x >= r.x + 16. && x < r.x + r.w - 16. && y >= r.y && y < r.y + r.h {
                continue;
            }
            let coverage = shadow_coverage(rounded_distance(r, 16., x, y - 4.), 4.) * strength;
            let offset = (py * width + x_pixel) * 4;
            for channel in &mut pixels[offset..offset + 3] {
                *channel = (f32::from(*channel) * (1. - coverage)).round() as u8;
            }
        }
    }
    let shape = rounded(r.x, r.y, r.w, r.h, 16.);
    let [red, green, blue] = pal.card;
    fill(px, &shape, Color::from_rgba8(red, green, blue, 255), tf);
    let shape = rounded(r.x + 0.5, r.y + 0.5, r.w - 1., r.h - 1., 15.5);
    let edge = if dark {
        rgba(0xffffff, 28)
    } else {
        rgba(0x24252a, 19)
    };
    stroke(px, &shape, edge, 1., false, tf);
}

/// The existing file art with a small alert badge, drawn as vectors so it
/// stays clean at fractional output scale and does not depend on a font.
pub fn conflict_file(
    p: &mut Painter<'_>,
    x: f32,
    y: f32,
    art: EntryArtwork,
    scale: u32,
    dark: bool,
) {
    file(p, Box2::at(x, y, 40., 36.), art, scale, dark);
    let tf = Transform::from_scale(scale as f32, scale as f32);
    let shape = path(|p| {
        p.move_to(x + 26., y + 20.5);
        p.quad_to(x + 27., y + 19., x + 28., y + 20.5);
        p.line_to(x + 34., y + 31.);
        p.quad_to(x + 35., y + 33., x + 33., y + 33.);
        p.line_to(x + 21., y + 33.);
        p.quad_to(x + 19., y + 33., x + 20., y + 31.);
        p.close();
    });
    let px = p.pixmap_mut();
    gradient(px, &shape, &[(0., 0xffdd57, 255), (1., 0xe6a315, 255)], tf);
    stroke(px, &shape, rgba(0xfff0a3, 255), 0.8, true, tf);
    let mark = path(|p| {
        p.move_to(x + 27., y + 24.);
        p.line_to(x + 27., y + 28.);
    });
    stroke(px, &mark, rgba(0xffffff, 255), 1.25, true, tf);
    fill(px, &circle(x + 27., y + 30., 0.7), rgba(0xffffff, 255), tf);
}

pub fn capsule(p: &mut Painter<'_>, r: Box2, dark: bool, scale: u32) {
    let t = Transform::from_scale(scale as f32, scale as f32);
    let shape = rounded(r.x + 0.5, r.y + 0.5, r.w - 1., r.h - 1., 999.);
    let px = p.pixmap_mut();
    if dark {
        gradient(px, &shape, &[(0., 0xffffff, 36), (1., 0xffffff, 19)], t);
        stroke(px, &shape, rgba(0xffffff, 25), 1., false, t);
    } else {
        gradient(px, &shape, &[(0., 0xffffff, 209), (1., 0xf7f7f9, 156)], t);
        stroke(px, &shape, rgba(0x2f3039, 21), 1., false, t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn toolbar_capsule_refracts_real_backdrop_at_both_dprs() {
        let fonts = veyra_ui::Fonts::load().unwrap();
        let r = Box2::at(10., 12., 84., 34.);
        for scale in [1, 2] {
            for dark in [false, true] {
                let render = |with_stripe| {
                    let mut p = Painter::new(110, 60, scale, &fonts).unwrap();
                    let base = if dark { 34 } else { 224 };
                    p.pixmap_mut().fill(Color::from_rgba8(base, base, base, 255));
                    if with_stripe {
                        p.fill(Box2::at(18., 16., 68., 3.), 0., [4, 45, 240]);
                    }
                    toolbar_capsule(&mut p, r, ToolbarCapsule::Buttons, dark, scale);
                    p.finish()
                };
                let neutral = render(false);
                let coloured = render(true);
                let pixel = |p: &Pixmap, x, y| p.pixel(x * scale, y * scale).unwrap();
                // The blue stripe exists only at y=16..19 before painting.
                // Its influence at y=13..15 proves non-local lens sampling,
                // not a white gradient or simple per-pixel alpha blend.
                assert!((13..16).any(|y| {
                    let a = pixel(&neutral, 50, y);
                    let b = pixel(&coloured, 50, y);
                    b.blue().saturating_sub(b.red()) > a.blue().saturating_sub(a.red()) + 12
                }), "no lens refraction at {scale}x dark={dark}");
                assert_eq!(pixel(&neutral, 50, 30), pixel(&coloured, 50, 30));
                assert_eq!(pixel(&neutral, 5, 30), pixel(&coloured, 5, 30));
                assert!(coloured.data().chunks_exact(4).all(|p| p[3] == 255));
                assert_eq!(coloured.data(), render(true).data(), "unstable lens");
            }
        }
    }

    #[test]
    fn shared_category_uses_raw_name_observed_kind_not_display_or_arbitrary_role() {
        use std::os::unix::ffi::OsStrExt;
        use veyra_ui::file_art::FolderRole;
        let cases = [
            ("IMG.PNG", FileArt::Image),
            ("paper.pdf", FileArt::Pdf),
            ("code.rs", FileArt::Code),
            ("notes.txt", FileArt::Text),
            ("archive.tar.xz", FileArt::Archive),
            ("package.deb", FileArt::Package),
            ("song.mp3", FileArt::Audio),
            ("video.mkv", FileArt::Video),
            ("report.docx", FileArt::OfficeDocument),
            ("table.xlsx", FileArt::Spreadsheet),
            ("slides.pptx", FileArt::Presentation),
            ("app.desktop", FileArt::DesktopEntry),
            ("font.ttf", FileArt::Font),
            ("disk.iso", FileArt::DiskImage),
            ("runnable.AppImage", FileArt::Executable),
            ("unknown", FileArt::Generic),
        ];
        for (raw, expected) in cases {
            let art = EntryArtwork::classified(
                "Обрезанное имя…",
                OsStr::new(raw),
                false,
                false,
                None,
                true,
            );
            assert_eq!(art.themed, Some(expected));
            assert_eq!(art.legacy, Art::Document);
            let off = EntryArtwork::classified(
                "Обрезанное имя…",
                OsStr::new(raw),
                false,
                false,
                None,
                false,
            );
            assert!(off.themed.is_none());
            assert_eq!(off.label(), art.label());
            assert_eq!(off.kind, expected);
        }
        let folder = EntryArtwork::classified(
            "Documents",
            OsStr::new("Documents"),
            true,
            false,
            None,
            true,
        );
        assert_eq!(folder.themed, Some(FileArt::Folder(FolderRole::Generic)));
        let executable =
            EntryArtwork::classified("tool", OsStr::new("tool"), false, true, None, true);
        assert_eq!(executable.themed, Some(FileArt::Executable));
        let raw = OsStr::from_bytes(b"invalid\xff.pdf");
        let art = EntryArtwork::classified("invalid…", raw, false, false, None, true);
        assert_eq!(art.themed, Some(FileArt::Pdf));
    }
    #[test]
    fn native_known_roles_have_distinct_blue_folder_symbols_at_both_scales() {
        use std::collections::HashSet;
        let fonts = veyra_ui::Fonts::load().unwrap();
        for scale in [1, 2] {
            let bounds = Box2::at(5., 5., 90., 77.);
            let mut seen = HashSet::new();
            let mut generic = Painter::new(100, 87, scale, &fonts).unwrap();
            legacy_file(&mut generic, bounds, Art::Folder, scale);
            let generic = generic.finish().data().to_vec();
            for role in [FolderRole::Home, FolderRole::Desktop, FolderRole::Documents,
                FolderRole::Downloads, FolderRole::Pictures, FolderRole::Music,
                FolderRole::Videos, FolderRole::PublicShare, FolderRole::Templates] {
                let mut p = Painter::new(100, 87, scale, &fonts).unwrap();
                role_folder(&mut p, bounds, role, scale);
                let pixels = p.finish().data().to_vec();
                assert_ne!(pixels, generic);
                // Only engraving changes: transparent silhouette is the same.
                assert!(pixels.chunks_exact(4).zip(generic.chunks_exact(4)).all(|(a,b)| a[3] == b[3]));
                assert!(seen.insert(pixels), "duplicate role {role:?}");
            }
        }
    }
    #[test]
    fn disabled_pack_preserves_exact_old_icon_pixels_in_both_themes_and_scales() {
        let fonts = veyra_ui::Fonts::load().unwrap();
        for scale in [1, 2] {
            for dark in [false, true] {
                for (name, folder) in [
                    ("Papers", true),
                    ("note.txt", false),
                    ("image.png", false),
                    ("pack.zip", false),
                ] {
                    for (w, h) in [(70., 60.), (19., 17.), (40., 36.)] {
                        let mut old = Painter::new(80, 72, scale, &fonts).unwrap();
                        let mut now = Painter::new(80, 72, scale, &fonts).unwrap();
                        let b = Box2::at(4., 5., w, h);
                        legacy_file(&mut old, b, Art::for_entry(name, folder), scale);
                        file(&mut now, b, EntryArtwork::legacy(name, folder), scale, dark);
                        assert_eq!(old.finish().data(), now.finish().data());
                    }
                }
            }
        }
    }
    #[test]
    fn real_thumbnail_identity_blit_is_centered_and_never_stretched_or_plated() {
        let fonts = veyra_ui::Fonts::load().unwrap();
        for scale in [1, 2] {
            let mut p = Painter::new(74, 64, scale, &fonts).unwrap();
            let bounds = Box2::at(5., 5., 64., 54.);
            let mut actual = Pixmap::new(64 * scale, 24 * scale).unwrap();
            actual.fill(Color::from_rgba8(42, 170, 99, 255));
            assert!(thumbnail(&mut p, bounds, &actual, scale));
            let output = p.finish();
            let pixel = |x, y| output.pixel(x * scale, y * scale).unwrap();
            assert_eq!(pixel(5, 20).green(), 170);
            assert_eq!(pixel(68, 43).green(), 170);
            assert_eq!(pixel(5, 19).alpha(), 0);
            assert_eq!(pixel(5, 44).alpha(), 0);
            assert_eq!(pixel(4, 20).alpha(), 0);
            assert_eq!(pixel(69, 20).alpha(), 0);
            let mut p = Painter::new(74, 64, scale, &fonts).unwrap();
            let too_big = Pixmap::new(65 * scale, 24 * scale).unwrap();
            assert!(!thumbnail(&mut p, bounds, &too_big, scale));
            assert!(p.finish().data().iter().all(|&v| v == 0));
        }
    }
    #[test]
    fn category_uses_kind_and_filename_not_file_content() {
        assert_eq!(Art::for_entry("image.PNG", false), Art::Photo);
        assert_eq!(Art::for_entry("backup.tar.xz", false), Art::Archive);
        assert_eq!(Art::for_entry("backup.zip", true), Art::Folder);
        assert_eq!(Art::for_entry("README.txt", false), Art::Document);
    }
}
