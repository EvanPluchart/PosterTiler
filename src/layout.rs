//! Calcul du découpage. Toutes les longueurs sont en millimètres.

pub const A4_SHORT: f64 = 210.0;
pub const A4_LONG: f64 = 297.0;
pub const MAX_SHEETS: usize = 2000;

/// Tolérance pour éviter une feuille de trop à cause des arrondis flottants.
const EPS: f64 = 1e-6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn intersect(&self, o: &Rect) -> Option<Rect> {
        let x = self.x.max(o.x);
        let y = self.y.max(o.y);
        let w = (self.x + self.w).min(o.x + o.w) - x;
        let h = (self.y + self.h).min(o.y + o.h) - y;
        (w > EPS && h > EPS).then_some(Rect { x, y, w, h })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    Auto,
    Portrait,
    Landscape,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// Remplit toute l'affiche ; ce qui dépasse est coupé.
    Fill,
    /// Image entière, avec du blanc autour si les proportions diffèrent.
    Contain,
    /// Image déformée aux dimensions exactes.
    Stretch,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub width: f64,
    pub height: f64,
    pub margin: f64,
    pub orientation: Orientation,
    pub fit: Fit,
    /// Partie gardée quand l'image dépasse : 0 = gauche/haut, 0,5 = centre, 1 = droite/bas.
    pub focus: (f64, f64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tile {
    /// Numéro de la feuille, à partir de 1, de gauche à droite puis de haut en bas.
    pub number: usize,
    pub row: usize,
    pub col: usize,
    /// Zone de l'affiche couverte par la feuille.
    pub rect: Rect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub settings: Settings,
    pub page_w: f64,
    pub page_h: f64,
    pub cols: usize,
    pub rows: usize,
}

impl Layout {
    pub fn new(settings: Settings) -> Result<Self, String> {
        let Settings {
            width,
            height,
            margin,
            ..
        } = settings;
        if !(10.0..=50_000.0).contains(&width) || !(10.0..=50_000.0).contains(&height) {
            return Err("La largeur et la hauteur doivent être entre 1 et 5000 cm.".into());
        }
        if !(0.0..=50.0).contains(&margin) {
            return Err("La marge doit être entre 0 et 50 mm.".into());
        }

        let make = |page_w: f64, page_h: f64| Layout {
            settings,
            page_w,
            page_h,
            cols: count(width, page_w - 2.0 * margin),
            rows: count(height, page_h - 2.0 * margin),
        };
        let portrait = make(A4_SHORT, A4_LONG);
        let landscape = make(A4_LONG, A4_SHORT);
        let layout = match settings.orientation {
            Orientation::Portrait => portrait,
            Orientation::Landscape => landscape,
            Orientation::Auto if landscape.sheets() < portrait.sheets() => landscape,
            Orientation::Auto => portrait,
        };
        if layout.sheets() > MAX_SHEETS {
            return Err(format!(
                "Il faudrait {} feuilles : le maximum est de {MAX_SHEETS}.",
                layout.sheets()
            ));
        }
        Ok(layout)
    }

    pub fn sheets(&self) -> usize {
        self.cols * self.rows
    }

    pub fn tiles(&self) -> Vec<Tile> {
        let s = &self.settings;
        let (tw, th) = (self.page_w - 2.0 * s.margin, self.page_h - 2.0 * s.margin);
        (0..self.sheets())
            .map(|i| {
                let (row, col) = (i / self.cols, i % self.cols);
                let (x, y) = (col as f64 * tw, row as f64 * th);
                Tile {
                    number: i + 1,
                    row,
                    col,
                    rect: Rect {
                        x,
                        y,
                        w: tw.min(s.width - x),
                        h: th.min(s.height - y),
                    },
                }
            })
            .collect()
    }

    /// Position de l'image entière sur l'affiche (peut dépasser en mode `Fill`).
    pub fn image_rect(&self, px_w: u32, px_h: u32) -> Rect {
        let s = &self.settings;
        let (iw, ih) = (px_w as f64, px_h as f64);
        let (sx, sy) = (s.width / iw, s.height / ih);
        let (sx, sy) = match s.fit {
            Fit::Fill => (sx.max(sy), sx.max(sy)),
            Fit::Contain => (sx.min(sy), sx.min(sy)),
            Fit::Stretch => (sx, sy),
        };
        let (w, h) = (iw * sx, ih * sy);
        // Une image plus petite que l'affiche reste centrée.
        let place = |free: f64, focus: f64| free * if free < 0.0 { focus } else { 0.5 };
        Rect {
            x: place(s.width - w, s.focus.0),
            y: place(s.height - h, s.focus.1),
            w,
            h,
        }
    }
}

fn count(total: f64, per_sheet: f64) -> usize {
    ((total / per_sheet - EPS).ceil() as usize).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(width: f64, height: f64) -> Settings {
        Settings {
            width,
            height,
            margin: 5.0,
            orientation: Orientation::Auto,
            fit: Fit::Fill,
            focus: (0.5, 0.5),
        }
    }

    #[test]
    fn one_by_two_metres() {
        let l = Layout::new(settings(1000.0, 2000.0)).unwrap();
        assert_eq!((l.cols, l.rows, l.sheets()), (5, 7, 35));
        assert_eq!((l.page_w, l.page_h), (210.0, 297.0));
    }

    #[test]
    fn auto_picks_fewest_sheets() {
        for (w, h) in [
            (280.0, 190.0),
            (2000.0, 1000.0),
            (600.0, 400.0),
            (1234.0, 777.0),
        ] {
            let n = |orientation| {
                Layout::new(Settings {
                    orientation,
                    ..settings(w, h)
                })
                .unwrap()
                .sheets()
            };
            assert_eq!(
                n(Orientation::Auto),
                n(Orientation::Portrait).min(n(Orientation::Landscape))
            );
        }
    }

    #[test]
    fn tiles_cover_the_poster_exactly() {
        for (w, h, margin) in [
            (1000.0, 2000.0, 5.0),
            (333.3, 777.7, 7.5),
            (50.0, 50.0, 0.0),
        ] {
            let l = Layout::new(Settings {
                margin,
                ..settings(w, h)
            })
            .unwrap();
            let tiles = l.tiles();
            let area: f64 = tiles.iter().map(|t| t.rect.w * t.rect.h).sum();
            assert!((area - w * h).abs() < 1e-3);
            for (i, a) in tiles.iter().enumerate() {
                assert!(a.rect.w > 0.0 && a.rect.h > 0.0);
                assert!(
                    tiles[i + 1..]
                        .iter()
                        .all(|b| a.rect.intersect(&b.rect).is_none())
                );
            }
            let last = tiles.last().unwrap().rect;
            assert!((last.x + last.w - w).abs() < 1e-9 && (last.y + last.h - h).abs() < 1e-9);
        }
    }

    #[test]
    fn fit_modes() {
        let l = |fit| {
            Layout::new(Settings {
                fit,
                ..settings(1000.0, 2000.0)
            })
            .unwrap()
        };
        assert_eq!(
            l(Fit::Fill).image_rect(100, 100),
            Rect {
                x: -500.0,
                y: 0.0,
                w: 2000.0,
                h: 2000.0
            }
        );
        assert_eq!(
            l(Fit::Contain).image_rect(100, 100),
            Rect {
                x: 0.0,
                y: 500.0,
                w: 1000.0,
                h: 1000.0
            }
        );
        assert_eq!(
            l(Fit::Stretch).image_rect(100, 100),
            Rect {
                x: 0.0,
                y: 0.0,
                w: 1000.0,
                h: 2000.0
            }
        );
    }

    #[test]
    fn focus_moves_the_crop() {
        let l = Layout::new(Settings {
            focus: (0.0, 1.0),
            ..settings(1000.0, 2000.0)
        })
        .unwrap();
        assert_eq!(l.image_rect(100, 100).x, 0.0);
        let l = Layout::new(Settings {
            focus: (1.0, 0.0),
            ..settings(1000.0, 2000.0)
        })
        .unwrap();
        assert_eq!(l.image_rect(100, 100).x, -1000.0);
    }

    #[test]
    fn rejects_bad_values() {
        assert!(Layout::new(settings(0.0, 100.0)).is_err());
        assert!(Layout::new(settings(f64::NAN, 100.0)).is_err());
        assert!(Layout::new(settings(50_000.0, 50_000.0)).is_err());
        assert!(
            Layout::new(Settings {
                margin: 80.0,
                ..settings(100.0, 100.0)
            })
            .is_err()
        );
    }
}
