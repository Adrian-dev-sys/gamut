//! The library's extra filters (genre, developer, publisher, series, year, playtime, score), shared by
//! the Filters panel and dynamic collections. Several values in one list match any of them.
use crate::model::Game;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Playtime ranges: label and minutes from..to (to excluded).
pub const PLAYTIME: [(&str, i64, i64); 5] = [
    ("None", 0, 1),
    ("Under 1 h", 1, 60),
    ("1–10 h", 60, 600),
    ("10–50 h", 600, 3000),
    ("50 h+", 3000, i64::MAX),
];

/// Minimum scores offered (critic score, else user score; 0–100).
pub const SCORES: [i64; 4] = [60, 70, 80, 90];

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct More {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub genres: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub developers: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub publishers: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub series: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year_from: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year_to: Option<i32>,
    /// Indexes into `PLAYTIME`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub playtime: Vec<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_score: Option<i64>,
}

/// The list fields the panel picks from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Genre,
    Developer,
    Publisher,
    Series,
}

pub const FIELDS: [(Field, &str); 4] = [(Field::Genre, "Genre"), (Field::Developer, "Developer"), (Field::Publisher, "Publisher"), (Field::Series, "Series")];

/// A comma-joined column's values.
pub fn split(v: &Option<String>) -> impl Iterator<Item = &str> {
    v.as_deref().unwrap_or("").split(',').map(str::trim).filter(|s| !s.is_empty())
}

pub fn values(g: &Game, f: Field) -> impl Iterator<Item = &str> {
    split(match f {
        Field::Genre => &g.genres,
        Field::Developer => &g.developer,
        Field::Publisher => &g.publisher,
        Field::Series => &g.series,
    })
}

/// The release year, from any date format with a four-digit year in it.
pub fn year(date: Option<&str>) -> Option<i32> {
    let d = date?.as_bytes();
    (0..d.len().saturating_sub(3)).find_map(|i| {
        let w = &d[i..i + 4];
        let edge = |j: usize| d.get(j).is_none_or(|c| !c.is_ascii_digit());
        let ok = w.iter().all(u8::is_ascii_digit) && (i == 0 || edge(i - 1)) && edge(i + 4);
        ok.then(|| std::str::from_utf8(w).ok()?.parse().ok()).flatten().filter(|y| (1950..=2100).contains(y))
    })
}

/// Critic score, else user score.
pub fn score(g: &Game) -> Option<i64> {
    g.critic_score.or(g.community_score).or(g.user_score)
}

/// Each value of a field with how many of `games` have it, by name.
pub fn counts<'a>(games: impl Iterator<Item = &'a Game>, f: Field) -> Vec<(String, usize)> {
    let mut m: BTreeMap<String, (String, usize)> = BTreeMap::new();
    for g in games {
        for v in values(g, f) {
            m.entry(v.to_lowercase()).or_insert_with(|| (v.to_string(), 0)).1 += 1;
        }
    }
    m.into_values().collect()
}

impl More {
    pub fn list(&self, f: Field) -> &Vec<String> {
        match f {
            Field::Genre => &self.genres,
            Field::Developer => &self.developers,
            Field::Publisher => &self.publishers,
            Field::Series => &self.series,
        }
    }

    pub fn list_mut(&mut self, f: Field) -> &mut Vec<String> {
        match f {
            Field::Genre => &mut self.genres,
            Field::Developer => &mut self.developers,
            Field::Publisher => &mut self.publishers,
            Field::Series => &mut self.series,
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == More::default()
    }

    /// `minutes`: the game's playtime (all its versions, on a folded tile).
    pub fn matches(&self, g: &Game, minutes: i64) -> bool {
        let lists = FIELDS.iter().all(|&(f, _)| {
            let want = self.list(f);
            want.is_empty() || values(g, f).any(|v| want.iter().any(|w| w.eq_ignore_ascii_case(v)))
        });
        let year = year(g.release_date.as_deref());
        let years = match (self.year_from, self.year_to) {
            (None, None) => true,
            (from, to) => year.is_some_and(|y| from.is_none_or(|f| y >= f) && to.is_none_or(|t| y <= t)),
        };
        let time = self.playtime.is_empty()
            || self.playtime.iter().filter_map(|&i| PLAYTIME.get(i as usize)).any(|(_, a, b)| (*a..*b).contains(&minutes.max(0)));
        let scored = self.min_score.is_none_or(|m| score(g).is_some_and(|s| s >= m));
        lists && years && time && scored
    }

    /// What's on, as text: one line per kind.
    pub fn active(&self) -> Vec<String> {
        let mut out: Vec<String> = FIELDS.iter().filter(|(f, _)| !self.list(*f).is_empty()).map(|(f, l)| format!("{l}: {}", self.list(*f).join(", "))).collect();
        match (self.year_from, self.year_to) {
            (None, None) => {}
            (Some(a), Some(b)) if a == b => out.push(format!("Year: {a}")),
            (a, b) => out.push(format!("Year: {}–{}", a.map_or(String::new(), |y| y.to_string()), b.map_or(String::new(), |y| y.to_string()))),
        }
        if !self.playtime.is_empty() {
            let mut p = self.playtime.clone();
            p.sort();
            out.push(format!("Playtime: {}", p.iter().filter_map(|&i| PLAYTIME.get(i as usize)).map(|x| x.0).collect::<Vec<_>>().join(", ")));
        }
        if let Some(s) = self.min_score {
            out.push(format!("Score: {s}+"));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(genres: &str, dev: &str, date: &str, critic: Option<i64>) -> Game {
        let mut g = Game::new_custom("A game".into(), None);
        (g.genres, g.developer, g.release_date, g.critic_score) = (Some(genres.into()), Some(dev.into()), Some(date.into()), critic);
        g
    }

    #[test]
    fn years_from_any_date_format() {
        assert_eq!(year(Some("2019-03-22")), Some(2019));
        assert_eq!(year(Some("22 Mar, 2019")), Some(2019));
        assert_eq!(year(Some("Q4 2024")), Some(2024));
        assert_eq!(year(Some("12345")), None);
        assert_eq!(year(Some("TBA")), None);
        assert_eq!(year(None), None);
    }

    #[test]
    fn filters_combine_and_values_match_any() {
        let g = game("RPG, Action", "Studio A, Studio B", "2017-03-03", Some(97));
        let m = |f: More| f.matches(&g, 30);
        assert!(m(More::default()));
        assert!(m(More { genres: vec!["Platformer".into(), "rpg".into()], ..Default::default() }));
        assert!(!m(More { genres: vec!["Platformer".into()], ..Default::default() }));
        assert!(m(More { developers: vec!["Studio B".into()], ..Default::default() }));
        assert!(!m(More { genres: vec!["RPG".into()], developers: vec!["Studio C".into()], ..Default::default() }));
        assert!(m(More { year_from: Some(2017), year_to: Some(2017), ..Default::default() }));
        assert!(!m(More { year_from: Some(2018), ..Default::default() }));
        assert!(m(More { year_to: Some(2017), ..Default::default() }));
        assert!(m(More { playtime: vec![1], ..Default::default() }));
        assert!(!m(More { playtime: vec![0, 2], ..Default::default() }));
        assert!(m(More { min_score: Some(90), ..Default::default() }));
        let unscored = game("RPG", "", "", None);
        assert!(!More { min_score: Some(60), ..Default::default() }.matches(&unscored, 0));
        assert!(!More { year_from: Some(2000), ..Default::default() }.matches(&unscored, 0));
        assert!(More { playtime: vec![0], ..Default::default() }.matches(&unscored, 0));
    }

    #[test]
    fn counts_merge_case_and_describe_whats_on() {
        let gs = [game("RPG, Action", "", "", None), game("rpg", "", "", None)];
        assert_eq!(counts(gs.iter(), Field::Genre), vec![("Action".to_string(), 1), ("RPG".to_string(), 2)]);
        let f = More { genres: vec!["RPG".into()], year_from: Some(2015), playtime: vec![3, 1], min_score: Some(80), ..Default::default() };
        assert_eq!(f.active(), ["Genre: RPG", "Year: 2015–", "Playtime: Under 1 h, 10–50 h", "Score: 80+"]);
        assert!(!f.is_empty() && More::default().is_empty());
    }
}
