//! The game page's DLC tab: the DLC you own for it.
use crate::theme::{self, CARD_HI, TEXT};
use egui::{vec2, RichText, Sense, Ui};
use gamut_core::dlc::Dlc;
use std::collections::HashSet;

const SHOWN: usize = 24;
/// Steam's header shape (460x215).
const IMAGE: egui::Vec2 = vec2(154.0, 72.0);

#[derive(Default)]
pub struct View {
    game: i64,
    /// The whole list, not only the first ones.
    all: bool,
    /// Images on screen so far, and the last frame that drew the tab.
    images: HashSet<String>,
    frame: u64,
}

impl View {
    /// Every frame: frees the images once the tab is gone (egui keeps them otherwise).
    pub fn free(&mut self, ctx: &egui::Context) {
        if !self.images.is_empty() && ctx.cumulative_frame_nr() > self.frame + 1 {
            self.images.drain().for_each(|i| ctx.forget_image(&i));
        }
    }

    pub fn section(&mut self, ui: &mut Ui, game: i64, list: &[Dlc]) {
        if self.game != game {
            self.images.drain().for_each(|i| ui.ctx().forget_image(&i));
            (self.game, self.all) = (game, false);
        }
        self.frame = ui.ctx().cumulative_frame_nr();
        theme::card(ui, "DLC you own", |ui| section(ui, list, &mut self.all, &mut self.images));
    }
}

fn section(ui: &mut Ui, list: &[Dlc], all: &mut bool, images: &mut HashSet<String>) {
    let w = ui.available_width();
    let cols = if w > 760.0 { 2 } else { 1 };
    let gap = 12.0;
    let cell = vec2((w - gap * (cols - 1) as f32) / cols as f32, IMAGE.y + 16.0);
    let n = if *all { list.len() } else { list.len().min(SHOWN) };
    for row in list[..n].chunks(cols) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for d in row {
                card(ui, d, cell, images);
            }
        });
        ui.add_space(4.0);
    }
    if list.len() > SHOWN {
        let label = if *all { "Show fewer".to_string() } else { format!("Show all {}", list.len()) };
        if ui.button(label).clicked() {
            *all = !*all;
        }
    }
}

fn card(ui: &mut Ui, d: &Dlc, size: egui::Vec2, images: &mut HashSet<String>) {
    let url = d.url.as_deref();
    let (rect, resp) = ui.allocate_exact_size(size, if url.is_some() { Sense::click() } else { Sense::hover() });
    // Off screen: its image isn't loaded.
    if !ui.is_rect_visible(rect) {
        return;
    }
    let lit = url.is_some() && resp.hovered();
    let fill = crate::tint::mix(CARD_HI(), crate::tint::ITEM);
    let fill = if lit { fill.lerp_to_gamma(theme::TEXT_DIM(), 0.15) } else { fill };
    ui.painter().rect(rect, 8.0, fill, egui::Stroke::new(1.0, theme::edge()), egui::StrokeKind::Inside);
    let image = egui::Rect::from_min_size(rect.min + vec2(8.0, 8.0), IMAGE);
    ui.painter().rect_filled(image, 5.0, theme::well());
    if let Some(src) = d.image.as_deref().filter(|i| i.starts_with("https://")) {
        if !images.contains(src) {
            images.insert(src.to_string());
        }
        let img = egui::Image::new(src).texture_options(crate::achievements::ICON_TEX).show_loading_spinner(false);
        // Fits inside the box, whatever its shape.
        if let Some(size) = img.load_and_calc_size(ui, IMAGE) {
            img.corner_radius(5).paint_at(ui, egui::Rect::from_center_size(image.center(), size));
        }
    }
    let text = egui::Rect::from_min_max(egui::pos2(image.right() + 12.0, rect.top() + 8.0), rect.max - vec2(12.0, 8.0));
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(text).layout(egui::Layout::left_to_right(egui::Align::Center)));
    ui.set_clip_rect(ui.clip_rect().intersect(text));
    ui.add(egui::Label::new(RichText::new(&d.name).size(theme::body()).color(TEXT())).wrap().selectable(false));
    if let Some(url) = url {
        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Open its store page");
        if resp.clicked() {
            let _ = open::that_detached(url);
        }
    }
}
