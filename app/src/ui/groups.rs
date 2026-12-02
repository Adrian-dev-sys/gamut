//! Grid groups: the tiles split under headers by platform, genre, series… Headers fold their group away.
use super::*;
use crate::stats_tab::num;
use crate::theme::TEXT;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub(super) enum Group {
    #[default]
    None,
    Platform,
    Genre,
    Series,
    Developer,
    Publisher,
    Store,
    Status,
    Year,
}

/// Config key and menu label.
pub(super) const GROUPS: [(Group, &str, &str); 9] = [
    (Group::None, "", "No groups"),
    (Group::Platform, "platform", "Platform"),
    (Group::Genre, "genre", "Genre"),
    (Group::Series, "series", "Series"),
    (Group::Developer, "developer", "Developer"),
    (Group::Publisher, "publisher", "Publisher"),
    (Group::Store, "store", "Store"),
    (Group::Status, "status", "Completion status"),
    (Group::Year, "year", "Release year"),
];

pub(super) fn group_of_key(k: &str) -> Group {
    GROUPS.iter().find(|g| g.1 == k).map_or(Group::None, |g| g.0)
}

pub(super) fn key_of_group(g: Group) -> &'static str {
    GROUPS.iter().find(|x| x.0 == g).map_or("", |x| x.1)
}

pub(super) fn label_of_group(g: Group) -> &'static str {
    GROUPS.iter().find(|x| x.0 == g).map_or("", |x| x.2)
}

/// One group in the view: its tiles are `start..end` (empty while folded).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Section {
    pub label: String,
    pub count: usize,
    pub start: usize,
    pub end: usize,
    pub folded: bool,
}

/// The group a game goes under (only the first of several genres, developers…), and how groups are ordered.
fn group_key(g: &Game, group: Group) -> (u8, String) {
    use gamut_core::filters::{values, Field};
    let first = |f: Field, none: &str| values(g, f).next().map_or((1, none.to_string()), |v| (0, v.to_string()));
    match group {
        Group::None => (0, String::new()),
        Group::Platform => (0, platforms_of(g).next().unwrap_or("PC").to_string()),
        Group::Genre => first(Field::Genre, "No genre"),
        Group::Series => first(Field::Series, "No series"),
        Group::Developer => first(Field::Developer, "No developer"),
        Group::Publisher => first(Field::Publisher, "No publisher"),
        Group::Store => (0, store_of(g).to_string()),
        Group::Status => {
            let c = completion_of(g);
            (COMPLETION_ORDER.iter().position(|s| *s == c).unwrap_or(COMPLETION_ORDER.len()) as u8, c.to_string())
        }
        Group::Year => match gamut_core::filters::year(g.release_date.as_deref()) {
            // Newest first.
            Some(y) => (0, format!("{:04}", 9999 - y)),
            None => (1, "No date".into()),
        },
    }
}

fn label(group: Group, key: &str) -> String {
    match (group, key.parse::<i32>()) {
        (Group::Year, Ok(y)) => (9999 - y).to_string(),
        _ => key.to_string(),
    }
}

/// Orders the sorted view by group (keeping the sort inside each) and drops folded groups' tiles.
/// Names differing only in case are one group; `folded` holds lowercase names.
pub(super) fn split(gs: &[Game], view: Vec<usize>, group: Group, folded: &HashSet<String>) -> (Vec<usize>, Vec<Section>) {
    if group == Group::None {
        return (view, Vec::new());
    }
    // The lowercase name breaks ties, so names with equal keys ("Studio 2", "Studio 02") don't interleave.
    let mut keyed: Vec<((u8, Vec<util::NatPart>, String), String, usize)> = view
        .into_iter()
        .map(|i| {
            let (rank, k) = group_key(&gs[i], group);
            ((rank, util::nat_key(&k), k.to_lowercase()), k, i)
        })
        .collect();
    keyed.sort_by(|a, b| a.0.cmp(&b.0));
    let (mut out, mut sections) = (Vec::new(), Vec::<Section>::new());
    for (_, k, i) in keyed {
        let name = label(group, &k);
        if sections.last().is_none_or(|s| s.label.to_lowercase() != name.to_lowercase()) {
            let folded = folded.contains(&name.to_lowercase());
            sections.push(Section { label: name, count: 0, start: out.len(), end: out.len(), folded });
        }
        let s = sections.last_mut().expect("pushed");
        s.count += 1;
        if !s.folded {
            out.push(i);
            s.end = out.len();
        }
    }
    (out, sections)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Row {
    /// A section's header.
    Head(usize),
    /// Tiles `start..end` of the view.
    Tiles(usize, usize),
}

/// The grid's rows and where each starts, for drawing, scrolling and moving the cursor.
#[derive(Clone, Debug, Default)]
pub(super) struct Rows {
    pub rows: Vec<Row>,
    pub tops: Vec<f32>,
    pub height: f32,
    /// A tile row with its gap.
    pub pitch: f32,
}

pub(super) const HEAD_H: f32 = 44.0;

/// `pitch`: a tile row with its gap. No sections: plain rows.
pub(super) fn rows(sections: &[Section], n: usize, cols: usize, pitch: f32, head: f32) -> Rows {
    let cols = cols.max(1);
    let mut r = Rows { pitch, ..Default::default() };
    let mut push = |row: Row, h: f32| {
        r.rows.push(row);
        r.tops.push(r.height);
        r.height += h;
    };
    let tiles = |a: usize, b: usize, push: &mut dyn FnMut(Row, f32)| {
        for s in (a..b).step_by(cols) {
            push(Row::Tiles(s, (s + cols).min(b)), pitch);
        }
    };
    if sections.is_empty() {
        tiles(0, n, &mut push);
    }
    for (i, s) in sections.iter().enumerate() {
        push(Row::Head(i), head);
        tiles(s.start, s.end, &mut push);
    }
    r
}

impl Rows {
    /// Rows overlapping `y0..y1` (content coordinates), with their tops.
    pub fn visible(&self, y0: f32, y1: f32) -> impl Iterator<Item = (usize, f32)> + '_ {
        let first = self.tops.partition_point(|&t| t <= y0).saturating_sub(1);
        (first..self.rows.len()).map(|i| (i, self.tops[i])).take_while(move |(_, t)| *t < y1)
    }

    /// The row and column of view index `i`.
    pub fn locate(&self, i: usize) -> Option<(usize, usize)> {
        self.rows.iter().position(|r| matches!(r, Row::Tiles(a, b) if (*a..*b).contains(&i))).map(|row| match self.rows[row] {
            Row::Tiles(a, _) => (row, i - a),
            Row::Head(_) => unreachable!(),
        })
    }

    /// Where `i`'s row starts; for a group's first row, its header.
    pub fn top_of(&self, i: usize) -> f32 {
        self.locate(i).map_or(0.0, |(r, _)| match r.checked_sub(1).map(|h| self.rows[h]) {
            Some(Row::Head(_)) => self.tops[r - 1],
            _ => self.tops[r],
        })
    }

    /// Where `i`'s tiles end.
    pub fn bottom_of(&self, i: usize) -> f32 {
        self.locate(i).map_or(0.0, |(r, _)| self.tops[r] + self.pitch)
    }

    /// The tile `rows` tile rows up (negative) or down from `i`, in the same column where it can.
    pub fn step(&self, i: usize, rows: isize) -> usize {
        let Some((row, col)) = self.locate(i) else { return i };
        let tile_rows: Vec<usize> = (0..self.rows.len()).filter(|&r| matches!(self.rows[r], Row::Tiles(..))).collect();
        let at = tile_rows.iter().position(|&r| r == row).unwrap_or(0) as isize;
        let to = tile_rows[(at + rows).clamp(0, tile_rows.len() as isize - 1) as usize];
        match self.rows[to] {
            Row::Tiles(a, b) => (a + col).min(b - 1),
            Row::Head(_) => i,
        }
    }
}

/// A group's header across the grid; true when clicked (folds or unfolds it).
pub(super) fn header(ui: &mut Ui, rect: Rect, s: &Section) -> bool {
    let r = ui.interact(rect, ui.scope_id().with(("group", &s.label)), Sense::click());
    let r = r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(if s.folded { "Show this group" } else { "Fold this group away" });
    let p = ui.painter();
    let y = rect.center().y;
    let title = p.layout_no_wrap(s.label.clone(), theme::bold(theme::body() + 1.0), if r.hovered() { Color32::WHITE } else { TEXT() });
    let count = p.layout_no_wrap(num(s.count as i64), FontId::proportional(theme::body()), TEXT_DIM());
    let x = rect.left() + 4.0;
    p.galley(pos2(x, y - title.size().y / 2.0), title.clone(), TEXT());
    let cx = x + title.size().x + 10.0;
    p.galley(pos2(cx, y - count.size().y / 2.0), count.clone(), TEXT_DIM());
    let line_from = cx + count.size().x + 12.0;
    let chevron = pos2(rect.right() - 14.0, y);
    p.hline(line_from..=chevron.x - 16.0, y, Stroke::new(1.0, theme::edge()));
    // Down when open, right when folded.
    let pts = if s.folded {
        vec![chevron + vec2(-3.0, -5.0), chevron + vec2(3.0, 0.0), chevron + vec2(-3.0, 5.0)]
    } else {
        vec![chevron + vec2(-5.0, -3.0), chevron + vec2(0.0, 3.0), chevron + vec2(5.0, -3.0)]
    };
    p.add(egui::Shape::line(pts, Stroke::new(1.8, TEXT_DIM())));
    r.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(id: i64, platform: &str, genres: &str, date: &str) -> Game {
        let mut g = Game::new_custom(format!("Game {id}"), None);
        (g.id, g.platform, g.genres, g.release_date) = (id, Some(platform.into()), Some(genres.into()), Some(date.into()));
        g
    }

    #[test]
    fn groups_keep_the_sort_and_fold_away() {
        let gs = vec![game(1, "PC", "rpg", "2020"), game(2, "Nintendo Switch", "Action, RPG", "2018"), game(3, "PC", "", "2020"), game(4, "Nintendo Switch", "RPG", "")];
        // Sorted 4, 3, 2, 1 already.
        let view = vec![3, 2, 1, 0];
        let (v, s) = split(&gs, view.clone(), Group::Platform, &HashSet::new());
        assert_eq!(v, [3, 1, 2, 0]);
        assert_eq!(s.iter().map(|s| (s.label.as_str(), s.count, s.start, s.end)).collect::<Vec<_>>(), [("Nintendo Switch", 2, 0, 2), ("PC", 2, 2, 4)]);
        let (v, s) = split(&gs, view.clone(), Group::Genre, &["rpg".to_string()].into());
        // "No genre" last; the folded group keeps its count but no tiles.
        assert_eq!(v, [1, 2]);
        // "rpg" and "RPG" are one group, named as the first game shown has it; folds are lowercase.
        assert_eq!(s.iter().map(|s| (s.label.as_str(), s.count, s.folded)).collect::<Vec<_>>(), [("Action", 1, false), ("RPG", 2, true), ("No genre", 1, false)]);
        let (_, s) = split(&gs, view.clone(), Group::Year, &HashSet::new());
        assert_eq!(s.iter().map(|s| s.label.as_str()).collect::<Vec<_>>(), ["2020", "2018", "No date"]);
        assert_eq!(split(&gs, view.clone(), Group::None, &HashSet::new()), (view.clone(), Vec::new()));
        // All folded: no tiles, but the headers stay to unfold them.
        let (v, s) = split(&gs, view, Group::Platform, &["pc".to_string(), "nintendo switch".to_string()].into());
        assert!(v.is_empty() && s.len() == 2);
    }

    #[test]
    fn reversed_sorts_keep_missing_values_last_and_filters_apply() {
        let mut gs = vec![game(1, "PC", "RPG", "2020"), game(2, "PC", "Action", "2018"), game(3, "PC", "RPG", ""), game(4, "PC", "RPG", "2022")];
        (gs[0].install_size, gs[1].install_size, gs[3].install_size) = (Some(5), Some(9), Some(1));
        gs[1].playtime_min = 700;
        let folds = gamut_core::versions::Folds::new(&Default::default(), &gs);
        let shown = |sort, desc, more| Shown { search: String::new(), filter: Filter::All, sort, picked: Default::default(), collection: None, extra: Extra { desc, more, group: Group::None } };
        let ids = |s: Shown| tiles_for(&gs, &folds, &s, None).into_iter().map(|i| gs[i].id).collect::<Vec<_>>();
        let none = gamut_core::filters::More::default();
        assert_eq!(ids(shown(Sort::Released, false, none.clone())), [4, 1, 2, 3]);
        assert_eq!(ids(shown(Sort::Released, true, none.clone())), [2, 1, 4, 3]);
        assert_eq!(ids(shown(Sort::InstallSize, false, none.clone())), [2, 1, 4, 3]);
        assert_eq!(ids(shown(Sort::InstallSize, true, none.clone())), [4, 1, 2, 3]);
        assert_eq!(ids(shown(Sort::Name, true, none.clone())), [4, 3, 2, 1]);
        let rpg = gamut_core::filters::More { genres: vec!["rpg".into()], ..Default::default() };
        assert_eq!(ids(shown(Sort::Name, false, rpg)), [1, 3, 4]);
        let long = gamut_core::filters::More { playtime: vec![3], ..Default::default() };
        assert_eq!(ids(shown(Sort::Name, false, long)), [2]);
    }

    #[test]
    fn rows_move_between_groups_by_column() {
        let s = |start, end| Section { label: String::new(), count: end - start, start, end, folded: false };
        // Group A: tiles 0..5 (rows of 3: 0-2, 3-4); group B: 5..7.
        let r = rows(&[s(0, 5), s(5, 7)], 7, 3, 100.0, 40.0);
        assert_eq!(r.rows, [Row::Head(0), Row::Tiles(0, 3), Row::Tiles(3, 5), Row::Head(1), Row::Tiles(5, 7)]);
        assert_eq!(r.tops, [0.0, 40.0, 140.0, 240.0, 280.0]);
        assert_eq!(r.height, 380.0);
        assert_eq!(r.locate(4), Some((2, 1)));
        assert_eq!(r.step(1, 1), 4);
        // Past the short row's end: its last tile.
        assert_eq!(r.step(2, 1), 4);
        assert_eq!(r.step(4, 1), 6);
        assert_eq!(r.step(6, -1), 4);
        assert_eq!(r.step(0, -5), 0);
        // A group's first row shows its header too.
        assert_eq!(r.top_of(6), 240.0);
        assert_eq!(r.top_of(4), 140.0);
        assert_eq!(r.bottom_of(6), 380.0);
        assert_eq!(r.visible(150.0, 250.0).map(|x| x.0).collect::<Vec<_>>(), [2, 3]);
        // Without groups: plain rows.
        let plain = rows(&[], 7, 3, 100.0, 40.0);
        assert_eq!(plain.rows.len(), 3);
        assert_eq!(plain.step(1, 1), 4);
        assert_eq!(plain.top_of(6), 200.0);
    }
}
