//! Lecture de l'image et écriture du PDF : une page A4 par feuille, à l'échelle réelle.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use image::codecs::jpeg::JpegEncoder;
use image::imageops::{self, FilterType};
use image::{DynamicImage, ExtendedColorType, ImageDecoder, ImageReader, RgbImage};

use crate::layout::{Layout, Rect, Tile};

const PT_PER_MM: f64 = 72.0 / 25.4;
/// En dessous, on agrandit nous-mêmes pour un rendu lisse plutôt que pixelisé.
const MIN_DPI: f64 = 150.0;
/// Au dessus, une imprimante ne montre plus de différence.
const MAX_DPI: f64 = 300.0;
const JPEG_QUALITY: u8 = 92;

pub fn load_image(path: &Path) -> Result<RgbImage, String> {
    let err = |e: &dyn std::fmt::Display| format!("Impossible de lire cette image : {e}");
    let mut reader = ImageReader::open(path)
        .and_then(|r| r.with_guessed_format())
        .map_err(|e| err(&e))?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(2 << 30);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|e| err(&e))?;
    // Les photos de téléphone sont souvent stockées couchées, avec une rotation à appliquer.
    let orientation = decoder.orientation().map_err(|e| err(&e))?;
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| err(&e))?;
    img.apply_orientation(orientation);
    Ok(flatten(img))
}

/// Pose les zones transparentes sur du blanc (le JPEG n'a pas de transparence).
fn flatten(img: DynamicImage) -> RgbImage {
    if !img.color().has_alpha() {
        return img.into_rgb8();
    }
    let rgba = img.into_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let mix = |c: u8| ((c as u32 * a as u32 + 255 * (255 - a as u32) + 127) / 255) as u8;
        image::Rgb([mix(r), mix(g), mix(b)])
    })
}

struct Picture {
    jpeg: Vec<u8>,
    w: u32,
    h: u32,
    /// Emplacement sur l'affiche, en mm.
    rect: Rect,
}

/// Extrait la partie de l'image visible dans `area`, avec quelques pixels de
/// débord pour que l'agrandissement soit continu d'une feuille à l'autre.
fn crop(
    img: &RgbImage,
    placed: &Rect,
    area: &Rect,
    max_dpi: f64,
) -> Result<Option<Picture>, String> {
    let Some(visible) = placed.intersect(area) else {
        return Ok(None);
    };
    let (px_x, px_y) = (
        img.width() as f64 / placed.w,
        img.height() as f64 / placed.h,
    );
    const PAD: f64 = 4.0;
    let range = |start: f64, len: f64, scale: f64, max: u32| {
        let a = (start * scale - PAD).floor().clamp(0.0, max as f64 - 1.0);
        let b = ((start + len) * scale + PAD)
            .ceil()
            .clamp(a + 1.0, max as f64);
        (a as u32, (b - a) as u32)
    };
    let (x, w) = range(visible.x - placed.x, visible.w, px_x, img.width());
    let (y, h) = range(visible.y - placed.y, visible.h, px_y, img.height());
    let rect = Rect {
        x: placed.x + x as f64 / px_x,
        y: placed.y + y as f64 / px_y,
        w: w as f64 / px_x,
        h: h as f64 / px_y,
    };

    let target = |mm: f64, px: u32, px_per_mm: f64| {
        let dpi = px_per_mm * 25.4;
        let wanted = dpi.clamp(MIN_DPI.min(max_dpi), max_dpi);
        if wanted == dpi {
            px
        } else {
            ((mm / 25.4 * wanted).round() as u32).max(1)
        }
    };
    let (tw, th) = (target(rect.w, w, px_x), target(rect.h, h, px_y));
    let view = imageops::crop_imm(img, x, y, w, h);
    let out = if (tw, th) == (w, h) {
        view.to_image()
    } else {
        imageops::resize(&*view, tw, th, FilterType::CatmullRom)
    };

    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, JPEG_QUALITY)
        .encode(&out, tw, th, ExtendedColorType::Rgb8)
        .map_err(|e| format!("Erreur de compression : {e}"))?;
    Ok(Some(Picture {
        jpeg,
        w: tw,
        h: th,
        rect,
    }))
}

struct Page {
    w: f64,
    h: f64,
    content: String,
    picture: Option<Picture>,
}

/// Commandes PDF qui dessinent `picture`, limitée à `area`, l'affiche étant
/// posée à (`ox`, `oy`) mm du coin haut-gauche de la page avec le facteur `k`.
fn draw_picture(out: &mut String, p: &Picture, area: &Rect, ox: f64, oy: f64, k: f64, page_h: f64) {
    let pt = |r: &Rect| {
        (
            (ox + r.x * k) * PT_PER_MM,
            (page_h - oy - (r.y + r.h) * k) * PT_PER_MM,
            r.w * k * PT_PER_MM,
            r.h * k * PT_PER_MM,
        )
    };
    let (cx, cy, cw, ch) = pt(area);
    let (x, y, w, h) = pt(&p.rect);
    let _ = writeln!(
        out,
        "q {cx:.4} {cy:.4} {cw:.4} {ch:.4} re W n {w:.4} 0 0 {h:.4} {x:.4} {y:.4} cm /Im Do Q"
    );
}

fn text(out: &mut String, x_mm: f64, y_mm: f64, size: f64, page_h: f64, s: &str) {
    // WinAnsi : les caractères de nos libellés français y ont le même code qu'en Unicode.
    let mut hex = String::new();
    for c in s.chars() {
        let _ = write!(hex, "{:02X}", u8::try_from(c as u32).unwrap_or(b'?'));
    }
    let _ = writeln!(
        out,
        "BT /F {size:.2} Tf {:.3} {:.3} Td <{hex}> Tj ET",
        x_mm * PT_PER_MM,
        (page_h - y_mm) * PT_PER_MM
    );
}

fn line(out: &mut String, page_h: f64, x1: f64, y1: f64, x2: f64, y2: f64) {
    let _ = writeln!(
        out,
        "{:.3} {:.3} m {:.3} {:.3} l S",
        x1 * PT_PER_MM,
        (page_h - y1) * PT_PER_MM,
        x2 * PT_PER_MM,
        (page_h - y2) * PT_PER_MM
    );
}

fn tile_page(img: &RgbImage, layout: &Layout, tile: &Tile) -> Result<Page, String> {
    let m = layout.settings.margin;
    let (page_w, page_h) = (layout.page_w, layout.page_h);
    let r = tile.rect;
    let placed = layout.image_rect(img.width(), img.height());
    let picture = crop(img, &placed, &r, MAX_DPI)?;

    let mut c = String::new();
    if let Some(p) = &picture {
        draw_picture(&mut c, p, &r, m - r.x, m - r.y, 1.0, page_h);
    }
    // Repères de coupe et numéro, hors de l'image.
    if m >= 3.0 {
        c.push_str("0.45 G 0.45 g 0.3 w\n");
        let (x0, y0, x1, y1) = (m, m, m + r.w, m + r.h);
        let (near, far) = (0.5, m.min(6.0));
        for x in [x0, x1] {
            line(&mut c, page_h, x, y0 - near, x, y0 - far);
            line(&mut c, page_h, x, y1 + near, x, y1 + far);
        }
        for y in [y0, y1] {
            line(&mut c, page_h, x0 - near, y, x0 - far, y);
            line(&mut c, page_h, x1 + near, y, x1 + far, y);
        }
        let label = format!(
            "Feuille {}/{} - ligne {}, colonne {}",
            tile.number,
            layout.sheets(),
            tile.row + 1,
            tile.col + 1
        );
        text(&mut c, x0 + 1.5, y1 + 1.8, 5.0, page_h, &label);
    }
    Ok(Page {
        w: page_w,
        h: page_h,
        content: c,
        picture,
    })
}

/// Page de garde : l'affiche en miniature avec le numéro de chaque feuille.
fn plan_page(img: &RgbImage, layout: &Layout) -> Result<Page, String> {
    let s = &layout.settings;
    let (page_w, page_h) = (layout.page_w, layout.page_h);
    let (left, top) = (15.0, 32.0);
    let k = ((page_w - 2.0 * left) / s.width).min((page_h - top - 15.0) / s.height);
    let ox = (page_w - s.width * k) / 2.0;

    let mut c = String::from("0 g\n");
    text(&mut c, left, 17.0, 15.0, page_h, "Plan d'assemblage");
    let info = format!(
        "{} x {} cm - {} feuilles A4 ({} colonnes x {} lignes) - imprimer à 100 % (taille réelle)",
        cm(s.width),
        cm(s.height),
        layout.sheets(),
        layout.cols,
        layout.rows
    );
    text(&mut c, left, 24.0, 9.0, page_h, &info);

    let whole = Rect {
        x: 0.0,
        y: 0.0,
        w: s.width,
        h: s.height,
    };
    let placed = layout.image_rect(img.width(), img.height());
    let picture = crop(img, &placed, &whole, MIN_DPI * k)?;
    if let Some(p) = &picture {
        draw_picture(&mut c, p, &whole, ox, top, k, page_h);
    }

    for t in layout.tiles() {
        let (x, y, w, h) = (
            ox + t.rect.x * k,
            top + t.rect.y * k,
            t.rect.w * k,
            t.rect.h * k,
        );
        let _ = writeln!(
            c,
            "0 G 0.5 w {:.3} {:.3} {:.3} {:.3} re S",
            x * PT_PER_MM,
            (page_h - y - h) * PT_PER_MM,
            w * PT_PER_MM,
            h * PT_PER_MM
        );
        let label = t.number.to_string();
        // Un chiffre Helvetica fait 0,556 em de large.
        let em = label.len() as f64 * 0.556;
        let size = (w * PT_PER_MM * 0.6 / em)
            .min(h * PT_PER_MM * 0.6)
            .min(16.0);
        let tx = x + (w - size * em / PT_PER_MM) / 2.0;
        let ty = y + (h + size * 0.7 / PT_PER_MM) / 2.0;
        // Contour blanc puis texte noir : lisible sur n'importe quelle image.
        let _ = writeln!(c, "1 G {:.2} w 1 j 1 Tr", size * 0.25);
        text(&mut c, tx, ty, size, page_h, &label);
        c.push_str("0 Tr\n");
        text(&mut c, tx, ty, size, page_h, &label);
    }
    Ok(Page {
        w: page_w,
        h: page_h,
        content: c,
        picture,
    })
}

/// Millimètres vers centimètres, sans zéros inutiles et avec une virgule.
pub fn cm(mm: f64) -> String {
    let s = format!("{:.2}", mm / 10.0);
    s.trim_end_matches('0')
        .trim_end_matches('.')
        .replace('.', ",")
}

pub fn build_pdf(img: &RgbImage, layout: &Layout, with_plan: bool) -> Result<Vec<u8>, String> {
    let tiles = layout.tiles();
    let slots: Vec<Mutex<Option<Result<Page, String>>>> =
        tiles.iter().map(|_| Mutex::new(None)).collect();
    let next = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism()
        .map_or(2, |n| n.get())
        .min(8);
    std::thread::scope(|scope| {
        for _ in 0..workers.min(tiles.len()) {
            scope.spawn(|| {
                while let Some((tile, slot)) = {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    tiles.get(i).zip(slots.get(i))
                } {
                    *slot.lock().unwrap() = Some(tile_page(img, layout, tile));
                }
            });
        }
    });

    let mut pages = Vec::with_capacity(tiles.len() + 1);
    if with_plan {
        pages.push(plan_page(img, layout)?);
    }
    for slot in slots {
        pages.push(
            slot.into_inner()
                .unwrap()
                .expect("chaque feuille est traitée")?,
        );
    }
    Ok(write_pdf(&pages))
}

fn write_pdf(pages: &[Page]) -> Vec<u8> {
    let mut out: Vec<u8> = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::new();
    let mut object = |out: &mut Vec<u8>, dict: &str, stream: Option<&[u8]>| {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{dict}\n", offsets.len()).bytes());
        if let Some(data) = stream {
            out.extend(b"stream\n");
            out.extend(data);
            out.extend(b"\nendstream\n");
        }
        out.extend(b"endobj\n");
    };

    // Objets 1 à 3, puis trois objets par page : page, contenu, image.
    let page_id = |i: usize| 4 + i * 3;
    let kids: String = (0..pages.len())
        .map(|i| format!("{} 0 R ", page_id(i)))
        .collect();
    // PrintScaling None : les lecteurs PDF proposent « taille réelle » par défaut.
    object(
        &mut out,
        "<< /Type /Catalog /Pages 2 0 R /ViewerPreferences << /PrintScaling /None >> >>",
        None,
    );
    object(
        &mut out,
        &format!("<< /Type /Pages /Count {} /Kids [{kids}] >>", pages.len()),
        None,
    );
    object(
        &mut out,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
        None,
    );
    for (i, p) in pages.iter().enumerate() {
        let id = page_id(i);
        let xobject = match p.picture {
            Some(_) => format!("/XObject << /Im {} 0 R >>", id + 2),
            None => String::new(),
        };
        object(
            &mut out,
            &format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.4} {:.4}] /Contents {} 0 R \
                 /Resources << /Font << /F 3 0 R >> {xobject} >> >>",
                p.w * PT_PER_MM,
                p.h * PT_PER_MM,
                id + 1
            ),
            None,
        );
        let content = p.content.as_bytes();
        object(
            &mut out,
            &format!("<< /Length {} >>", content.len()),
            Some(content),
        );
        match &p.picture {
            Some(pic) => object(
                &mut out,
                &format!(
                    "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB \
                     /BitsPerComponent 8 /Interpolate true /Filter /DCTDecode /Length {} >>",
                    pic.w,
                    pic.h,
                    pic.jpeg.len()
                ),
                Some(&pic.jpeg),
            ),
            None => object(&mut out, "null", None),
        }
    }

    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).bytes());
    for o in &offsets {
        out.extend(format!("{o:010} 00000 n \n").bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            offsets.len() + 1
        )
        .bytes(),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Fit, Orientation, Settings};

    /// Dégradé + damier : toute erreur de position entre deux feuilles saute aux yeux.
    fn sample(w: u32, h: u32) -> RgbImage {
        RgbImage::from_fn(w, h, |x, y| {
            let check = if (x / 40 + y / 40) % 2 == 0 { 60 } else { 200 };
            image::Rgb([(x * 255 / w) as u8, (y * 255 / h) as u8, check])
        })
    }

    #[test]
    fn writes_sample_pdfs() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/samples");
        std::fs::create_dir_all(&dir).unwrap();
        sample(800, 1200).save(dir.join("source.png")).unwrap();
        for (name, width, height, fit) in [
            ("1x2m", 1000.0, 2000.0, Fit::Stretch),
            ("contain", 600.0, 400.0, Fit::Contain),
        ] {
            let layout = Layout::new(Settings {
                width,
                height,
                margin: 5.0,
                orientation: Orientation::Auto,
                fit,
                focus: (0.5, 0.5),
            })
            .unwrap();
            let pdf = build_pdf(&sample(800, 1200), &layout, true).unwrap();
            assert!(pdf.starts_with(b"%PDF-1.7"));
            std::fs::write(dir.join(format!("{name}.pdf")), pdf).unwrap();
        }
    }

    #[test]
    fn flattens_transparency_on_white() {
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 0, 0]));
        assert_eq!(flatten(img.into()).get_pixel(0, 0).0, [255, 255, 255]);
    }

    #[test]
    fn formats_centimetres() {
        assert_eq!(cm(1000.0), "100");
        assert_eq!(cm(125.0), "12,5");
        assert_eq!(cm(1002.5), "100,25");
    }
}
