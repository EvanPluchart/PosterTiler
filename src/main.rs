#![cfg_attr(not(test), windows_subsystem = "windows")]

mod layout;
mod pdf;
mod update;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Theme, ThemeMode, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;
use image::RgbImage;

use layout::{Fit, Layout, Orientation, Settings};
use update::{Install, Phase, Updater, Version};

const SIDEBAR: f32 = 340.0;
const BAR: f32 = 56.0;
const PADDING: f32 = 32.0;
const BANNER: f32 = 52.0;
const LOGO: &[u8] = include_bytes!("../logo/postertiler-icon.svg");
const EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "gif", "tif", "tiff"];
/// Tailles proposées, en cm, pour le plus grand côté.
const PRESETS: [f64; 4] = [50.0, 100.0, 150.0, 200.0];
const FITS: [(Fit, &str); 3] = [
    (Fit::Fill, "Recadrer"),
    (Fit::Contain, "Bords blancs"),
    (Fit::Stretch, "Étirer"),
];
const ORIENTATIONS: [(Orientation, &str); 3] = [
    (Orientation::Auto, "Auto"),
    (Orientation::Portrait, "Portrait"),
    (Orientation::Landscape, "Paysage"),
];

struct Picture {
    name: SharedString,
    path: PathBuf,
    pixels: Arc<RgbImage>,
    preview: Arc<RenderImage>,
}

impl Picture {
    /// Hauteur divisée par largeur.
    fn ratio(&self) -> f64 {
        self.pixels.height() as f64 / self.pixels.width() as f64
    }
}

#[derive(PartialEq)]
enum Status {
    Idle,
    Loading,
    Exporting,
    Saved(PathBuf),
    Failed(SharedString),
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Width,
    Height,
}

struct PosterTiler {
    logo: Arc<Image>,
    picture: Option<Picture>,
    width: Entity<InputState>,
    height: Entity<InputState>,
    margin: Entity<InputState>,
    /// Largeur et hauteur suivent les proportions de l'image : rien n'est coupé.
    linked: bool,
    fit: Fit,
    focus: (f64, f64),
    drag: Option<Point<Pixels>>,
    orientation: Orientation,
    with_plan: bool,
    show_sheets: bool,
    show_options: bool,
    status: Status,
    /// `None` : les vérifications sont coupées pour ce lancement.
    updater: Option<Updater>,
    update: Phase,
    /// Réponse à une vérification demandée à la main.
    update_note: Option<SharedString>,
    /// Version remise à plus tard, pour ce lancement.
    postponed: Option<Version>,
    _subscriptions: Vec<Subscription>,
}

/// Version réduite pour l'écran, dans l'ordre BGRA attendu par GPUI.
fn make_preview(img: &RgbImage) -> Arc<RenderImage> {
    let k = (1600.0 / img.width().max(img.height()) as f64).min(1.0);
    let size = |v: u32| ((v as f64 * k).round() as u32).max(1);
    let small = image::imageops::thumbnail(img, size(img.width()), size(img.height()));
    let bgra = image::RgbaImage::from_fn(small.width(), small.height(), |x, y| {
        let [r, g, b] = small.get_pixel(x, y).0;
        image::Rgba([b, g, r, 255])
    });
    Arc::new(RenderImage::new(vec![image::Frame::new(bgra)]))
}

fn parse(text: &str, name: &str) -> Result<f64, String> {
    text.trim()
        .replace(',', ".")
        .parse::<f64>()
        .map_err(|_| format!("{name} : entre un nombre."))
}

/// Centimètres arrondis au millimètre, pour les champs.
fn field_text(cm: f64) -> String {
    pdf::cm((cm * 10.0).round())
}

fn save(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes).map_err(|e| {
        format!("Impossible d'enregistrer le PDF (est-il déjà ouvert ailleurs ?) : {e}")
    })
}

/// À quelle distance l'œil ne distingue plus les pixels (une minute d'arc).
fn sharpness(dpi: f64) -> String {
    let metres = 87.0 / dpi;
    if metres < 0.5 {
        "Image nette, même de près".into()
    } else {
        format!(
            "Image nette à partir de {} m de recul",
            format!("{metres:.1}").replace('.', ",")
        )
    }
}

impl PosterTiler {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut input =
            |value: &'static str| cx.new(|cx| InputState::new(window, cx).default_value(value));
        let (width, height, margin) = (input("70"), input("100"), input("5"));
        let mut subscriptions = Vec::new();
        for (state, side) in [
            (&width, Some(Side::Width)),
            (&height, Some(Side::Height)),
            (&margin, None),
        ] {
            subscriptions.push(cx.subscribe_in(
                state,
                window,
                move |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        if let Some(side) = side.filter(|_| this.linked) {
                            this.follow(side, window, cx);
                        }
                        this.settings_changed(cx);
                    }
                },
            ));
        }
        let updater = Updater::for_this_run();
        let failed = updater
            .as_ref()
            .and_then(|u| u.after_install(update::CURRENT));
        if updater.is_some() {
            Self::schedule_checks(cx);
        }
        Self {
            logo: Arc::new(Image::from_bytes(ImageFormat::Svg, LOGO.to_vec())),
            picture: None,
            width,
            height,
            margin,
            linked: true,
            fit: Fit::Fill,
            focus: (0.5, 0.5),
            drag: None,
            orientation: Orientation::Auto,
            with_plan: true,
            show_sheets: true,
            show_options: false,
            status: Status::Idle,
            updater,
            update: failed.map_or(Phase::Idle, |(version, why)| Phase::Failed(version, why)),
            update_note: None,
            postponed: None,
            _subscriptions: subscriptions,
        }
    }

    fn schedule_checks(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(update::FIRST).await;
            let mut last = SystemTime::now();
            if this
                .update(cx, |this, cx| this.check_update(false, cx))
                .is_err()
            {
                return;
            }
            loop {
                cx.background_executor().timer(update::TICK).await;
                // Horloge reculée : `elapsed` échoue, on repart de maintenant.
                match last.elapsed() {
                    Ok(elapsed) if elapsed < update::EVERY => continue,
                    _ => last = SystemTime::now(),
                }
                if this
                    .update(cx, |this, cx| this.check_update(false, cx))
                    .is_err()
                {
                    return;
                }
            }
        })
        .detach();
    }

    /// `asked` : demandée par un clic, donc on répond toujours. Sinon, silence hors ligne.
    fn check_update(&mut self, asked: bool, cx: &mut Context<Self>) {
        if matches!(self.update, Phase::Downloading(_) | Phase::Installing(_)) {
            return;
        }
        let Some(updater) = self.updater.clone() else {
            return;
        };
        if asked {
            self.update_note = Some("Vérification…".into());
            cx.notify();
        }
        let task = cx
            .background_executor()
            .spawn(async move { update::check(&update::System, update::CURRENT) });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |this, cx| {
                if asked {
                    this.update_note = match &found {
                        Ok(Some(_)) => None,
                        Ok(None) => Some("À jour".into()),
                        Err(_) => Some("Vérification impossible".into()),
                    };
                }
                if let Ok(Some(version)) = found {
                    let silenced =
                        this.postponed == Some(version) || updater.skipped() == Some(version);
                    let busy = matches!(this.update, Phase::Downloading(_) | Phase::Installing(_));
                    if !busy && (asked || !silenced) {
                        this.update = Phase::Available(version);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_update(&mut self, version: Version, cx: &mut Context<Self>) {
        let Some(updater) = self.updater.clone() else {
            return;
        };
        if updater.target == Install::Page {
            cx.open_url(&version.page());
            return;
        }
        self.update = Phase::Downloading(version);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let task = cx.background_executor().spawn({
                let updater = updater.clone();
                async move { updater.download(&update::System, version) }
            });
            let downloaded = task.await;
            let _ = this.update(cx, |this, cx| {
                // Un export lancé pendant le téléchargement ne doit pas être interrompu.
                let installed = downloaded.and_then(|setup| {
                    if this.busy() {
                        return Err("un PDF était en cours de création, réessaie".into());
                    }
                    updater.install(&update::System, &setup, version)
                });
                match installed {
                    Ok(()) => {
                        this.update = Phase::Installing(version);
                        cx.quit();
                    }
                    Err(why) => this.update = Phase::Failed(version, why),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn banner(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (version, text) = match &self.update {
            Phase::Idle => return None,
            Phase::Available(v) => (*v, format!("PosterTiler {v} est disponible")),
            Phase::Downloading(v) => (*v, format!("Téléchargement de PosterTiler {v}…")),
            Phase::Installing(v) => (*v, format!("Installation de PosterTiler {v}…")),
            Phase::Failed(v, why) => (*v, format!("PosterTiler {v} n'a pas été installé : {why}")),
        };
        let available = matches!(self.update, Phase::Available(_));
        let failed = matches!(self.update, Phase::Failed(..));
        let direct = self
            .updater
            .as_ref()
            .is_some_and(|u| u.target != Install::Page);
        Some(
            h_flex()
                .h(px(BANNER))
                .flex_none()
                .px_5()
                .gap_2()
                .border_b_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().primary.opacity(0.08))
                .child(div().flex_1().min_w_0().truncate().child(text))
                .when(available, |el| {
                    el.child(
                        Button::new("maj-ignorer")
                            .ghost()
                            .label("Ignorer cette version")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(updater) = &this.updater {
                                    updater.skip(version);
                                }
                                this.update = Phase::Idle;
                                cx.notify();
                            })),
                    )
                })
                .when(available || failed, |el| {
                    el.child(Button::new("maj-tard").ghost().label("Plus tard").on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.postponed = Some(version);
                            this.update = Phase::Idle;
                            cx.notify();
                        }),
                    ))
                    .child(
                        Button::new("maj-page")
                            .outline()
                            .label(if failed {
                                "Télécharger"
                            } else {
                                "Nouveautés"
                            })
                            .on_click(move |_, _, cx| cx.open_url(&version.page())),
                    )
                })
                .when(available && direct, |el| {
                    el.child(
                        Button::new("maj-installer")
                            .primary()
                            .label("Mettre à jour et relancer")
                            .disabled(self.busy())
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.start_update(version, cx)),
                            ),
                    )
                }),
        )
    }

    /// Version de l'app ; un clic vérifie les mises à jour.
    fn version_button(&self, cx: &mut Context<Self>) -> Button {
        let label = match &self.update_note {
            Some(note) => note.clone(),
            None => format!("v{}", update::CURRENT).into(),
        };
        Button::new("version")
            .ghost()
            .label(label)
            .tooltip("Vérifier les mises à jour")
            .disabled(self.updater.is_none())
            .on_click(cx.listener(|this, _, _, cx| this.check_update(true, cx)))
    }

    fn busy(&self) -> bool {
        matches!(self.status, Status::Loading | Status::Exporting)
    }

    /// Un ancien « PDF enregistré » ne correspond plus aux réglages affichés.
    fn settings_changed(&mut self, cx: &mut Context<Self>) {
        if !self.busy() {
            self.status = Status::Idle;
        }
        cx.notify();
    }

    fn size_cm(&self, cx: &App) -> Result<(f64, f64), String> {
        Ok((
            parse(&self.width.read(cx).value(), "Largeur")?,
            parse(&self.height.read(cx).value(), "Hauteur")?,
        ))
    }

    /// Recalcule l'autre côté à partir de celui que l'utilisateur vient de changer.
    /// (`set_value` n'émet pas de `Change`, donc pas de boucle.)
    fn follow(&mut self, changed: Side, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ratio) = self.picture.as_ref().map(Picture::ratio) else {
            return;
        };
        let (source, target, k) = match changed {
            Side::Width => (&self.width, &self.height, ratio),
            Side::Height => (&self.height, &self.width, 1.0 / ratio),
        };
        if let Ok(v) = parse(&source.read(cx).value(), "") {
            target.update(cx, |state, cx| {
                state.set_value(field_text(v * k), window, cx)
            });
        }
    }

    /// Affiche entière dont le plus grand côté mesure `cm`.
    fn set_longest(&mut self, cm: f64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ratio) = self.picture.as_ref().map(Picture::ratio) else {
            return;
        };
        let (w, h) = if ratio >= 1.0 {
            (cm / ratio, cm)
        } else {
            (cm, cm * ratio)
        };
        self.width
            .update(cx, |s, cx| s.set_value(field_text(w), window, cx));
        self.height
            .update(cx, |s, cx| s.set_value(field_text(h), window, cx));
        self.linked = true;
        self.settings_changed(cx);
    }

    fn layout(&self, cx: &App) -> Result<Layout, String> {
        let (width, height) = self.size_cm(cx)?;
        Layout::new(Settings {
            width: width * 10.0,
            height: height * 10.0,
            margin: parse(&self.margin.read(cx).value(), "Marge")?,
            orientation: self.orientation,
            // Côtés liés : seul l'arrondi au millimètre diffère, invisible une fois étiré.
            fit: if self.linked { Fit::Stretch } else { self.fit },
            focus: self.focus,
        })
    }

    fn choose_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Choisir une image")
            .add_filter("Images", EXTENSIONS)
            .set_parent(window)
            .pick_file();
        cx.spawn_in(window, async move |this, cx| {
            if let Some(file) = dialog.await {
                let path = file.path().to_path_buf();
                let _ = this.update_in(cx, |this, window, cx| this.load(path, window, cx));
            }
        })
        .detach();
    }

    fn load(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.status = Status::Loading;
        cx.notify();
        let task = cx.background_executor().spawn({
            let path = path.clone();
            async move {
                pdf::load_image(&path).map(|img| {
                    let preview = make_preview(&img);
                    (Arc::new(img), preview)
                })
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok((pixels, preview)) => {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        let name = SharedString::from(name.into_owned());
                        // On garde l'ordre de grandeur choisi, jamais le format de l'ancienne image.
                        let longest = match (&this.picture, this.size_cm(cx)) {
                            (Some(_), Ok((w, h))) => w.max(h),
                            _ => 100.0,
                        };
                        let new = Picture {
                            name,
                            path,
                            pixels,
                            preview,
                        };
                        if let Some(old) = this.picture.replace(new) {
                            cx.drop_image(old.preview, Some(window));
                        }
                        this.focus = (0.5, 0.5);
                        this.status = Status::Idle;
                        this.set_longest(longest, window, cx);
                    }
                    Err(e) => this.status = Status::Failed(e.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(picture), Ok(layout)) = (&self.picture, self.layout(cx)) else {
            return;
        };
        let stem = picture
            .path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy();
        let s = &layout.settings;
        let name = format!("{stem} - {}x{} cm.pdf", pdf::cm(s.width), pdf::cm(s.height));
        let mut dialog = rfd::AsyncFileDialog::new()
            .set_title("Enregistrer le PDF")
            .add_filter("PDF", &["pdf"])
            .set_file_name(name)
            .set_parent(window);
        if let Some(dir) = picture.path.parent() {
            dialog = dialog.set_directory(dir);
        }
        let dialog = dialog.save_file();
        let (pixels, with_plan) = (picture.pixels.clone(), self.with_plan);
        self.status = Status::Exporting;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let status = match dialog.await {
                None => Status::Idle,
                Some(file) => {
                    let path = file.path().to_path_buf();
                    let task = cx.background_executor().spawn(async move {
                        let bytes = pdf::build_pdf(&pixels, &layout, with_plan)?;
                        save(&path, &bytes)?;
                        Ok::<_, String>(path)
                    });
                    match task.await {
                        Ok(path) => Status::Saved(path),
                        Err(e) => Status::Failed(e.into()),
                    }
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.status = status;
                cx.notify();
            });
        })
        .detach();
    }

    /// Échelle de l'aperçu, en pixels d'écran par mm d'affiche.
    fn preview_scale(&self, layout: &Layout, window: &Window) -> f64 {
        let view = window.viewport_size();
        let w = (f32::from(view.width) - SIDEBAR - 2.0 * PADDING).max(50.0) as f64;
        let banner = if self.update == Phase::Idle {
            0.0
        } else {
            BANNER
        };
        let h = (f32::from(view.height) - banner - BAR - 2.0 * PADDING).max(50.0) as f64;
        (w / layout.settings.width).min(h / layout.settings.height)
    }

    fn drag_to(&mut self, to: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let (Some(from), Some(picture), Ok(layout)) = (self.drag, &self.picture, self.layout(cx))
        else {
            return;
        };
        let k = self.preview_scale(&layout, window);
        let r = layout.image_rect(picture.pixels.width(), picture.pixels.height());
        let shift = |focus: f64, delta: Pixels, free: f64| {
            if free < -1e-6 {
                (focus + f32::from(delta) as f64 / k / free).clamp(0.0, 1.0)
            } else {
                focus
            }
        };
        self.focus = (
            shift(self.focus.0, to.x - from.x, layout.settings.width - r.w),
            shift(self.focus.1, to.y - from.y, layout.settings.height - r.h),
        );
        self.drag = Some(to);
        self.settings_changed(cx);
    }

    fn message(&self, cx: &App) -> Option<Div> {
        match &self.status {
            Status::Failed(e) => Some(
                h_flex()
                    .gap_2()
                    .items_start()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .size_4()
                            .flex_none()
                            .mt_0p5(),
                    )
                    .child(div().flex_1().min_w_0().child(e.clone())),
            ),
            _ => None,
        }
    }

    fn welcome(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let accent = cx.theme().primary;
        v_flex()
            .id("accueil")
            .size_full()
            .p_8()
            .bg(cx.theme().muted)
            .on_drop(cx.listener(Self::dropped))
            .child(
                v_flex()
                    .id("depot")
                    .size_full()
                    .items_center()
                    .justify_center()
                    .gap_6()
                    .rounded_xl()
                    .border_2()
                    .border_dashed()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .drag_over::<ExternalPaths>(move |style, _, _, _| {
                        style.border_color(accent).bg(accent.opacity(0.06))
                    })
                    .child(img(self.logo.clone()).size(px(88.0)))
                    .child(
                        v_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_3xl()
                                    .font_weight(FontWeight::BOLD)
                                    .child("Ton image en poster géant"),
                            )
                            .child(div().text_color(cx.theme().muted_foreground).child(
                                "PosterTiler la découpe en feuilles A4 à imprimer et à assembler.",
                            )),
                    )
                    .child(
                        Button::new("choisir")
                            .primary()
                            .icon(IconName::FolderOpen)
                            .label("Choisir une image")
                            .loading(self.status == Status::Loading)
                            .disabled(self.busy())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.choose_image(window, cx)),
                            ),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("ou dépose-la ici"),
                    )
                    .children(self.message(cx).map(|m| m.max_w(px(480.0))))
                    .child(self.version_button(cx)),
            )
    }

    fn dropped(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = paths.paths().first() {
            self.load(path.clone(), window, cx);
        }
    }

    fn sidebar(
        &self,
        picture: &Picture,
        layout: &Result<Layout, String>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let busy = self.busy();
        let title = |text: &'static str| div().font_weight(FontWeight::SEMIBOLD).child(text);
        let field = |label: &'static str, unit: &'static str, state: &Entity<InputState>| {
            v_flex()
                .flex_1()
                .gap_1()
                .child(div().text_sm().text_color(muted).child(label))
                .child(
                    Input::new(state)
                        .aria_label(label)
                        .disabled(busy)
                        .suffix(div().text_sm().text_color(muted).child(unit)),
                )
        };
        // Bouton d'un groupe où un seul choix est actif.
        let choice = |id: SharedString, label: SharedString, on: bool| {
            let b = Button::new(id)
                .flex_1()
                .label(label)
                .disabled(busy)
                .toggled(on);
            if on { b.primary() } else { b.outline() }
        };

        let longest = self.size_cm(cx).ok().map(|(w, h)| w.max(h));
        let presets = h_flex().gap_2().children(PRESETS.map(|cm| {
            let label = if cm < 100.0 {
                format!("{cm} cm")
            } else {
                format!("{} m", (cm / 100.0).to_string().replace('.', ","))
            };
            let on = self.linked && longest.is_some_and(|l| (l - cm).abs() < 0.05);
            choice(format!("taille-{cm}").into(), label.into(), on)
                .on_click(cx.listener(move |this, _, window, cx| this.set_longest(cm, window, cx)))
        }));

        let cropped = layout
            .as_ref()
            .ok()
            .filter(|l| l.settings.fit == Fit::Fill)
            .map(|l| {
                let r = l.image_rect(picture.pixels.width(), picture.pixels.height());
                (100.0 * (1.0 - l.settings.width * l.settings.height / (r.w * r.h))).round()
            });
        let framing = v_flex()
            .gap_2()
            .child(h_flex().gap_2().children(FITS.map(|(fit, label)| {
                choice(label.into(), label.into(), self.fit == fit).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.fit = fit;
                        this.settings_changed(cx);
                    },
                ))
            })))
            .children(cropped.filter(|p| *p >= 1.0).map(|p| {
                div().text_sm().text_color(muted).child(format!(
                    "{p} % de l'image est coupé. Fais glisser l'image pour choisir la partie visible."
                ))
            }));

        let options =
            v_flex()
                .gap_4()
                .child(
                    v_flex()
                        .gap_1()
                        .child(div().text_sm().text_color(muted).child("Sens des feuilles"))
                        .child(h_flex().gap_2().children(ORIENTATIONS.map(
                            |(orientation, label)| {
                                choice(label.into(), label.into(), self.orientation == orientation)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.orientation = orientation;
                                        this.settings_changed(cx);
                                    }))
                            },
                        ))),
                )
                .child(field("Marge de l'imprimante", "mm", &self.margin))
                .child(
                    Switch::new("plan")
                        .label("Ajouter un plan d'assemblage")
                        .checked(self.with_plan)
                        .on_click(cx.listener(|this, on: &bool, _, cx| {
                            this.with_plan = *on;
                            this.settings_changed(cx);
                        })),
                );

        let footer = match (&self.status, layout) {
            (Status::Saved(path), _) => v_flex()
                .gap_3()
                .child(
                    h_flex()
                        .gap_2()
                        .child(Icon::new(IconName::CircleCheck).size_5().text_color(cx.theme().primary))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child("Ton PDF est prêt")),
                )
                .child(div().text_sm().text_color(muted).child(
                    "Imprime-le à 100 % (taille réelle), coupe les marges blanches, puis assemble les feuilles dans l'ordre.",
                ))
                .child(Button::new("ouvrir").primary().label("Ouvrir le PDF").on_click({
                    let path = path.clone();
                    move |_, _, cx| cx.open_with_system(&path)
                }))
                .child(Button::new("dossier").outline().label("Afficher dans le dossier").on_click({
                    let path = path.clone();
                    move |_, _, cx| cx.reveal_path(&path)
                })),
            (_, layout) => v_flex()
                .gap_3()
                .child(match layout {
                    Ok(l) => {
                        let r = l.image_rect(picture.pixels.width(), picture.pixels.height());
                        let dpi = picture.pixels.width() as f64 / (r.w / 25.4);
                        v_flex()
                            .child(div().text_2xl().font_weight(FontWeight::BOLD).child(format!(
                                "{} feuille{} A4",
                                l.sheets(),
                                if l.sheets() > 1 { "s" } else { "" }
                            )))
                            .child(div().text_sm().text_color(muted).child(sharpness(dpi)))
                    }
                    Err(e) => {
                        v_flex().child(div().text_sm().text_color(cx.theme().danger).child(e.clone()))
                    }
                })
                .children(self.message(cx))
                .child(
                    Button::new("exporter")
                        .primary()
                        .label("Créer le PDF")
                        .loading(self.status == Status::Exporting)
                        .disabled(busy || layout.is_err())
                        .on_click(cx.listener(|this, _, window, cx| this.export(window, cx))),
                ),
        };

        v_flex()
            .w(px(SIDEBAR))
            .h_full()
            .flex_none()
            .border_r_1()
            .border_color(border)
            .child(
                h_flex()
                    .h(px(BAR))
                    .flex_none()
                    .px_5()
                    .gap_3()
                    .child(img(self.logo.clone()).size(px(28.0)))
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .child("PosterTiler"),
                    )
                    .child(div().flex_1())
                    .child(self.version_button(cx)),
            )
            .child(
                v_flex()
                    .id("reglages")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_5()
                    .py_3()
                    .gap_6()
                    .child(
                        h_flex()
                            .gap_3()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().child(picture.name.clone()))
                                    .child(div().text_sm().text_color(muted).child(format!(
                                        "{} × {} px",
                                        picture.pixels.width(),
                                        picture.pixels.height()
                                    ))),
                            )
                            .child(
                                Button::new("changer")
                                    .outline()
                                    .label("Changer")
                                    .loading(self.status == Status::Loading)
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.choose_image(window, cx)
                                    })),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap_3()
                            .child(title("Taille du poster"))
                            .child(presets)
                            .child(
                                h_flex()
                                    .gap_3()
                                    .child(field("Largeur", "cm", &self.width))
                                    .child(field("Hauteur", "cm", &self.height)),
                            )
                            .child(
                                Switch::new("proportions")
                                    .label("Garder l'image entière")
                                    .checked(self.linked)
                                    .on_click(cx.listener(|this, on: &bool, window, cx| {
                                        this.linked = *on;
                                        if *on {
                                            this.follow(Side::Width, window, cx);
                                        }
                                        this.settings_changed(cx);
                                    })),
                            )
                            .when(!self.linked, |el| el.child(framing)),
                    )
                    .child(
                        v_flex()
                            .gap_3()
                            .child(
                                h_flex()
                                    .id("options")
                                    .gap_2()
                                    .cursor_pointer()
                                    .child(title("Options d'impression"))
                                    .child(
                                        Icon::new(if self.show_options {
                                            IconName::ChevronDown
                                        } else {
                                            IconName::ChevronRight
                                        })
                                        .size_4()
                                        .text_color(muted),
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_options = !this.show_options;
                                        cx.notify();
                                    })),
                            )
                            .when(self.show_options, |el| el.child(options)),
                    ),
            )
            .child(footer.flex_none().p_5().border_t_1().border_color(border))
    }

    fn poster(
        &self,
        picture: &Picture,
        layout: &Layout,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let s = &layout.settings;
        let k = self.preview_scale(layout, window);
        let mm = |v: f64| px((v * k) as f32);
        let r = layout.image_rect(picture.pixels.width(), picture.pixels.height());
        let movable = s.fit == Fit::Fill && !self.busy();
        let tiles = if self.show_sheets {
            layout.tiles()
        } else {
            Vec::new()
        };

        div()
            .id("poster")
            .relative()
            .flex_none()
            .w(mm(s.width))
            .h(mm(s.height))
            .overflow_hidden()
            .bg(white())
            .shadow_lg()
            .when(movable, |el| {
                el.cursor_grab().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, e: &MouseDownEvent, _, _| this.drag = Some(e.position)),
                )
            })
            .child(
                img(picture.preview.clone())
                    .absolute()
                    .left(mm(r.x))
                    .top(mm(r.y))
                    .w(mm(r.w))
                    .h(mm(r.h))
                    .object_fit(ObjectFit::Fill),
            )
            .children(tiles.into_iter().map(|t| {
                let label = t.number.to_string();
                let fits = t.rect.w * k > 9.0 * label.len() as f64 + 8.0 && t.rect.h * k > 22.0;
                div()
                    .absolute()
                    .left(mm(t.rect.x))
                    .top(mm(t.rect.y))
                    .w(mm(t.rect.w))
                    .h(mm(t.rect.h))
                    // Un seul trait entre deux feuilles.
                    .when(t.col > 0, |el| el.border_l_1())
                    .when(t.row > 0, |el| el.border_t_1())
                    .border_color(white().opacity(0.9))
                    .when(fits, |el| {
                        el.child(
                            div()
                                .absolute()
                                .left_1()
                                .top_1()
                                .px_1()
                                .rounded_sm()
                                .bg(black().opacity(0.6))
                                .text_color(white())
                                .text_xs()
                                .child(label),
                        )
                    })
            }))
    }

    fn workspace(
        &self,
        picture: &Picture,
        layout: &Result<Layout, String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let accent = cx.theme().primary;
        let summary = match layout {
            Ok(l) => format!(
                "{} × {} cm",
                pdf::cm(l.settings.width),
                pdf::cm(l.settings.height)
            ),
            Err(_) => String::new(),
        };
        v_flex()
            .id("apercu")
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(cx.theme().muted)
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(accent.opacity(0.12)))
            .on_drop(cx.listener(Self::dropped))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, window, cx| {
                if e.pressed_button == Some(MouseButton::Left) {
                    this.drag_to(e.position, window, cx);
                } else {
                    this.drag = None;
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.drag = None),
            )
            .child(
                h_flex()
                    .h(px(BAR))
                    .flex_none()
                    .px_6()
                    .justify_between()
                    .child(div().text_color(muted).child(summary))
                    .child(
                        Switch::new("feuilles")
                            .label("Voir le découpage")
                            .checked(self.show_sheets)
                            .on_click(cx.listener(|this, on: &bool, _, cx| {
                                this.show_sheets = *on;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(match layout {
                        Ok(l) => self.poster(picture, l, window, cx).into_any_element(),
                        Err(_) => div()
                            .text_color(muted)
                            .child("Corrige la taille pour voir l'aperçu.")
                            .into_any_element(),
                    }),
            )
    }
}

impl Render for PosterTiler {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = div().flex_1().min_h_0().w_full().flex();
        let content = match &self.picture {
            None => content.child(self.welcome(cx)),
            Some(picture) => {
                let layout = self.layout(cx);
                content
                    .child(self.sidebar(picture, &layout, cx))
                    .child(self.workspace(picture, &layout, window, cx))
            }
        };
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .children(self.banner(cx))
            .child(content)
    }
}

fn apply_brand(cx: &mut App) {
    Theme::change(ThemeMode::Light, None, cx);
    Theme::update(cx, |theme| {
        let accent: Hsla = rgb(0x1F4FD8).into();
        let hover: Hsla = rgb(0x1A43B8).into();
        let active: Hsla = rgb(0x153799).into();
        theme.primary = accent;
        theme.primary_hover = hover;
        theme.primary_active = active;
        theme.primary_foreground = white();
        theme.button_primary = accent;
        theme.button_primary_hover = hover;
        theme.button_primary_active = active;
        theme.button_primary_foreground = white();
        theme.ring = accent;
        theme.foreground = rgb(0x18181B).into();
        theme.muted = rgb(0xF4F4F5).into();
        theme.muted_foreground = rgb(0x63636B).into();
        theme.border = rgb(0xE1E1E4).into();
    });
}

fn main() {
    // Lu par scripts/bundle-windows.sh avant d'empaqueter.
    if std::env::args_os().nth(1).is_some_and(|a| a == "--version") {
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout(), "postertiler {}", update::CURRENT);
        return;
    }
    // Une image passée en argument (ou déposée sur l'icône du .exe) est ouverte directement.
    let initial = std::env::args_os().nth(1).map(PathBuf::from);
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            apply_brand(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(
                    None,
                    size(px(1180.0), px(820.0)),
                    cx,
                )),
                window_min_size: Some(size(px(760.0), px(560.0))),
                titlebar: Some(TitlebarOptions {
                    title: Some("PosterTiler".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| {
                    let mut app = PosterTiler::new(window, cx);
                    if let Some(path) = initial {
                        app.load(path, window, cx);
                    }
                    app
                })
            })
            .detach_and_log_err(cx);
        });
}
