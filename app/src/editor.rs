//! Add/Edit game dialog: tabs for details, launch settings and art.
use crate::picker::ArtKind;
use crate::theme::{self, ACCENT, ACCENT_2, CARD, CARD_HI, TEXT, TEXT_DIM};
use crate::tint;
use crate::util::{self, opt};
use egui::{pos2, vec2, Color32, CornerRadius, Rect, RichText, Stroke, Ui, UiBuilder, Vec2};
use crossbeam_channel::{unbounded, Receiver};
use crate::lookup::{self, Compare, CompareOut, Hit, Src};
use gamut_core::igdb;
use gamut_core::vndb::VnDetails;
use gamut_core::model::{to_json, Link, PlayAction};
use gamut_core::{scrape, Config, Game, Source};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tab {
    General,
    Launch,
    Actions,
    Links,
    Media,
}

/// Space around the cards and between them, heights of the bars, and the cover's size in the header.
const PAD: f32 = 18.0;
const GAP: f32 = 16.0;
const HEADER: f32 = 100.0;
const FOOTER: f32 = 60.0;
const COVER: Vec2 = vec2(48.0, 72.0);
/// From a card's content to its bottom edge.
const CARD_BOTTOM: f32 = 15.0;

const TABS: [(Tab, &str); 5] =
    [(Tab::General, "General"), (Tab::Launch, "Launch"), (Tab::Actions, "Actions & scripts"), (Tab::Links, "Links & notes"), (Tab::Media, "Media")];

/// Completion statuses offered besides the ones already in the library.
const STATUSES: [&str; 8] = ["Not Played", "Plan to Play", "Playing", "Played", "Beaten", "Completed", "On Hold", "Abandoned"];

pub struct Editor {
    pub id: i64,
    pub source: Source,
    tab: Tab,
    pub name: String,
    pub exe: String,
    pub args: String,
    pub work_dir: String,
    specialk: Option<bool>,
    reshade: Option<bool>,
    dlss: Option<bool>,
    auto_hdr: bool,
    display: gamut_core::display::DisplayMode,
    /// Displays and their modes, read when the Launch tab first shows.
    monitors: Option<Vec<(gamut_core::display::Monitor, Vec<gamut_core::display::Mode>)>>,
    /// The game as opened (for ReShade's folder); and where Gamut installed ReShade, once looked up.
    orig: Game,
    rs_dir: Option<Option<std::path::PathBuf>>,
    pub description: String,
    developer: String,
    publisher: String,
    release: String,
    series: String,
    platform: String,
    store: String,
    completion: String,
    critic: String,
    community: String,
    genres: Vec<String>,
    tags: Vec<String>,
    genre_input: String,
    tag_input: String,
    pub cover_file: Option<std::path::PathBuf>,
    /// IGDB entry picked with "Fill from IGDB", saved as the game's match.
    pub igdb_pick: Option<i64>,
    /// JAST images to store on Save.
    pub jast_pick: Option<lookup::JastPick>,
    lookup: Option<Lookup>,
    compare: Option<Compare>,
    play_h: String,
    play_m: String,
    play_count: String,
    /// Cover and banner files, for the Media tab's previews.
    pub art_paths: Option<(std::path::PathBuf, std::path::PathBuf)>,
    art: Option<Art>,
    small: Option<Small>,
    filled: Option<String>,
    sort_name: String,
    user_score: String,
    notes: String,
    links: Vec<Link>,
    actions: Vec<PlayAction>,
    script_before: String,
    script_after: String,
    install_dir: String,
    install_size: Option<i64>,
    size_rx: Option<Receiver<i64>>,
    /// Shared ROM/game folders, so "Calculate" sizes only this game's files there.
    pub shared: std::collections::HashSet<std::path::PathBuf>,
    save_dir: String,
    manual: String,
    age_rating: String,
    region: String,
    features: String,
    save_rx: Option<Receiver<Result<Option<std::path::PathBuf>, String>>>,
    save_msg: Option<String>,
    /// Icon file to copy in on save; Some(None) removes the icon.
    pub icon_file: Option<Option<std::path::PathBuf>>,
    /// The current icon, for the Media tab.
    pub icon_path: Option<std::path::PathBuf>,
    icon_tex: Option<Option<egui::TextureHandle>>,
    icon_rx: Option<Receiver<Option<egui::ColorImage>>>,
}

enum Msg {
    Results(Result<Vec<Hit>, String>),
    /// A picked Steam/GOG/VNDB/DLsite entry's details (fetched after the pick).
    Details(Result<VnDetails, String>),
}

/// The "Fill from …" panel: a name search and its results.
struct Lookup {
    src: Src,
    query: String,
    results: Vec<Hit>,
    busy: bool,
    error: Option<String>,
    rx: Option<Receiver<Msg>>,
    /// The picked entry being previewed (and its IGDB id, saved as the match on fill).
    preview: Option<(VnDetails, Option<i64>)>,
    /// The previewed JAST entry's images.
    jast: Option<lookup::JastPick>,
}

/// Current cover/banner textures, decoded off the UI thread.
struct Art {
    rx: Receiver<(bool, Option<egui::ColorImage>)>,
    cover: Option<Option<egui::TextureHandle>>,
    hero: Option<Option<egui::TextureHandle>>,
}

/// The header's cover, loaded at its exact size off the UI thread. `path` is None when there's no cover.
struct Small {
    path: Option<std::path::PathBuf>,
    width: u32,
    rx: Option<Receiver<Option<egui::ColorImage>>>,
    tex: Option<egui::TextureHandle>,
}

/// Suggestion lists taken from the library (value, count).
pub struct Lists<'a> {
    pub platforms: &'a [(String, usize)],
    pub tags: &'a [(String, usize)],
    pub genres: &'a [(String, usize)],
    pub completions: &'a [(String, usize)],
    /// Set when IGDB credentials are configured.
    pub igdb: Option<&'a Config>,
}

pub enum EditorOutcome {
    Open,
    Cancel,
    Save,
    PickArt(i64, ArtKind),
}

fn list(v: &Option<String>) -> Vec<String> {
    v.as_deref().unwrap_or("").split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()
}

/// What an entry would fill, before it touches the form. Some(true) = Fill, Some(false) = Back.
fn preview(ui: &mut Ui, d: &VnDetails, src: &str) -> Option<bool> {
    let m = &d.meta;
    let desc = m.description.as_deref().unwrap_or("");
    let images = desc.lines().filter(|l| l.trim_start().starts_with(scrape::IMG_MARKER)).count();
    let text = scrape::text_only(desc);
    let date = m.release_date.as_deref().map(util::release);
    let score = |v: Option<i64>| v.map(|v| v.to_string());
    let tags = (!d.tags.is_empty()).then(|| d.tags.join(", "));
    let rows: [(&str, Option<String>); 8] = [
        ("Developer", m.developer.clone()),
        ("Publisher", m.publisher.clone()),
        ("Release date", date),
        ("Genres", m.genres.clone()),
        ("Series", m.series.clone()),
        ("Critic score", score(m.critic_score)),
        ("Community score", score(m.community_score)),
        ("Tags (added)", tags),
    ];
    let have = rows.iter().filter(|r| r.1.is_some()).count() + usize::from(!text.is_empty());
    let mut out = None;
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(&d.title).strong().size(15.0));
        ui.label(RichText::new(format!("· {src} has {have} of 9 fields")).color(TEXT_DIM()));
    });
    ui.add_space(4.0);
    egui::Grid::new("ed_preview").num_columns(2).spacing([14.0, 6.0]).min_col_width(110.0).show(ui, |ui| {
        for (label, v) in rows {
            ui.label(RichText::new(label).color(TEXT_DIM()));
            match v {
                Some(v) => ui.add(egui::Label::new(v).wrap()),
                None => ui.label(RichText::new("—").color(TEXT_DIM())),
            };
            ui.end_row();
        }
        ui.label(RichText::new("Description").color(TEXT_DIM()));
        if text.is_empty() {
            ui.label(RichText::new("—").color(TEXT_DIM()));
        } else {
            let pics = if images > 0 { format!(", {images} images") } else { String::new() };
            ui.label(RichText::new(format!("{} words{pics}", text.split_whitespace().count())).color(TEXT_DIM()));
        }
        ui.end_row();
    });
    if !text.is_empty() {
        egui::ScrollArea::vertical().id_salt("ed_preview_desc").max_height(120.0).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(&text).color(TEXT())).wrap());
        });
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if accent_button(ui, "Fill form").on_hover_text("Replace the form's fields with these (nothing is saved until Save)").clicked() {
            out = Some(true);
        }
        if ui.button("Back to results").clicked() {
            out = Some(false);
        }
    });
    out
}

impl Editor {
    pub fn new_custom() -> Self {
        Self::from_game(&Game::new_custom(String::new(), None))
    }

    pub fn from_game(g: &Game) -> Self {
        let s = |v: &Option<String>| v.clone().unwrap_or_default();
        let n = |v: Option<i64>| v.map(|x| x.to_string()).unwrap_or_default();
        Editor {
            id: g.id,
            source: g.source,
            tab: Tab::General,
            name: g.name.clone(),
            exe: s(&g.exe),
            args: s(&g.args),
            work_dir: s(&g.work_dir),
            specialk: g.specialk,
            reshade: g.reshade,
            dlss: g.dlss,
            auto_hdr: g.auto_hdr,
            display: g.display_mode().unwrap_or_default(),
            monitors: None,
            orig: g.clone(),
            rs_dir: None,
            description: s(&g.description),
            developer: s(&g.developer),
            publisher: s(&g.publisher),
            release: g.release_date.as_deref().map(util::release).unwrap_or_default(),
            series: s(&g.series),
            platform: s(&g.platform),
            store: s(&g.store),
            completion: s(&g.completion),
            critic: n(g.critic_score),
            community: n(g.community_score),
            genres: list(&g.genres),
            tags: list(&g.tags),
            genre_input: String::new(),
            tag_input: String::new(),
            cover_file: None,
            igdb_pick: None,
            jast_pick: None,
            lookup: None,
            compare: None,
            play_h: (g.playtime_min / 60).to_string(),
            play_m: (g.playtime_min % 60).to_string(),
            play_count: g.play_count.to_string(),
            art_paths: None,
            art: None,
            small: None,
            filled: None,
            sort_name: s(&g.sort_name),
            user_score: n(g.user_score),
            notes: s(&g.notes),
            links: g.links(),
            actions: g.actions(),
            script_before: s(&g.script_before),
            script_after: s(&g.script_after),
            install_dir: s(&g.install_dir),
            install_size: g.install_size,
            size_rx: None,
            shared: Default::default(),
            save_dir: s(&g.save_dir),
            manual: s(&g.manual),
            age_rating: s(&g.age_rating),
            region: s(&g.region),
            features: s(&g.features),
            save_rx: None,
            save_msg: None,
            icon_file: None,
            icon_path: None,
            icon_tex: None,
            icon_rx: None,
        }
    }

    /// Copies the fields edited since opening into `g` (a fresh read), so changes made meanwhile by syncs and
    /// scrapers to other fields stay.
    pub fn apply_to(&self, g: &mut Game) {
        let (mut base, mut mine) = (self.orig.clone(), self.orig.clone());
        Editor::from_game(&self.orig).fill(&mut base);
        self.fill(&mut mine);
        macro_rules! take {
            ($($f:ident),*) => { $( if mine.$f != base.$f { g.$f = mine.$f.clone(); } )* };
        }
        take!(
            name, exe, args, work_dir, specialk, reshade, dlss, auto_hdr, display, description, developer, publisher,
            release_date, series, platform, store, completion, critic_score, community_score, genres, tags, sort_name,
            user_score, notes, links, actions, script_before, script_after, install_dir, install_size, save_dir, manual,
            age_rating, region, features
        );
    }

    /// Copies every editor value into `g` (empty fields become NULL).
    fn fill(&self, g: &mut Game) {
        let score = |s: &str| s.trim().parse::<i64>().ok().map(|v| v.clamp(0, 100));
        let join = |v: &[String]| (!v.is_empty()).then(|| v.join(", "));
        g.name = self.name.trim().into();
        g.exe = opt(&self.exe);
        g.args = opt(&self.args);
        g.work_dir = opt(&self.work_dir);
        g.specialk = self.specialk;
        g.reshade = self.reshade;
        g.dlss = self.dlss;
        g.auto_hdr = self.auto_hdr;
        g.display = self.display.to_json();
        g.description = opt(&self.description);
        g.developer = opt(&self.developer);
        g.publisher = opt(&self.publisher);
        g.release_date = opt(&util::release_input(&self.release));
        g.series = opt(&self.series);
        g.platform = opt(&self.platform);
        g.store = opt(&self.store);
        g.completion = opt(&self.completion);
        g.critic_score = score(&self.critic);
        g.community_score = score(&self.community);
        g.genres = join(&self.genres);
        g.tags = join(&self.tags);
        g.sort_name = opt(&self.sort_name).filter(|s| *s != g.name);
        g.user_score = score(&self.user_score);
        g.notes = opt(&self.notes);
        let links: Vec<Link> = self
            .links
            .iter()
            .filter(|l| !l.url.trim().is_empty())
            .map(|l| Link { name: if l.name.trim().is_empty() { l.url.trim().into() } else { l.name.trim().into() }, url: l.url.trim().into() })
            .collect();
        g.links = to_json(&links);
        let actions: Vec<PlayAction> = self
            .actions
            .iter()
            .filter(|a| !a.path.trim().is_empty())
            .map(|a| PlayAction { name: if a.name.trim().is_empty() { "Action".into() } else { a.name.trim().into() }, ..a.clone() })
            .collect();
        g.actions = to_json(&actions);
        g.script_before = opt(&self.script_before);
        g.script_after = opt(&self.script_after);
        g.install_dir = opt(&self.install_dir);
        g.install_size = self.install_size;
        g.save_dir = opt(&self.save_dir);
        g.manual = opt(&self.manual);
        g.age_rating = opt(&self.age_rating);
        g.region = opt(&self.region);
        g.features = opt(&self.features);
    }

    /// Edited (playtime minutes, play count), each only when it differs from the game as opened.
    /// Steam reports its own playtime, so only the count is kept for Steam games.
    pub fn play_stats(&self) -> (Option<i64>, Option<i64>) {
        let n = |s: &str| s.trim().parse::<i64>().ok().filter(|v| *v >= 0);
        let mins = match self.source {
            Source::Steam => self.orig.playtime_min,
            _ => match (n(&self.play_h), n(&self.play_m)) {
                (Some(h), Some(m)) => h * 60 + m,
                _ => self.orig.playtime_min,
            },
        };
        let count = n(&self.play_count).unwrap_or(self.orig.play_count);
        ((mins != self.orig.playtime_min).then_some(mins), (count != self.orig.play_count).then_some(count))
    }

    pub fn reload_art(&mut self) {
        (self.art, self.small) = (None, None);
        if self.icon_file.is_none() {
            (self.icon_tex, self.icon_rx) = (None, None);
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, lists: &Lists) -> EditorOutcome {
        let size = popup_size(ctx.content_rect().size());
        let mut open = true;
        let mut out = EditorOutcome::Open;
        let frame = egui::Frame::new()
            .fill(theme::BG())
            .stroke(Stroke::new(1.0, theme::BORDER()))
            .corner_radius(12)
            .shadow(ctx.global_style().visuals.window_shadow);
        let r = theme::popup(ctx, egui::Id::unique("editor"), frame, Color32::TRANSPARENT, |ui| {
            ui.set_min_size(size);
            ui.set_max_size(size);
            let all = Rect::from_min_size(ui.cursor().min, size);
            let (head, rest) = all.split_top_bottom_at_y(all.top() + HEADER);
            let (body, foot) = rest.split_top_bottom_at_y(rest.bottom() - FOOTER);
            ui.scope_builder(UiBuilder::new().max_rect(head), |ui| tint::brand(|| self.header(ui, &mut open)));
            let tabs = Rect::from_min_max(body.min + vec2(PAD, 12.0), body.max - vec2(PAD, 0.0));
            let tabs = ui.scope_builder(UiBuilder::new().max_rect(tabs), |ui| self.tabs(ui)).response.rect;
            let body = body.with_min_y(tabs.bottom() + 12.0);
            ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
                let o = egui::ScrollArea::vertical().id_salt("ed_body").max_height(body.height()).auto_shrink([false, false]).show(ui, |ui| {
                    let margin = egui::Margin { left: PAD as i8, right: PAD as i8, top: 2, bottom: 14 };
                    egui::Frame::new().inner_margin(margin).show(ui, |ui| {
                        let bottom = ui.min_rect().top() + body.height() - 16.0;
                        match self.tab {
                            Tab::General => self.general(ui, lists, bottom),
                            Tab::Launch => self.launch(ui),
                            Tab::Actions => self.actions_tab(ui),
                            Tab::Links => self.links_tab(ui, bottom),
                            Tab::Media => return self.media(ui),
                        }
                        None
                    })
                    .inner
                });
                if let Some(o) = o.inner {
                    out = o;
                }
            });
            ui.scope_builder(UiBuilder::new().max_rect(foot), |ui| {
                if self.footer(ui, &mut open) {
                    out = EditorOutcome::Save;
                }
            });
        });
        if !open || crate::dialog::outside(&r) {
            EditorOutcome::Cancel
        } else {
            out
        }
    }

    /// The game's cover, name, completion and scores as they're typed, and the ✕.
    fn header(&mut self, ui: &mut Ui, open: &mut bool) {
        let rect = ui.max_rect();
        let ends = tint::ends(theme::PANEL(), tint::HEADER);
        let top = CornerRadius { nw: 11, ne: 11, sw: 0, se: 0 };
        ui.painter().rect_filled(rect, top, ends[1]);
        ui.painter().add(tint::fade(ui.ctx(), rect, top, ends[0], false));
        ui.painter().hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, theme::edge()));
        let x = Rect::from_min_size(pos2(rect.right() - PAD - 28.0, rect.top() + 14.0), vec2(28.0, 28.0));
        let r = ui.scope_builder(UiBuilder::new().max_rect(x), |ui| theme::x_button(ui, 28.0)).inner;
        if r.on_hover_text("Close (Esc)").clicked() || crate::dialog::esc(ui) {
            *open = false;
        }
        let cover = Rect::from_min_size(rect.min + vec2(PAD, (HEADER - COVER.y) / 2.0), COVER);
        self.small_cover(ui, cover);
        let side = Rect::from_min_max(pos2(cover.right() + 14.0, cover.top()), pos2(x.left() - 8.0, cover.bottom()));
        ui.scope_builder(UiBuilder::new().max_rect(side), |ui| {
            // Readable at both ends.
            let on = |c: Color32, ratio| ends.into_iter().fold(c, |c, bg| tint::legible(c, bg, ratio));
            ui.spacing_mut().item_spacing.y = 2.0;
            let (kind, unnamed) = if self.id == 0 { ("Add game", "New game") } else { ("Edit game", "No name") };
            ui.label(theme::caption(kind).color(on(TEXT_DIM(), 4.5)));
            let name = self.name.trim();
            let (name, color) = if name.is_empty() { (unnamed, on(TEXT_DIM(), 4.5)) } else { (name, TEXT()) };
            ui.add(egui::Label::new(RichText::new(name).font(theme::bold(theme::body() + 6.0)).color(color)).truncate().selectable(false));
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                if !self.completion.is_empty() {
                    let (dot, _) = ui.allocate_exact_size(vec2(9.0, 9.0), egui::Sense::hover());
                    ui.painter().circle_filled(dot.center(), 4.5, on(theme::completion_color(&self.completion), 3.0));
                    let text = egui::WidgetText::from(RichText::new(&self.completion).color(TEXT()));
                    // Leaves room for the scores.
                    let w = (ui.available_width() - scaled(350.0)).clamp(60.0, 180.0);
                    ui.label(text.into_galley(ui, Some(egui::TextWrapMode::Truncate), w, egui::TextStyle::Body));
                    ui.add_space(8.0);
                }
                for (label, v) in [("Yours", &self.user_score), ("Critics", &self.critic), ("Community", &self.community)] {
                    if let Some(v) = score(v) {
                        ui.label(RichText::new(label).color(on(TEXT_DIM(), 4.5)));
                        tint::badge(ui, &v.to_string(), crate::ui::details::score_color(v));
                        ui.add_space(4.0);
                    }
                }
            });
        });
    }

    /// The cover in `rect` (the picked file if there is one), or the name's first letter without one.
    fn small_cover(&mut self, ui: &mut Ui, rect: Rect) {
        let path = self.cover_file.clone().or_else(|| self.art_paths.as_ref().map(|p| p.0.clone()));
        let width = (rect.width() * ui.ctx().pixels_per_point()).round() as u32;
        if self.small.as_ref().is_none_or(|s| s.path != path || s.width != width) {
            let rx = path.clone().map(|p| {
                let (tx, rx) = unbounded();
                let ctx = ui.ctx().clone();
                std::thread::spawn(move || {
                    let _ = tx.send(p.exists().then(|| crate::thumbs::load_large(&p, width)).flatten());
                    ctx.request_repaint();
                });
                rx
            });
            self.small = Some(Small { path, width, rx, tex: None });
        }
        let Some(s) = self.small.as_mut() else { return };
        if let Some(img) = s.rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            s.tex = img.map(|i| ui.ctx().load_texture("ed_small", i, egui::TextureOptions::LINEAR));
            s.rx = None;
        }
        ui.painter().add(theme::card_shadow().as_shape(rect, 6));
        match &s.tex {
            Some(t) => {
                let uv = crate::ui::cover_uv(t.aspect_ratio(), rect.aspect_ratio());
                egui::Image::from_texture(t).uv(uv).corner_radius(6).paint_at(ui, rect);
            }
            None => {
                let [from, to] = tint::ends(CARD_HI(), tint::STRIP);
                ui.painter().rect_filled(rect, 6.0, to);
                ui.painter().add(tint::fade(ui.ctx(), rect, 6, from, true));
                // Not while it loads, or it would flash.
                if s.rx.is_none() {
                    let first = self.name.trim().chars().next().map_or("+".into(), |c| c.to_uppercase().to_string());
                    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, first, theme::bold(24.0), TEXT());
                }
            }
        }
        ui.painter().rect_stroke(rect, 6.0, Stroke::new(1.0, theme::edge()), egui::StrokeKind::Inside);
    }

    fn tabs(&mut self, ui: &mut Ui) {
        theme::toolbar(ui, |ui| {
            for (t, label) in TABS {
                let text = RichText::new(label).size(theme::body() + 1.0);
                if ui.add(egui::Button::selectable(self.tab == t, text).min_size(vec2(0.0, 30.0))).clicked() {
                    self.tab = t;
                }
            }
        });
    }

    /// Cancel and Save, always visible. True when Save was clicked.
    fn footer(&mut self, ui: &mut Ui, open: &mut bool) -> bool {
        let rect = ui.max_rect();
        let bottom = CornerRadius { nw: 0, ne: 0, sw: 11, se: 11 };
        ui.painter().rect_filled(rect, bottom, theme::PANEL());
        ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, theme::edge()));
        let inner = UiBuilder::new().max_rect(rect.shrink2(vec2(PAD, 0.0))).layout(egui::Layout::right_to_left(egui::Align::Center));
        ui.scope_builder(inner, |ui| {
            theme::raised_widgets(ui);
            if ui.add(egui::Button::new("Cancel").min_size(vec2(90.0, 36.0))).clicked() {
                *open = false;
            }
            let ok = !self.name.trim().is_empty();
            let text = RichText::new("Save").size(theme::body() + 1.0);
            tint::sized_button(ui, ok, text, vec2(120.0, 36.0), ACCENT(), ACCENT_2()).on_disabled_hover_text("A name is required").clicked()
        })
        .inner
    }

    /// `bottom` is where the last card ends if there's room.
    fn general(&mut self, ui: &mut Ui, lists: &Lists, bottom: f32) {
        self.lookup_panel(ui, lists.igdb);
        if ui.available_width() < 720.0 {
            self.details(ui, lists);
            gap(ui);
            self.progress(ui, lists, None);
        } else {
            let spacing = ui.spacing().item_spacing;
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                ui.columns(2, |cols| {
                    for c in cols.iter_mut() {
                        c.spacing_mut().item_spacing = spacing;
                    }
                    self.details(&mut cols[0], lists);
                    // Both cards end at the same height.
                    let bottom = cols[0].min_rect().bottom();
                    self.progress(&mut cols[1], lists, Some(bottom));
                });
            });
        }
        gap(ui);
        theme::card(ui, "Genres & tags", |ui| {
            ui.label(RichText::new("Genres").color(TEXT_DIM()));
            chips(ui, "ed_genres", &mut self.genres, &mut self.genre_input, lists.genres, "Add genre…", true);
            ui.add_space(6.0);
            ui.label(RichText::new("Tags").color(TEXT_DIM()));
            chips(ui, "ed_tags", &mut self.tags, &mut self.tag_input, lists.tags, "Add tag…", true);
        });
        gap(ui);
        theme::card(ui, "Description", |ui| {
            let h = (bottom - CARD_BOTTOM - ui.cursor().top()).max(220.0);
            egui::ScrollArea::vertical().id_salt("ed_desc").min_scrolled_height(h).max_height(h).show(ui, |ui| {
                field_ui(ui, |ui| {
                    ui.add_sized(
                        vec2(ui.available_width(), h),
                        egui::TextEdit::multiline(&mut self.description).hint_text("No description"),
                    )
                });
            });
        });
    }

    fn details(&mut self, ui: &mut Ui, lists: &Lists) {
        theme::card(ui, "Details", |ui| {
            row(ui, "Name", |ui| text(ui, &mut self.name, 0.0, ""));
            row(ui, "Sorting name", |ui| text(ui, &mut self.sort_name, 0.0, "sorts by the name when empty"));
            row(ui, "Platform", |ui| suggest(ui, "ed_platform", &mut self.platform, lists.platforms, "PC (Windows)"));
            row(ui, "Store", |ui| text(ui, &mut self.store, 0.0, "e.g. GOG, PlayStation"));
            row(ui, "Developer", |ui| text(ui, &mut self.developer, 0.0, ""));
            row(ui, "Publisher", |ui| text(ui, &mut self.publisher, 0.0, ""));
            row(ui, "Release date", |ui| text(ui, &mut self.release, 0.0, "DD/MM/YYYY"));
            row(ui, "Series", |ui| text(ui, &mut self.series, 0.0, ""));
            row(ui, "Age rating", |ui| text(ui, &mut self.age_rating, 0.0, "e.g. PEGI 16, ESRB M"));
            row(ui, "Region", |ui| text(ui, &mut self.region, 0.0, "e.g. Europe"));
            row(ui, "Features", |ui| text(ui, &mut self.features, 0.0, "e.g. Single Player, Controller Support"));
        });
    }

    fn progress(&mut self, ui: &mut Ui, lists: &Lists, bottom: Option<f32>) {
        theme::card(ui, "Progress & scores", |ui| {
            if let Some(b) = bottom {
                ui.set_min_height(b - CARD_BOTTOM - ui.cursor().top());
            }
            let steam = self.source == Source::Steam;
            row(ui, "Time played", |ui| {
                ui.add_enabled_ui(!steam, |ui| {
                    ui.horizontal(|ui| {
                        short(ui, &mut self.play_h, "");
                        ui.label(RichText::new("h").color(TEXT_DIM()));
                        short(ui, &mut self.play_m, "");
                        ui.label(RichText::new("m").color(TEXT_DIM()));
                    });
                })
                .response
                .on_disabled_hover_text("Steam keeps this game's playtime; Gamut takes it from Steam.");
            });
            row(ui, "Play count", |ui| short(ui, &mut self.play_count, "0"));
            row(ui, "Completion", |ui| completion(ui, &mut self.completion, lists.completions));
            row(ui, "Your score", |ui| short(ui, &mut self.user_score, "0–100"));
            row(ui, "Critic score", |ui| short(ui, &mut self.critic, "0–100"));
            row(ui, "Community score", |ui| short(ui, &mut self.community, "0–100"));
        });
    }

    /// "Fill from Steam/GOG/IGDB/VNDB/DLsite…": search by name, preview an entry, then fill the form with it.
    fn lookup_panel(&mut self, ui: &mut Ui, cfg: Option<&Config>) {
        if let Some(c) = self.compare.as_mut() {
            let mut out = None;
            theme::card(ui, "Compare all", |ui| out = c.show(ui, cfg));
            match out {
                Some(CompareOut::Apply(p)) => {
                    self.apply_picked(p);
                    self.compare = None;
                }
                Some(CompareOut::Close) => self.compare = None,
                None => {}
            }
            gap(ui);
            return;
        }
        if let Some(s) = self.lookup.as_mut() {
            if let Some(m) = s.rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
                s.busy = false;
                s.rx = None;
                match m {
                    Msg::Results(Ok(v)) => (s.results, s.error) = (v, None),
                    Msg::Results(Err(e)) => (s.results, s.error) = (Vec::new(), Some(e)),
                    Msg::Details(Ok(d)) => s.preview = Some((d, None)),
                    Msg::Details(Err(e)) => s.error = Some(e),
                }
            }
        }
        let mut search = false;
        let mut fetch = None;
        let mut fill = None;
        let srcs = Src::ALL;
        let hint = Src::hint;
        match self.lookup.as_mut() {
            None => {
                theme::toolbar(ui, |ui| {
                    theme::raised_widgets(ui);
                    ui.add_space(6.0);
                    ui.label("Fill from");
                    for src in srcs {
                        let on = src != Src::Igdb || cfg.is_some();
                        let r = ui
                            .add_enabled(on, egui::Button::new(format!("{}…", src.name())))
                            .on_hover_text(format!("Search {} and preview what it has", hint(src)))
                            .on_disabled_hover_text("Add IGDB credentials in Settings to look games up there.");
                        if r.clicked() {
                            let query = igdb::search_name(&self.name);
                            self.lookup = Some(Lookup { src, query, results: Vec::new(), busy: false, error: None, rx: None, preview: None, jast: None });
                            search = true;
                        }
                    }
                    if accent_button(ui, "Compare all…").on_hover_text("Search every source at once, side by side, and mix fields between them").clicked() {
                        let year = util::release_input(&self.release).get(..4).and_then(|y| y.parse().ok());
                        self.compare = Some(Compare::new(ui.ctx(), cfg, &self.name, &self.platform, year));
                    }
                    if let Some(f) = &self.filled {
                        ui.label(f);
                    }
                });
            }
            Some(s) => {
                let mut close = false;
                theme::card(ui, "Fill from", |ui| {
                    let w = ui.available_width().min(300.0);
                    ui.horizontal_wrapped(|ui| {
                        // Accent on accent is hard to read.
                        ui.visuals_mut().selection.stroke.color = TEXT();
                        // Switching source keeps the query, so the same game can be compared across sources.
                        for src in srcs {
                            let on = src != Src::Igdb || cfg.is_some();
                            let r = ui.add_enabled(on && !s.busy, egui::Button::selectable(s.src == src, src.name()));
                            if r.on_hover_text(hint(src)).clicked() && s.src != src {
                                (s.src, s.results, s.preview) = (src, Vec::new(), None);
                                search = true;
                            }
                        }
                        let r = field_ui(ui, |ui| ui.add(egui::TextEdit::singleline(&mut s.query).desired_width(w).hint_text("Game name")));
                        if ui.button("Search").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                            s.preview = None;
                            search = true;
                        }
                        if ui.button("Close").clicked() {
                            close = true;
                        }
                        if s.busy {
                            ui.add(egui::Spinner::new().size(14.0));
                        }
                    });
                    if let Some(e) = &s.error {
                        ui.label(RichText::new(e).color(theme::DANGER_TEXT()));
                    }
                    if let Some((d, igdb_id)) = &s.preview {
                        if let Some(j) = s.jast.as_mut() {
                            j.ui(ui);
                        }
                        match preview(ui, d, s.src.name()) {
                            Some(true) => fill = Some((d.clone(), *igdb_id, s.src.name(), s.jast.clone().filter(|j| j.any()))),
                            Some(false) => s.preview = None,
                            None => {}
                        }
                        return;
                    }
                    if s.error.is_none() && !s.busy && s.results.is_empty() {
                        ui.label(RichText::new("Nothing found. Try a shorter or different name.").color(TEXT_DIM()));
                    }
                    let mut picked = None;
                    egui::ScrollArea::vertical().id_salt("ed_lookup").max_height(220.0).show(ui, |ui| {
                        for (i, h) in s.results.iter().enumerate() {
                            let r = ui.add_enabled(!s.busy, egui::Button::selectable(false, h.label()));
                            if r.on_hover_text("Preview this entry").clicked() {
                                picked = Some(i);
                            }
                        }
                    });
                    s.jast = None;
                    match picked.map(|i| s.results[i].clone()) {
                        // JAST hits carry their details too.
                        Some(Hit::Jast(g)) => {
                            s.jast = Some(lookup::JastPick::new(&g));
                            s.preview = Some((g.details, None));
                        }
                        // IGDB hits already carry their details.
                        Some(Hit::Igdb(g)) => {
                            let id = g.id;
                            s.preview = Some((VnDetails { title: g.name, meta: g.meta, tags: Vec::new() }, Some(id)));
                        }
                        Some(h) => fetch = Some(h),
                        None => {}
                    }
                });
                if close {
                    self.lookup = None;
                }
            }
        }
        if let Some((d, igdb_id, src, jast)) = fill {
            self.fill_details(&d, src);
            // A later fill from elsewhere drops an earlier IGDB pick, like JAST's.
            self.igdb_pick = igdb_id;
            self.set_jast(jast);
            self.lookup = None;
        }
        if let Some(s) = self.lookup.as_mut().filter(|_| search || fetch.is_some()) {
            let (tx, rx) = unbounded();
            let (cfg, q, src, ctx) = (cfg.cloned(), s.query.trim().to_string(), s.src, ui.ctx().clone());
            (s.busy, s.error, s.rx) = (true, None, Some(rx));
            std::thread::spawn(move || {
                let err = |e: anyhow::Error| format!("{e:#}");
                let msg = match fetch {
                    Some(h) => Msg::Details(lookup::fetch_details(h).map_err(err)),
                    None => Msg::Results(lookup::search(src, cfg.as_ref(), &q).map_err(err)),
                };
                let _ = tx.send(msg);
                ctx.request_repaint();
            });
        }
        gap(ui);
    }

    /// Replaces the form's details with an entry's (fields it lacks stay); its tags are added.
    fn fill_details(&mut self, d: &VnDetails, src: &str) {
        if self.name.trim().is_empty() {
            self.name = d.title.clone();
        }
        self.fill_meta(&d.meta);
        self.add_tags(&d.tags);
        self.filled = Some(format!("Filled from {src}: {}. Review and Save.", d.title));
    }

    fn apply_picked(&mut self, p: lookup::Picked) {
        self.fill_meta(&p.meta);
        self.add_tags(&p.tags);
        self.igdb_pick = p.igdb_id;
        self.filled = Some(format!("Filled from {}. Review and Save.", p.label));
        self.set_jast(p.jast);
    }

    /// Notes JAST images for Save, and says so.
    fn set_jast(&mut self, j: Option<lookup::JastPick>) {
        if let (Some(j), Some(f)) = (&j, self.filled.as_mut()) {
            *f = f.replace("Review and Save.", &format!("Save also stores its {}.", j.summary()));
        }
        // A later fill from elsewhere drops earlier JAST images: the note would no longer mention them.
        self.jast_pick = j;
    }

    fn add_tags(&mut self, tags: &[String]) {
        for t in tags {
            if !self.tags.iter().any(|x| x.eq_ignore_ascii_case(t)) {
                self.tags.push(t.clone());
            }
        }
    }

    fn fill_meta(&mut self, m: &gamut_core::model::Metadata) {
        let set = |field: &mut String, v: &Option<String>| {
            if let Some(v) = v.as_deref().filter(|v| !v.trim().is_empty()) {
                *field = v.to_string();
            }
        };
        set(&mut self.description, &m.description);
        set(&mut self.developer, &m.developer);
        set(&mut self.publisher, &m.publisher);
        set(&mut self.series, &m.series);
        if let Some(d) = &m.release_date {
            self.release = util::release(d);
        }
        if let Some(c) = m.critic_score {
            self.critic = c.to_string();
        }
        if let Some(c) = m.community_score {
            self.community = c.to_string();
        }
        if m.genres.is_some() {
            self.genres = list(&m.genres);
        }
    }

    fn launch(&mut self, ui: &mut Ui) {
        theme::card(ui, "Files and folders", |ui| {
            if self.source == Source::Steam {
                ui.label(theme::hint("Steam games start through Steam; executable and arguments are set there."));
            } else {
                row(ui, "Executable", |ui| {
                    text(ui, &mut self.exe, BROWSE, "exe, shortcut or URL");
                    if ui.button("Browse…").clicked() {
                        if let Some(p) = rfd::FileDialog::new()
                            .add_filter("Programs", &["exe", "bat", "cmd", "lnk", "url"])
                            .add_filter("All files", &["*"])
                            .pick_file()
                        {
                            if self.name.trim().is_empty() {
                                if let Some(stem) = p.file_stem() {
                                    self.name = stem.to_string_lossy().into();
                                }
                            }
                            self.exe = p.to_string_lossy().into();
                        }
                    }
                });
                row(ui, "Arguments", |ui| text(ui, &mut self.args, 0.0, ""));
                row(ui, "Working folder", |ui| text(ui, &mut self.work_dir, 0.0, "defaults to the exe's folder"));
            }
            self.install_section(ui);
        });
        gap(ui);
        theme::card(ui, "Display, HDR and mods", |ui| {
            row(ui, "Display", |ui| self.display_row(ui));
            row(ui, "HDR", |ui| {
                ui.checkbox(&mut self.auto_hdr, "Turn Windows HDR on while this game runs");
            });
            row(ui, "Special K", |ui| {
                const OPTS: [(Option<bool>, &str); 3] =
                    [(None, "Use the global setting"), (Some(true), "Always inject"), (Some(false), "Never inject")];
                let shown = OPTS.iter().find(|o| o.0 == self.specialk).map_or("", |o| o.1);
                combo(ui, "ed_sk", shown, 220.0, |ui| {
                    for (v, l) in OPTS {
                        ui.selectable_value(&mut self.specialk, v, l);
                    }
                });
            });
            row(ui, "ReShade", |ui| {
                const OPTS: [(Option<bool>, &str); 3] =
                    [(None, "Use the global setting"), (Some(true), "Install on first start"), (Some(false), "Never install")];
                let shown = OPTS.iter().find(|o| o.0 == self.reshade).map_or("", |o| o.1);
                combo(ui, "ed_rs", shown, 220.0, |ui| {
                    for (v, l) in OPTS {
                        ui.selectable_value(&mut self.reshade, v, l);
                    }
                });
                let dir = self.rs_dir.get_or_insert_with(|| gamut_core::reshade::installed_dir(&self.orig)).clone();
                if let Some(d) = dir {
                    if ui.button("Remove ReShade").on_hover_text(format!("Deletes the ReShade files Gamut added in {}", d.display())).clicked() {
                        match gamut_core::reshade::uninstall(&self.orig) {
                            Ok(_) => self.rs_dir = Some(None),
                            Err(e) => log::warn!("removing ReShade failed: {e:#}"),
                        }
                    }
                }
            });
            row(ui, "DLSS files", |ui| {
                const OPTS: [(Option<bool>, &str); 3] =
                    [(None, "Use the global setting"), (Some(true), "Update before each start"), (Some(false), "Keep the game's own")];
                let shown = OPTS.iter().find(|o| o.0 == self.dlss).map_or("", |o| o.1);
                combo(ui, "ed_dlss", shown, 220.0, |ui| {
                    for (v, l) in OPTS {
                        ui.selectable_value(&mut self.dlss, v, l);
                    }
                });
            });
        });
    }

    /// Install folder and size, and the save folder.
    fn install_section(&mut self, ui: &mut Ui) {
        if let Some(b) = self.size_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            (self.install_size, self.size_rx) = (Some(b), None);
        }
        if let Some(r) = self.save_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.save_rx = None;
            self.save_msg = match r {
                Ok(Some(p)) => {
                    self.save_dir = p.display().to_string();
                    None
                }
                Ok(None) => Some("PCGamingWiki lists save locations, but none exist on this PC.".into()),
                Err(e) => Some(format!("Not found on PCGamingWiki ({e}).")),
            };
        }
        let steam = self.source == Source::Steam;
        row(ui, "Install folder", |ui| {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(!steam, |ui| text(ui, &mut self.install_dir, if steam { 0.0 } else { BROWSE }, "the game's folder"))
                    .response
                    .on_disabled_hover_text("Steam keeps this up to date.");
                if !steam && ui.button("Browse…").clicked() {
                    if let Some(p) = rfd::FileDialog::new().pick_folder() {
                        self.install_dir = p.display().to_string();
                    }
                }
            });
        });
        row(ui, "Size", |ui| {
            ui.horizontal(|ui| {
                let dir = self.folder();
                ui.label(self.install_size.map(gamut_core::format_size).unwrap_or_else(|| "—".into()));
                if self.size_rx.is_some() {
                    ui.spinner();
                } else if ui.add_enabled(dir.is_some(), egui::Button::new("Recalculate")).clicked() {
                    let (tx, rx) = unbounded();
                    let ctx = ui.ctx().clone();
                    let mut g = self.orig.clone();
                    g.install_dir = opt(&self.install_dir).or(g.install_dir);
                    g.exe = opt(&self.exe).or(g.exe);
                    g.args = opt(&self.args).or(g.args);
                    let shared = self.shared.clone();
                    std::thread::spawn(move || {
                        let _ = tx.send(gamut_core::game_size(&g, &shared).unwrap_or(0));
                        ctx.request_repaint();
                    });
                    self.size_rx = Some(rx);
                }
            });
        });
        row(ui, "Save folder", |ui| {
            ui.horizontal(|ui| {
                text(ui, &mut self.save_dir, BROWSE + 60.0, "where the game keeps its saves");
                if ui.button("Browse…").clicked() {
                    if let Some(p) = rfd::FileDialog::new().pick_folder() {
                        self.save_dir = p.display().to_string();
                    }
                }
                if self.save_rx.is_some() {
                    ui.spinner();
                } else if ui.button("Find").on_hover_text("Look up the save location on PCGamingWiki").clicked() {
                    let (tx, rx) = unbounded();
                    let ctx = ui.ctx().clone();
                    let mut g = self.orig.clone();
                    g.install_dir = opt(&self.install_dir).or(g.install_dir);
                    std::thread::spawn(move || {
                        let _ = tx.send(gamut_core::pcgw::find_save_dir(&g).map_err(|e| format!("{e:#}")));
                        ctx.request_repaint();
                    });
                    (self.save_rx, self.save_msg) = (Some(rx), None);
                }
            });
        });
        if let Some(m) = &self.save_msg {
            ui.label(theme::hint(m));
        }
        row(ui, "Manual", |ui| {
            ui.horizontal(|ui| {
                text(ui, &mut self.manual, BROWSE, "web link or document (PDF…)");
                if ui.button("Browse…").clicked() {
                    if let Some(p) = rfd::FileDialog::new().add_filter("Documents", &["pdf", "txt", "htm", "html", "chm", "rtf", "doc", "docx", "epub", "md", "png", "jpg", "jpeg", "cbz"]).pick_file() {
                        self.manual = p.display().to_string();
                    }
                }
            });
        });
    }

    /// The folder the size is measured in. Not checked on disk: this runs every frame (the worker reports 0 if it's gone).
    fn folder(&self) -> Option<std::path::PathBuf> {
        let mut g = self.orig.clone();
        g.install_dir = opt(&self.install_dir).or(g.install_dir);
        g.exe = opt(&self.exe).or(g.exe);
        g.folder()
    }

    /// Resolution / refresh rate / screen while the game runs; restored when it exits.
    fn display_row(&mut self, ui: &mut Ui) {
        use gamut_core::display::{self, short};
        let mons = self.monitors.get_or_insert_with(|| display::monitors().into_iter().map(|m| { let v = display::modes(&m.device); (m, v) }).collect());
        let d = &mut self.display;
        let label = |m: &display::Monitor| {
            let main = if m.primary { " (main)" } else { "" };
            if m.name.is_empty() { format!("{}{main}", short(&m.device)) } else { format!("{} · {}{main}", short(&m.device), m.name) }
        };
        let cur = mons.iter().find(|(m, _)| m.device == d.device).or_else(|| mons.iter().find(|(m, _)| m.primary));
        ui.vertical(|ui| {
            ui.horizontal_wrapped(|ui| {
                let screen = if d.device.is_empty() { "Main display".to_string() } else { cur.map_or(short(&d.device).to_string(), |(m, _)| label(m)) };
                combo(ui, "disp_dev", &screen, 200.0, |ui| {
                    ui.selectable_value(&mut d.device, String::new(), "Main display");
                    for (m, _) in mons.iter() {
                        ui.selectable_value(&mut d.device, m.device.clone(), label(m));
                    }
                });
                let modes: &[display::Mode] = cur.map_or(&[], |(_, v)| v.as_slice());
                let mut sizes: Vec<(u32, u32)> = modes.iter().map(|m| (m.width, m.height)).collect();
                sizes.dedup();
                let res = if d.width == 0 { "Same resolution".to_string() } else { format!("{}×{}", d.width, d.height) };
                combo(ui, "disp_res", &res, 140.0, |ui| {
                    if ui.selectable_label(d.width == 0, "Same resolution").clicked() {
                        (d.width, d.height) = (0, 0);
                    }
                    for (w, h) in sizes {
                        if ui.selectable_label((d.width, d.height) == (w, h), format!("{w}×{h}")).clicked() {
                            (d.width, d.height) = (w, h);
                        }
                    }
                });
                let (w, h) = if d.width > 0 { (d.width, d.height) } else { cur.map_or((0, 0), |(m, _)| (m.current.width, m.current.height)) };
                let mut rates: Vec<u32> = modes.iter().filter(|m| (m.width, m.height) == (w, h)).map(|m| m.hz).collect();
                rates.sort_unstable_by(|a, b| b.cmp(a));
                rates.dedup();
                let hz = if d.hz == 0 { "Same refresh rate".to_string() } else { format!("{} Hz", d.hz) };
                combo(ui, "disp_hz", &hz, 130.0, |ui| {
                    ui.selectable_value(&mut d.hz, 0, "Same refresh rate");
                    for r in rates {
                        ui.selectable_value(&mut d.hz, r, format!("{r} Hz"));
                    }
                });
            });
            ui.label(theme::hint("Switched when the game starts and put back when it exits (not if another game already changed it)."));
        });
    }

    fn actions_tab(&mut self, ui: &mut Ui) {
        theme::card(ui, "Other ways to start it", |ui| {
            ui.label(theme::hint(
                "Show up next to Play (mod managers, config tools, other versions). \"Counts as playing\" tracks time and applies Special K, ReShade and HDR. \"Use for Play button\" makes Play run this action instead of the game's exe, always counted as playing (only one per game).",
            ));
            ui.add_space(4.0);
            let mut remove = None;
            let mut make_default = None;
            // Darker than the card, so the fields' and buttons' edges stay clear.
            let fill = CARD().lerp_to_gamma(theme::well(), 0.45);
            for (i, a) in self.actions.iter_mut().enumerate() {
                theme::item().fill(fill).inner_margin(10).show(ui, |ui| {
                    let w = ui.available_width();
                    ui.set_width(w);
                    ui.horizontal_wrapped(|ui| {
                        field(ui, &mut a.name, 180.0, "Name");
                        field(ui, &mut a.path, (w - scaled(366.0)).max(150.0), "exe, file or URL");
                        if ui.button("Browse…").clicked() {
                            if let Some(p) = rfd::FileDialog::new().pick_file() {
                                if a.name.trim().is_empty() {
                                    a.name = p.file_stem().unwrap_or_default().to_string_lossy().into();
                                }
                                a.path = p.display().to_string();
                            }
                        }
                        if ui.button("Remove").clicked() {
                            remove = Some(i);
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        field(ui, &mut a.args, w.min(300.0), "Arguments");
                        field(ui, &mut a.work_dir, w.min(280.0), "Working folder (default: its folder)");
                        let mut track = a.track || a.default;
                        if ui.add_enabled(!a.default, egui::Checkbox::new(&mut track, "Counts as playing")).changed() {
                            a.track = track;
                        }
                        if ui.checkbox(&mut a.default, "Use for Play button").changed() && a.default {
                            make_default = Some(i);
                        }
                    });
                });
            }
            if let Some(i) = remove {
                self.actions.remove(i);
            }
            if let Some(i) = make_default {
                for (j, o) in self.actions.iter_mut().enumerate() {
                    if j != i {
                        o.default = false;
                    }
                }
            }
            if ui.button("Add action").clicked() {
                self.actions.push(PlayAction::default());
            }
        });
        gap(ui);
        theme::card(ui, "Scripts", |ui| {
            ui.label(theme::hint(
                "PowerShell. Before: runs and is waited for (up to 2 minutes) before the game starts. After: runs when the game exits. \
                 $env:GAMUT_GAME_NAME, GAMUT_GAME_DIR and GAMUT_GAME_EXE are set.",
            ));
            for (label, s) in [("Before starting", &mut self.script_before), ("After exiting", &mut self.script_after)] {
                ui.add_space(4.0);
                ui.label(label);
                field_ui(ui, |ui| {
                    ui.add(egui::TextEdit::multiline(s).code_editor().desired_rows(5).desired_width(f32::INFINITY).hint_text("e.g. Start-Process \"C:\\Tools\\DSX.exe\""))
                });
            }
        });
    }

    fn links_tab(&mut self, ui: &mut Ui, bottom: f32) {
        theme::card(ui, "Links", |ui| {
            ui.label(theme::hint("Shown in the details view, after Steam store, PCGamingWiki, HowLongToBeat and the other automatic ones."));
            ui.add_space(4.0);
            let w = ui.available_width();
            let (mut remove, mut swap) = (None, None);
            let n = self.links.len();
            for (i, l) in self.links.iter_mut().enumerate() {
                ui.horizontal_wrapped(|ui| {
                    field(ui, &mut l.name, 180.0, "Name");
                    field(ui, &mut l.url, (w - scaled(392.0)).max(150.0), "https://…");
                    if ui.add_enabled(i > 0, egui::Button::new("Up")).clicked() {
                        swap = Some(i - 1);
                    }
                    if ui.add_enabled(i + 1 < n, egui::Button::new("Down")).clicked() {
                        swap = Some(i);
                    }
                    if ui.button("Remove").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = swap {
                self.links.swap(i, i + 1);
            }
            if let Some(i) = remove {
                self.links.remove(i);
            }
            if ui.button("Add link").clicked() {
                self.links.push(Link::default());
            }
        });
        gap(ui);
        theme::card(ui, "Notes", |ui| {
            let size = vec2(ui.available_width(), (bottom - CARD_BOTTOM - ui.cursor().top()).max(180.0));
            field_ui(ui, |ui| {
                ui.add_sized(size, egui::TextEdit::multiline(&mut self.notes).hint_text("Anything you want to remember about this game"))
            });
        });
    }

    fn media(&mut self, ui: &mut Ui) -> Option<EditorOutcome> {
        let mut out = None;
        if self.id == 0 {
            theme::card(ui, "Cover", |ui| {
                ui.label(theme::hint("Pick a cover file now, or search for art after saving."));
                ui.horizontal(|ui| {
                    if ui.button("Choose cover file…").clicked() {
                        self.cover_file = rfd::FileDialog::new().add_filter("Images", &["jpg", "jpeg", "png", "webp"]).pick_file();
                    }
                    let t = self.cover_file.as_ref().map_or("none".into(), |p| p.file_name().unwrap_or_default().to_string_lossy().to_string());
                    ui.add(egui::Label::new(RichText::new(t).color(TEXT_DIM())).truncate());
                });
            });
            return None;
        }
        ui.label(theme::hint("Search SteamGridDB, IGDB, VNDB and Steam, or use a file from your PC."));
        ui.add_space(4.0);
        self.poll_art(ui.ctx());
        let cover = vec2(200.0, 300.0);
        let (all, cover_w) = (ui.available_width(), cover.x + 30.0);
        let wide = all - cover_w - GAP >= 360.0;
        let layout = if wide { egui::Layout::left_to_right(egui::Align::Min) } else { egui::Layout::top_down(egui::Align::Min) };
        ui.with_layout(layout, |ui| {
            let spacing = std::mem::replace(&mut ui.spacing_mut().item_spacing, Vec2::splat(GAP));
            let column = |ui: &mut Ui, w: f32, add: &mut dyn FnMut(&mut Ui)| {
                ui.allocate_ui_with_layout(vec2(w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_width(w);
                    ui.spacing_mut().item_spacing = spacing;
                    add(ui);
                });
            };
            column(ui, if wide { cover_w } else { all }, &mut |ui| {
                theme::card(ui, "Cover", |ui| {
                    art_box(ui, self.art.as_ref().and_then(|a| a.cover.as_ref()), cover, "No cover yet");
                    if ui.button("Change cover…").clicked() {
                        out = Some(EditorOutcome::PickArt(self.id, ArtKind::Cover));
                    }
                });
            });
            column(ui, if wide { all - cover_w - GAP } else { all }, &mut |ui| {
                theme::card(ui, "Banner", |ui| {
                    let w = ui.available_width();
                    let hero = self.art.as_ref().and_then(|a| a.hero.as_ref());
                    art_box(ui, hero, vec2(w, w * 620.0 / 1920.0), "No banner yet (the cover is used)");
                    if ui.button("Change banner…").clicked() {
                        out = Some(EditorOutcome::PickArt(self.id, ArtKind::Banner));
                    }
                });
                gap(ui);
                if theme::card(ui, "Icon", |ui| self.icon_section(ui)) {
                    out = Some(EditorOutcome::PickArt(self.id, ArtKind::Icon));
                }
            });
        });
        out
    }

    /// Small square icon (for lists); replaced or removed on save.
    /// Returns true when "Search online…" was clicked.
    fn icon_section(&mut self, ui: &mut Ui) -> bool {
        let mut pick = false;
        if self.icon_tex.is_none() && self.icon_rx.is_none() {
            let path = match &self.icon_file {
                Some(p) => p.clone(),
                None => self.icon_path.clone().filter(|p| p.exists()),
            };
            let (tx, rx) = unbounded();
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let _ = tx.send(path.and_then(|p| crate::thumbs::load_large(&p, 128)));
                ctx.request_repaint();
            });
            self.icon_rx = Some(rx);
        }
        if let Some(img) = self.icon_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.icon_tex = Some(img.map(|i| ui.ctx().load_texture("ed_icon", i, egui::TextureOptions::LINEAR)));
            self.icon_rx = None;
        }
        ui.horizontal(|ui| {
            art_box(ui, self.icon_tex.as_ref(), vec2(64.0, 64.0), "");
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if self.id != 0 && ui.button("Search online…").on_hover_text("SteamGridDB and Steam").clicked() {
                    self.icon_file = None;
                    pick = true;
                }
                if ui.button("Choose file…").clicked() {
                    if let Some(p) = rfd::FileDialog::new().add_filter("Images", &["png", "ico", "jpg", "jpeg", "webp"]).pick_file() {
                        (self.icon_file, self.icon_tex) = (Some(Some(p)), None);
                    }
                }
                let has = self.icon_tex.as_ref().is_some_and(|t| t.is_some());
                if has && ui.button("Remove").clicked() {
                    (self.icon_file, self.icon_tex) = (Some(None), Some(None));
                }
            });
        });
        pick
    }

    /// Starts decoding the art files once, then turns finished images into textures.
    fn poll_art(&mut self, ctx: &egui::Context) {
        if self.art.is_none() {
            let Some((cover, hero)) = self.art_paths.clone() else { return };
            let (tx, rx) = unbounded();
            let c = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send((true, cover.exists().then(|| crate::thumbs::load_large(&cover, 600)).flatten()));
                let _ = tx.send((false, hero.exists().then(|| crate::thumbs::load_large(&hero, 1600)).flatten()));
                c.request_repaint();
            });
            self.art = Some(Art { rx, cover: None, hero: None });
        }
        let Some(a) = self.art.as_mut() else { return };
        while let Ok((is_cover, img)) = a.rx.try_recv() {
            let name = if is_cover { "ed_cover" } else { "ed_hero" };
            let tex = img.map(|i| ctx.load_texture(name, i, egui::TextureOptions::LINEAR));
            if is_cover {
                a.cover = Some(tex);
            } else {
                a.hero = Some(tex);
            }
        }
    }
}

/// An art preview: the image fitted into `size`, a spinner while it loads, or a placeholder.
fn art_box(ui: &mut Ui, tex: Option<&Option<egui::TextureHandle>>, size: egui::Vec2, empty: &str) {
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter().rect(rect, 8.0, theme::well(), Stroke::new(1.0, theme::edge()), egui::StrokeKind::Inside);
    match tex {
        Some(Some(t)) => {
            // Fit inside the box, keeping the image's aspect ratio.
            let s = t.size_vec2();
            let k = (size.x / s.x).min(size.y / s.y);
            let r = egui::Rect::from_center_size(rect.center(), s * k);
            egui::Image::new(t).corner_radius(CornerRadius::same(8)).paint_at(ui, r);
        }
        Some(None) => {
            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, empty, egui::FontId::proportional(13.0), TEXT_DIM());
        }
        None => {
            egui::Spinner::new().paint_at(ui, egui::Rect::from_center_size(rect.center(), vec2(18.0, 18.0)));
        }
    }
}

fn popup_size(screen: Vec2) -> Vec2 {
    vec2((screen.x * 0.8).min(1150.0) + 36.0, (screen.y * 0.86).min(900.0) + 36.0).floor()
}

/// Between cards.
pub(crate) fn gap(ui: &mut Ui) {
    ui.add_space(GAP - ui.spacing().item_spacing.y);
}

/// A score as it's saved (0 to 100).
fn score(s: &str) -> Option<i64> {
    s.trim().parse::<i64>().ok().map(|v| v.clamp(0, 100))
}

fn accent_button(ui: &mut Ui, text: &str) -> egui::Response {
    tint::sized_button(ui, true, RichText::new(text), vec2(0.0, 28.0), ACCENT(), ACCENT_2())
}

/// A width that depends on text, at the default text size.
pub(crate) fn scaled(w: f32) -> f32 {
    w * theme::body() / 14.0
}

/// Room for a "Browse…" button next to a field.
pub(crate) const BROWSE: f32 = 93.0;

/// A label with its fields on the right.
pub(crate) fn row(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui)) {
    let w = scaled(123.0);
    ui.horizontal(|ui| {
        let size = vec2(w, ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_width(w);
            ui.label(RichText::new(label).color(TEXT_DIM()));
        });
        add(ui);
    });
}

/// Draws text fields and dropdowns in the fields' style. Not in a scope, so they still wrap to the next line.
pub(crate) fn field_ui<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let style = ui.style().clone();
    theme::field_style(ui);
    let r = add(ui);
    ui.set_style(style);
    r
}

fn field(ui: &mut Ui, v: &mut String, w: f32, hint: &str) -> egui::Response {
    field_ui(ui, |ui| ui.add(egui::TextEdit::singleline(v).desired_width(w).hint_text(hint)))
}

/// As wide as fits, with `room` left on its right.
fn text(ui: &mut Ui, v: &mut String, room: f32, hint: &str) {
    field(ui, v, (ui.available_width() - scaled(room)).max(90.0), hint);
}

/// For numbers.
fn short(ui: &mut Ui, v: &mut String, hint: &str) {
    field(ui, v, scaled(76.0), hint);
}

pub(crate) fn combo(ui: &mut Ui, id: &str, shown: impl Into<egui::WidgetText>, w: f32, add: impl FnOnce(&mut Ui)) {
    let list = |ui: &mut Ui| {
        // Accent on accent is hard to read.
        ui.visuals_mut().selection.stroke.color = TEXT();
        add(ui);
    };
    let r = field_ui(ui, |ui| egui::ComboBox::from_id_salt(id).selected_text(shown).width(w).truncate().show_ui(ui, list));
    r.response.on_hover_cursor(egui::CursorIcon::PointingHand);
}

/// A `combo`'s text, cut so it stays `w` wide (it grows for longer text).
pub(crate) fn combo_text(ui: &Ui, text: &str, w: f32) -> std::sync::Arc<egui::Galley> {
    let s = ui.spacing();
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), egui::TextStyle::Button.resolve(ui.style()), egui::Color32::PLACEHOLDER);
    job.wrap = egui::text::TextWrapping::truncate_at_width(w - 2.0 * s.button_padding.x - s.icon_width - s.item_spacing.x - 2.0);
    ui.painter().layout_job(job)
}

/// Text field with a dropdown of known values that match what's typed.
fn suggest(ui: &mut Ui, id: &str, v: &mut String, items: &[(String, usize)], hint: &str) {
    use egui::containers::{Popup, PopupCloseBehavior, SetOpenCommand};
    let w = ui.available_width();
    let r = field(ui, v, w, hint);
    let q = v.trim().to_lowercase();
    let hits: Vec<&String> = items.iter().map(|(s, _)| s).filter(|s| s.to_lowercase().contains(&q) && **s != *v).take(30).collect();
    let open = (r.gained_focus() || r.changed()).then_some(SetOpenCommand::Bool(true));
    let pid = ui.make_persistent_id(id).with("pop");
    let mut pick = None;
    if !hits.is_empty() {
        Popup::from_response(&r)
            .id(pid)
            .open_memory(open)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .width(w)
            .show(|ui| {
                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    for h in &hits {
                        if ui.selectable_label(false, h.as_str()).clicked() {
                            pick = Some((*h).clone());
                        }
                    }
                });
            });
    }
    if let Some(p) = pick {
        *v = p;
        Popup::close_id(ui.ctx(), pid);
    }
}

fn completion(ui: &mut Ui, v: &mut String, known: &[(String, usize)]) {
    let mut all: Vec<String> = STATUSES.iter().map(|s| s.to_string()).collect();
    for (k, _) in known {
        if !all.contains(k) {
            all.push(k.clone());
        }
    }
    let shown = if v.is_empty() { "—".to_string() } else { v.clone() };
    combo(ui, "ed_completion", &shown, ui.available_width(), |ui| {
        ui.selectable_value(v, String::new(), "—");
        for s in all {
            let label = s.clone();
            ui.selectable_value(v, s, label);
        }
    });
}

/// One removable chip; long text is cut with "…" (full text on hover). True when ✕ was clicked.
pub(crate) fn chip(ui: &mut Ui, text: &str, id: egui::Id, on_card: bool) -> bool {
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), egui::FontId::proportional(13.0), TEXT());
    job.wrap = egui::text::TextWrapping::truncate_at_width(220.0);
    let galley = ui.painter().layout_job(job);
    let cut = galley.elided;
    let (h, x) = (24.0, 18.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(10.0 + galley.size().x + 6.0 + x + 3.0, h), egui::Sense::hover());
    let (fill, edge) = if on_card { (CARD_HI(), theme::edge()) } else { (CARD(), CARD_HI()) };
    ui.painter().rect(rect, CornerRadius::same(12), fill, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    ui.painter().galley(egui::pos2(rect.left() + 10.0, rect.center().y - galley.size().y / 2.0), galley, TEXT());
    if cut {
        resp.on_hover_text(text);
    }
    let xr = egui::Rect::from_center_size(egui::pos2(rect.right() - 3.0 - x / 2.0, rect.center().y), vec2(x, x));
    theme::x_at(ui, xr, id).on_hover_text("Remove").clicked()
}

/// Removable chips plus an input that adds on Enter/comma, with suggestions from the library.
/// `on_card` makes them stand out from a `theme::card`.
pub(crate) fn chips(ui: &mut Ui, id: &str, items: &mut Vec<String>, input: &mut String, known: &[(String, usize)], hint: &str, on_card: bool) {
    use egui::containers::{Popup, PopupCloseBehavior, SetOpenCommand};
    let mut remove = None;
    let mut add: Option<String> = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (i, t) in items.iter().enumerate() {
            if chip(ui, t, ui.make_persistent_id((id, i)), on_card) {
                remove = Some(i);
            }
        }
        let edit = egui::TextEdit::singleline(input).desired_width(170.0).hint_text(hint);
        let r = if on_card { field_ui(ui, |ui| ui.add(edit)) } else { ui.add(edit) };
        if input.contains(',') {
            add = Some(input.replace(',', ""));
        }
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            add = Some(input.clone());
            r.request_focus();
        }
        let q = input.trim().to_lowercase();
        let hits: Vec<&String> = known
            .iter()
            .map(|(s, _)| s)
            .filter(|s| !q.is_empty() && s.to_lowercase().contains(&q) && !items.contains(s))
            .take(20)
            .collect();
        let pid = ui.make_persistent_id(id).with("pop");
        let open = r.changed().then_some(SetOpenCommand::Bool(true));
        if !hits.is_empty() {
            Popup::from_response(&r)
                .id(pid)
                .open_memory(open)
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                .width(240.0)
                .show(|ui| {
                    egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                        for h in &hits {
                            if ui.selectable_label(false, h.as_str()).clicked() {
                                add = Some((*h).clone());
                            }
                        }
                    });
                });
        }
        if add.is_some() {
            Popup::close_id(ui.ctx(), pid);
        }
    });
    if let Some(i) = remove {
        items.remove(i);
    }
    if let Some(a) = add {
        let a = a.trim().to_string();
        if !a.is_empty() && !items.iter().any(|t| t.eq_ignore_ascii_case(&a)) {
            items.push(a);
        }
        input.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Shape;

    fn game(source: Source) -> Game {
        let mut g = Game::new_custom("A game with quite a long name that has to be cut in narrow windows".into(), None);
        (g.id, g.source) = (1, source);
        g.completion = Some("A custom status with a very long name".into());
        (g.user_score, g.critic_score, g.community_score) = (Some(100), Some(100), Some(100));
        g.tags = Some((0..12).map(|i| format!("Tag number {i}")).collect::<Vec<_>>().join(", "));
        g.links = to_json(&[Link::default(), Link::default()]);
        g.actions = to_json(&[PlayAction::default()]);
        g
    }

    #[test]
    fn save_keeps_changes_made_while_open() {
        let g = game(Source::Custom);
        let mut ed = Editor::from_game(&g);
        ed.notes = "mine".into();
        // A sync changed the launch while the editor was open.
        let mut fresh = Game { exe: Some("goggalaxy://x".into()), store: Some("GOG".into()), ..g.clone() };
        ed.apply_to(&mut fresh);
        assert_eq!((fresh.notes.as_deref(), fresh.exe.as_deref(), fresh.store.as_deref()), (Some("mine"), Some("goggalaxy://x"), Some("GOG")));
        assert_eq!(fresh.tags, g.tags);
    }

    fn entry() -> VnDetails {
        let text = |s: &str| Some(s.repeat(8));
        let meta = gamut_core::model::Metadata { description: text("A long description. "), developer: text("Some developer, "), ..Default::default() };
        VnDetails { title: "A long title ".repeat(8), meta, tags: vec!["A tag".into(); 20] }
    }

    fn lookup(preview: Option<(VnDetails, Option<i64>)>) -> Option<Lookup> {
        let results = vec![Hit::Steam(1, "A result".into())];
        Some(Lookup { src: Src::Steam, query: "A name".into(), results, busy: false, error: None, rx: None, preview, jast: None })
    }

    /// The popup's rect and everything drawn in it, once it has faded in.
    fn draw(ed: &mut Editor, screen: Vec2) -> (Rect, Vec<egui::epaint::ClippedShape>) {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let lists = Lists { platforms: &[], tags: &[], genres: &[], completions: &[], igdb: None };
        let mut shapes = vec![];
        for i in 0..5 {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, screen)), time: Some(i as f64), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| _ = ed.show(ui.ctx(), &lists));
            out.textures_delta.clear();
            shapes = out.shapes;
        }
        (ctx.memory(|m| m.area_rect(egui::Id::unique("editor"))).unwrap(), shapes)
    }

    #[test]
    fn every_tab_fits() {
        let _colors = theme::COLORS.read();
        for screen in [vec2(720.0, 480.0), vec2(1000.0, 700.0), vec2(1280.0, 720.0), vec2(1920.0, 1080.0)] {
            for (tab, _) in TABS {
                let custom = || Editor::from_game(&game(Source::Custom));
                let mut all = vec![Editor::new_custom(), custom(), Editor::from_game(&game(Source::Steam))];
                if tab == Tab::General {
                    all.extend([lookup(None), lookup(Some((entry(), None)))].map(|lookup| Editor { lookup, ..custom() }));
                    all.push(Editor { compare: Some(Compare::filled(&entry())), ..custom() });
                }
                for (i, mut ed) in all.into_iter().enumerate() {
                    ed.tab = tab;
                    // Not this PC's screens.
                    ed.monitors = Some(Vec::new());
                    let (rect, shapes) = draw(&mut ed, screen);
                    let at = format!("{tab:?} in {screen:?}, editor {i}");
                    // With its outline.
                    assert!((rect.size() - popup_size(screen) - Vec2::splat(2.0)).length() < 0.3, "{at}: {rect:?}");
                    assert!(Rect::from_min_size(egui::Pos2::ZERO, screen).contains_rect(rect), "{at}: {rect:?}");
                    for c in &shapes {
                        let s = &c.shape;
                        let r = match s {
                            Shape::Text(t) if !t.galley.text().trim().is_empty() => t.visual_bounding_rect(),
                            // Not shadows or the dimmed background.
                            Shape::Rect(r) if r.blur_width == 0.0 && r.rect.width() < screen.x => r.rect,
                            _ => continue,
                        };
                        // Compare all can scroll sideways.
                        let r = if c.clip_rect.width() < rect.width() { r.intersect(c.clip_rect) } else { r };
                        assert!(r.left() >= rect.left() - 2.0 && r.right() <= rect.right() + 2.0, "{at}: {s:?}");
                    }
                    let shown = |text: &str| shapes.iter().any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == text && rect.contains_rect(t.visual_bounding_rect())));
                    assert!(shown("Save") && shown("Cancel"), "{at}");
                }
            }
        }
    }

    /// Esc or a click outside the art picker keeps Edit game's unsaved changes.
    #[test]
    fn the_picker_closes_first() {
        let _colors = theme::COLORS.read();
        for ((_, _, mut picker), click) in crate::picker::samples().into_iter().zip([true, false, true]) {
            let lists = Lists { platforms: &[], tags: &[], genres: &[], completions: &[], igdb: None };
            let mut ed = Editor::new_custom();
            let mut run = crate::dialog::testing::Run::new(vec2(1280.0, 720.0));
            let mut cancelled = false;
            for (pick, close) in [(false, false), (true, false), (true, true), (false, false), (false, true)] {
                let mut draw = |ctx: &egui::Context| {
                    if pick {
                        picker(ctx);
                    }
                    cancelled |= matches!(ed.show(ctx, &lists), EditorOutcome::Cancel);
                };
                if close && click {
                    run.click_at(egui::pos2(5.0, 5.0), &mut draw);
                } else if close {
                    run.key(egui::Key::Escape, &mut draw);
                } else {
                    run.frames(&mut draw);
                }
                assert_eq!(cancelled, close && !pick);
            }
        }
    }

    #[test]
    fn header_shows_whats_typed() {
        let _colors = theme::COLORS.read();
        let texts = |ed: &mut Editor| -> Vec<String> {
            let (_, shapes) = draw(ed, vec2(1280.0, 720.0));
            shapes.iter().filter_map(|s| if let Shape::Text(t) = &s.shape { Some(t.galley.text().to_string()) } else { None }).collect()
        };
        let mut ed = Editor::new_custom();
        let got = texts(&mut ed);
        assert!(got.iter().any(|t| t == "New game") && got.iter().any(|t| t == "+") && !got.iter().any(|t| t == "Yours"));
        (ed.name, ed.user_score) = ("half-life".into(), " 120 ".into());
        let got = texts(&mut ed);
        assert!(got.iter().any(|t| t == "H") && got.iter().any(|t| t == "Yours") && got.iter().any(|t| t == "100"), "as it's saved");
        assert_eq!([score(""), score("x"), score("85"), score("-5")], [None, None, Some(85), Some(0)]);
    }
}
