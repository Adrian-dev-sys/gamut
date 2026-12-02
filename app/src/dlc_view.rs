//! The game page's DLC tab: the DLC you own for it, as store-style tiles.
use crate::theme::{self, CARD_HI, TEXT};
use egui::{vec2, Rect, RichText, Sense, Ui};
use gamut_core::dlc::Dlc;

const SHOWN: usize = 24;
/// Steam's header shape (460x215).
const RATIO: f32 = 215.0 / 460.0;
/// Tiles are at least this wide; more columns once they fit.
const MIN_TILE: f32 = 250.0;
const GAP: f32 = 12.0;
/// Room for two lines of name under the image.
const NAME_H: f32 = 46.0;

#[derive(Default)]
pub struct View {
    game: i64,
    /// The whole list, not only the first ones.
    all: bool,
    /// The image open full size, and its DLC's name.
    big: Option<(String, String)>,
}

impl View {
    pub fn section(&mut self, ui: &mut Ui, game: i64, list: &[Dlc]) {
        if self.game != game {
            (self.game, self.all, self.big) = (game, false, None);
        }
        theme::card(ui, "DLC you own", |ui| {
            if let Some(b) = section(ui, list, &mut self.all) {
                self.big = Some(b);
            }
        });
        self.viewer(ui.ctx());
    }

    /// One image over the page, as large as fits (up to twice its size). Esc or a click closes it.
    fn viewer(&mut self, ctx: &egui::Context) {
        let Some((src, name)) = self.big.clone() else { return };
        let screen = ctx.content_rect();
        let max = vec2(screen.width() * 0.9, screen.height() * 0.85 - 40.0);
        let frame = egui::Frame::new().fill(theme::BG()).corner_radius(10).inner_margin(12).stroke(egui::Stroke::new(1.0, theme::edge()));
        let resp = theme::popup(ctx, egui::Id::unique("dlc_image"), frame, egui::Color32::from_black_alpha(170), |ui| {
            let img = egui::Image::new(src.as_str()).texture_options(crate::achievements::ICON_TEX);
            let size = match img.load_for_size(ui.ctx(), max) {
                Ok(egui::load::TexturePoll::Ready { texture }) => texture.size * (max.x / texture.size.x).min(max.y / texture.size.y).min(2.0),
                _ => vec2(max.x.min(920.0), max.x.min(920.0) * RATIO),
            };
            let (rect, click) = ui.allocate_exact_size(size, Sense::click());
            ui.painter().rect_filled(rect, 6.0, theme::well());
            img.corner_radius(6).show_loading_spinner(false).paint_at(ui, rect);
            ui.add_space(8.0);
            ui.label(RichText::new(&name).size(theme::body()).color(TEXT()));
            click.clicked()
        });
        if resp.inner || resp.should_close() {
            self.big = None;
        }
    }
}

/// Columns for a width: as many tiles of `MIN_TILE` as fit, 1 to 4.
fn columns(w: f32) -> usize {
    (((w + GAP) / (MIN_TILE + GAP)).floor() as usize).clamp(1, 4)
}

/// Returns the image clicked, to show full size.
fn section(ui: &mut Ui, list: &[Dlc], all: &mut bool) -> Option<(String, String)> {
    let w = ui.available_width();
    let cols = columns(w);
    let tile_w = ((w - GAP * (cols - 1) as f32) / cols as f32).floor();
    let size = vec2(tile_w, 8.0 + (tile_w - 16.0) * RATIO + 8.0 + NAME_H);
    let n = if *all { list.len() } else { list.len().min(SHOWN) };
    let mut big = None;
    for row in list[..n].chunks(cols) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for d in row {
                if let Some(b) = tile(ui, d, size) {
                    big = Some(b);
                }
            }
        });
        ui.add_space(GAP);
    }
    if list.len() > SHOWN {
        let label = if *all { "Show fewer".to_string() } else { format!("Show all {}", list.len()) };
        if ui.button(label).clicked() {
            *all = !*all;
        }
    }
    big
}

fn tile(ui: &mut Ui, d: &Dlc, size: egui::Vec2) -> Option<(String, String)> {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    // Off screen: its image isn't loaded.
    if !ui.is_rect_visible(rect) {
        return None;
    }
    let image = Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(size.x - 16.0, (size.x - 16.0) * RATIO));
    let name = Rect::from_min_max(egui::pos2(rect.left() + 10.0, image.bottom() + 6.0), rect.max - vec2(10.0, 6.0));
    let src = d.image.as_deref().filter(|i| i.starts_with("https://"));
    let pic = ui.interact(image, ui.scope_id().with(("dlc_pic", &d.id)), if src.is_some() { Sense::click() } else { Sense::hover() });
    let text = ui.interact(name, ui.scope_id().with(("dlc_name", &d.id)), if d.url.is_some() { Sense::click() } else { Sense::hover() });
    let lit = (src.is_some() && pic.hovered()) || (d.url.is_some() && text.hovered());
    let fill = crate::tint::mix(CARD_HI(), crate::tint::ITEM);
    let fill = if lit { fill.lerp_to_gamma(theme::TEXT_DIM(), 0.15) } else { fill };
    ui.painter().rect(rect, 8.0, fill, egui::Stroke::new(1.0, theme::edge()), egui::StrokeKind::Inside);
    ui.painter().rect_filled(image, 5.0, theme::well());
    let mut big = None;
    if let Some(src) = src {
        crate::page_images::keep(ui.ctx(), "game", src);
        let img = egui::Image::new(src).texture_options(crate::achievements::ICON_TEX).show_loading_spinner(false);
        // Fits inside the box, whatever its shape.
        if let Some(fit) = img.load_and_calc_size(ui, image.size()) {
            img.corner_radius(5).paint_at(ui, Rect::from_center_size(image.center(), fit));
        }
        if pic.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("View larger").clicked() {
            big = Some((src.to_string(), d.name.clone()));
        }
    }
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(name).layout(egui::Layout::top_down(egui::Align::Min)));
    child.set_clip_rect(child.clip_rect().intersect(name));
    child.add(egui::Label::new(RichText::new(&d.name).size(theme::body()).color(TEXT())).wrap().selectable(false));
    if let Some(url) = &d.url {
        if text.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Open its store page").clicked() {
            let _ = open::that_detached(url);
        }
    }
    big
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialog::testing::Run;

    #[test]
    fn tiles_fill_the_width() {
        assert_eq!(columns(240.0), 1);
        assert_eq!(columns(520.0), 2);
        assert_eq!(columns(800.0), 3);
        assert_eq!(columns(1300.0), 4);
        assert_eq!(columns(3000.0), 4);
    }

    #[test]
    fn clicking_an_image_opens_it_and_esc_closes() {
        let _colors = theme::COLORS.read();
        let list = vec![Dlc { id: "1".into(), name: "Costume Pack".into(), image: Some("https://127.0.0.1:9/a.jpg".into()), url: None }];
        let (mut run, view) = (Run::new(vec2(1000.0, 800.0)), std::cell::RefCell::new(View::default()));
        let mut draw = |ctx: &egui::Context| {
            egui::Area::new(egui::Id::unique("test")).show(ctx, |ui| {
                ui.set_width(820.0);
                view.borrow_mut().section(ui, 5, &list);
            });
        };
        run.frames(&mut draw);
        let image = |run: &Run| run.texts().iter().filter(|(t, _)| t == "Costume Pack").count();
        assert_eq!(image(&run), 1);
        // The tile's image sits under the card title, at the left.
        run.click_at(egui::pos2(120.0, 120.0), &mut draw);
        run.frames(&mut draw);
        assert!(view.borrow().big.is_some());
        assert_eq!(image(&run), 2, "the name is shown under the large image too");
        run.key(egui::Key::Escape, &mut draw);
        run.frames(&mut draw);
        assert!(view.borrow().big.is_none());
    }
}
