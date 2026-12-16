//! Gamut Replay: one year of play, computed when it's opened. Drawn by `replay_view.rs`. Docs: docs/replay.md.
use crate::stats_tab::{date, day_of, genre, hours, num, plural, weekday, ymd, Row, DAY, MONTHS};
use gamut_core::hltb::Times;
use gamut_core::screenshots::Shot;
use gamut_core::{health, Game, Library, Source};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Finished statuses.
const DONE: [&str; 2] = ["beaten", "completed"];
/// Released this many years before the Replay's year (or fewer) is "recent"; older is "classic".
const RECENT_YEARS: i32 = 7;
/// Achievements fewer players than this (percent) have are rare.
const RARE: f64 = 10.0;

/// Everything Replay reads, loaded once when it opens.
#[derive(Default, Clone)]
pub struct Data {
    /// (game id, unix start, minutes, kind)
    pub sessions: Vec<(i64, i64, i64, i64)>,
    /// (game id, name, unix time, percent of players, icon URL)
    pub unlocks: Vec<(i64, String, i64, Option<f64>, String)>,
    /// (game id, achievements, last unlock)
    pub sets: Vec<(i64, i64, i64)>,
    /// (game id, status, unix time, status before, set in bulk by an import)
    pub status: Vec<(i64, String, i64, String, bool)>,
    pub status_since: Option<i64>,
    /// First recorded session or Steam scan.
    pub since: Option<i64>,
    /// Gamut's first Steam scan.
    pub scan_first: Option<i64>,
    pub hltb: HashMap<i64, Times>,
    pub shots: Vec<Shot>,
}

impl Data {
    pub fn load(lib: &Library, shots: &[Shot]) -> Data {
        Data {
            sessions: lib.sessions_with_kind().unwrap_or_default(),
            unlocks: lib.unlocks_detailed().unwrap_or_default(),
            sets: lib.completed_sets().unwrap_or_default(),
            status: lib.status_changes(0).unwrap_or_default(),
            status_since: lib.logging_since("status_log_since").ok().flatten(),
            since: lib.stats_since().ok().flatten(),
            scan_first: lib.meta_value("steam_scan_first").ok().flatten(),
            hltb: lib.hltb_all().unwrap_or_default(),
            shots: shots.to_vec(),
        }
    }
}

/// A big number with its label and a comparison with last year.
#[derive(Default, Clone)]
pub struct Big {
    pub value: String,
    pub label: &'static str,
    pub note: String,
}

#[derive(Default, Clone)]
pub struct TopGame {
    pub id: i64,
    pub minutes: f32,
    pub share: f32,
    pub sessions: usize,
    pub longest: i64,
    pub first_day: i64,
    pub unlocks: usize,
    pub streak: i64,
    /// Minutes estimated from achievements (before recording).
    pub estimated: f32,
    /// Share of the game's year in each month.
    pub months: [f32; 12],
    pub line: String,
}

/// One month's bar: minutes per top game (index into `top`, None for the rest).
#[derive(Default, Clone)]
pub struct Month {
    pub total: f32,
    pub parts: Vec<(Option<usize>, f32)>,
    pub tip: String,
}

#[derive(Default, Clone)]
pub struct Streak {
    pub first: i64,
    pub days: i64,
    pub games: Vec<i64>,
}

#[derive(Default, Clone)]
pub struct Rare {
    pub game: i64,
    pub name: String,
    pub percent: f64,
    pub day: i64,
    pub icon: String,
}

#[derive(Default, Clone)]
pub struct Finished {
    pub id: i64,
    pub status: String,
    pub day: i64,
    /// Dated by the last play or unlock, not a logged change.
    pub approx: bool,
    /// Your playtime against HowLongToBeat's main story.
    pub hltb: Option<String>,
}

/// A game in the played list: its shown version, minutes, share of the month (or year) and whether it was first played then.
#[derive(Default, Clone)]
pub struct Played {
    pub id: i64,
    pub minutes: f32,
    pub share: f32,
    pub new: bool,
    /// Some of the minutes are estimated.
    pub estimated: bool,
    /// Played (finished, or last played) this year with no time known: the day.
    pub no_time: Option<i64>,
}

/// One "moment": a game, a headline and a note.
#[derive(Default, Clone)]
pub struct Moment {
    pub id: i64,
    pub text: String,
}

#[derive(Default, Clone)]
pub struct Replay {
    pub year: i64,
    /// Years with play or unlocks, newest first.
    pub years: Vec<i64>,
    /// Notes on what isn't in it (recording started later, year not over).
    pub notes: Vec<String>,
    pub nothing: bool,
    /// This year before December: not open yet.
    pub locked: bool,
    pub minutes: f32,
    /// Of `minutes`, estimated from achievement days (before Gamut recorded play).
    pub estimated: f32,
    /// Any recorded session this year (sessions, streaks, hours of the day need them).
    pub recorded: bool,
    pub big: Vec<Big>,
    pub top: Vec<TopGame>,
    pub months: Vec<Month>,
    pub streak: Option<Streak>,
    pub unlocked: usize,
    pub rare: usize,
    pub rarest: Vec<Rare>,
    pub best_day: Option<(i64, usize)>,
    pub sets: Vec<(i64, i64, i64)>,
    /// Playtime in games released this year, the recent years, before that; and with no date.
    pub ages: [f32; 4],
    /// Up to 6 genres by playtime, the most first.
    pub genres: Vec<(String, f32)>,
    pub platforms: Vec<Row>,
    pub stores: Vec<Row>,
    pub week: [[f32; 24]; 7],
    pub habit: (String, String),
    pub week_rough: bool,
    pub finished: Vec<Finished>,
    pub backlog: Vec<Moment>,
    pub unplayed: (usize, Vec<i64>),
    pub biggest: Option<Moment>,
    pub one_sitting: Vec<Moment>,
    pub returned: Vec<Moment>,
    pub series: Option<(String, f32, Vec<i64>)>,
    /// Months with play (0-based), each with its games, the most played first.
    pub timeline: Vec<(usize, Vec<Played>)>,
    /// Every game played this year, the most played first.
    pub played: Vec<Played>,
    pub shots: Vec<Shot>,
    pub shot_count: usize,
    /// (what, this year, last year), only when last year was recorded.
    pub compare: Vec<(&'static str, String, String, f32)>,
    /// Play on the Steam Deck this year, when there was any.
    pub deck: Option<DeckYear>,
}

/// The year on the Steam Deck.
#[derive(Clone, Debug, Default)]
pub struct DeckYear {
    pub minutes: f32,
    /// Of all recorded play this year.
    pub share: f32,
    pub sessions: usize,
    pub days: usize,
    /// Most played there first: (game, minutes).
    pub games: Vec<(i64, f32)>,
}

/// Local day → year.
fn year_of(day: i64) -> i64 {
    ymd(day).0
}

/// Local day number of Jan 1 of `y`.
fn jan1(y: i64) -> i64 {
    // ymd is monotonic: search from an estimate.
    let mut d = (y - 1970) * 365 + (y - 1969) / 4 - 2;
    while year_of(d) >= y {
        d -= 1;
    }
    while year_of(d) < y {
        d += 1;
    }
    d
}

fn is_done(s: &str) -> bool {
    DONE.iter().any(|d| s.trim().eq_ignore_ascii_case(d))
}

fn pct(part: f32, whole: f32) -> f32 {
    if whole > 0.0 { part * 100.0 / whole } else { 0.0 }
}

/// "12%", or "<1%" for a small non-zero share.
pub fn pct_text(p: f32) -> String {
    if p > 0.0 && p < 1.0 { "<1%".into() } else { format!("{}%", p.round() as i64) }
}

/// "+12% vs last year" / "-3 vs last year".
fn delta(this: f32, last: f32, minutes: bool) -> String {
    let d = this - last;
    if last <= 0.0 {
        return String::new();
    }
    let sign = if d >= 0.0 { "▲" } else { "▼" };
    let v = if minutes { hours(d.abs()) } else { num(d.abs().round() as i64) };
    format!("{sign} {v} vs last year")
}

fn run_of(days: &HashSet<i64>) -> Option<(i64, i64)> {
    days.iter().filter(|d| !days.contains(&(*d - 1))).map(|&d| {
        let mut n = 0;
        while days.contains(&(d + n)) {
            n += 1;
        }
        (d, n)
    }).max_by_key(|&(d, n)| (n, -d))
}

/// What one year adds up to, for comparing.
struct Sum {
    minutes: f32,
    games: usize,
    sessions: usize,
    unlocks: usize,
    streak: i64,
    finished: usize,
}

impl Replay {
    /// `canon`: one id per game across its versions; `today` the local day; `off` unix → local seconds.
    pub fn build(data: &Data, games: &[Game], canon: &dyn Fn(i64) -> i64, year: Option<i64>, today: i64, off: &dyn Fn(i64) -> i64) -> Replay {
        let names: HashMap<i64, &Game> = games.iter().filter(|g| !g.hidden).map(|g| (g.id, g)).collect();
        let shown = |id: &i64| names.contains_key(id);
        let day = |t: i64| day_of(off(t));
        // Sessions in local time, versions folded: (game, local start, minutes, kind, version played).
        let mut sessions: Vec<(i64, i64, i64, i64, i64)> = data.sessions.iter().filter(|s| shown(&s.0)).map(|&(g, t, m, k)| (canon(g), off(t), m, k, g)).collect();
        // (game, name, local day, percent, icon, version)
        let unlocks: Vec<(i64, &str, i64, Option<f64>, &str, i64)> = data.unlocks.iter().filter(|u| shown(&u.0)).map(|(g, n, t, p, i)| (canon(*g), n.as_str(), day(*t), *p, i.as_str(), *g)).collect();
        let since = data.since.map(day);
        // When Gamut itself began recording: its first Steam scan or timed session (Playnite's and the Deck's history are older).
        let rec_start = data.scan_first.into_iter().chain(data.sessions.iter().filter(|s| matches!(s.3, 0 | 1)).map(|s| s.1)).min().map(day);
        // A version's play is known from its first recorded session, or from when Gamut began.
        // Not the Deck's: its history says nothing about play elsewhere then.
        let mut first_seen: HashMap<i64, i64> = HashMap::new();
        for s in sessions.iter().filter(|s| s.3 != gamut_core::deck::KIND) {
            let e = first_seen.entry(s.4).or_insert(i64::MAX);
            *e = (*e).min(day_of(s.1));
        }
        let cutoff = |v: i64| first_seen.get(&v).copied().unwrap_or(i64::MAX).min(rec_start.unwrap_or(i64::MAX));
        sessions.extend(estimates(&names, &sessions, &unlocks, &cutoff, canon));
        let mut years: Vec<i64> = sessions.iter().map(|s| year_of(day_of(s.1))).chain(unlocks.iter().map(|u| year_of(u.2))).collect::<HashSet<_>>().into_iter().collect();
        years.sort_unstable_by(|a, b| b.cmp(a));
        // December shows the year ending; January still the one just over.
        let (ty, tm, _) = ymd(today);
        // This year's Replay opens on 1 December; until then the last one is shown.
        if tm < 12 {
            years.retain(|y| *y != ty);
        }
        let default = if tm == 12 || !years.contains(&(ty - 1)) { ty } else { ty - 1 };
        let year = year.filter(|y| tm == 12 || *y != ty).or_else(|| years.contains(&default).then_some(default)).or_else(|| years.first().copied()).unwrap_or(ty);
        if year == ty && tm < 12 {
            return Replay { year, years, nothing: true, locked: true, ..Default::default() };
        }
        if !years.contains(&year) {
            years.insert(0, year);
            years.sort_unstable_by(|a, b| b.cmp(a));
        }
        let (start, end) = (jan1(year), jan1(year + 1));
        let in_year = |d: i64| d >= start && d < end;
        let game = |id: i64| names.get(&id).copied();

        let mut r = Replay { year, years, ..Default::default() };
        if tm < 12 {
            r.notes.push(format!("Your {ty} Replay opens on 1 December."));
        }
        let estimated = sessions.iter().any(|s| s.3 == EST && in_year(day_of(s.1)));
        let deck = sessions.iter().any(|s| s.3 == gamut_core::deck::KIND && in_year(day_of(s.1)));
        let on_pc = if deck { " on the PC" } else { "" };
        if let Some(s) = rec_start.filter(|s| *s > start && *s < end) {
            let before = if estimated { "is estimated from achievements" } else { "isn't in it" };
            r.notes.push(format!("Gamut started recording play{on_pc} on {}; earlier {year} play {before}.", date(s)));
        } else if estimated {
            r.notes.push(format!("Gamut didn't record play{on_pc} in {year}: playtime is estimated from the days you unlocked achievements."));
        } else if deck && since.is_none_or(|s| s >= end) && rec_start.is_none_or(|s| s >= end) {
            r.notes.push(format!("Only Steam Deck play was recorded in {year}."));
        } else if since.is_none_or(|s| s >= end) && rec_start.is_none_or(|s| s >= end) {
            r.notes.push(format!("No play was recorded in {year}; only achievements are shown."));
        }
        if estimated {
            r.notes.push("~ Estimated: a game's time from before recording, spread over its achievement days. Games without dated achievements aren't in it.".into());
        }
        if today < end {
            r.notes.push(format!("{year} isn't over yet: this is your year so far, up to {}.", date(today)));
        }

        let year_sessions: Vec<_> = sessions.iter().filter(|s| in_year(day_of(s.1))).copied().collect();
        // Recorded ones only: counts, streaks and hours of the day can't come from estimates.
        let real: Vec<_> = year_sessions.iter().filter(|s| s.3 != EST).copied().collect();
        r.recorded = !real.is_empty();
        r.estimated = year_sessions.iter().filter(|s| s.3 == EST).map(|s| s.2 as f32).sum();
        // Which version to show for a game: the one played most this year (the main one on a tie).
        let mut per_version: HashMap<i64, f32> = HashMap::new();
        for s in &year_sessions {
            *per_version.entry(s.4).or_default() += s.2 as f32;
        }
        let mut shown_as: HashMap<i64, (i64, f32)> = HashMap::new();
        for (&v, &m) in &per_version {
            let e = shown_as.entry(canon(v)).or_insert((v, -1.0));
            if m > e.1 || (m == e.1 && canon(v) == v) {
                *e = (v, m);
            }
        }
        let disp = |g: i64| shown_as.get(&g).map_or(g, |e| e.0);
        let year_unlocks: Vec<_> = unlocks.iter().filter(|u| in_year(u.2)).cloned().collect();
        r.nothing = year_sessions.is_empty() && year_unlocks.is_empty();
        let total: f32 = year_sessions.iter().map(|s| s.2 as f32).sum();
        r.minutes = total;

        // Per game this year.
        let mut by_game: HashMap<i64, f32> = HashMap::new();
        let mut by_month: Vec<HashMap<i64, f32>> = vec![HashMap::new(); 12];
        let mut active: HashSet<i64> = HashSet::new();
        for &(g, t, m, _, _) in &year_sessions {
            *by_game.entry(g).or_default() += m as f32;
            let d = day_of(t);
            *by_month[ymd(d).1 - 1].entry(g).or_default() += m as f32;
            active.insert(d);
        }
        let played_days: HashSet<i64> = real.iter().map(|s| day_of(s.1)).collect();
        let on_deck: Vec<_> = real.iter().filter(|s| s.3 == gamut_core::deck::KIND).collect();
        if !on_deck.is_empty() {
            let mut games: HashMap<i64, f32> = HashMap::new();
            for s in &on_deck {
                *games.entry(disp(s.0)).or_default() += s.2 as f32;
            }
            let mut games: Vec<(i64, f32)> = games.into_iter().collect();
            games.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            let minutes: f32 = on_deck.iter().map(|s| s.2 as f32).sum();
            r.deck = Some(DeckYear {
                minutes,
                share: pct(minutes, total),
                sessions: on_deck.len(),
                days: on_deck.iter().map(|s| day_of(s.1)).collect::<HashSet<_>>().len(),
                games,
            });
        }
        // All-time recorded minutes and first/previous session per game (for new / returning).
        let mut recorded: HashMap<i64, i64> = HashMap::new();
        let mut first: HashMap<i64, i64> = HashMap::new();
        let mut count: HashMap<i64, usize> = HashMap::new();
        for &(g, t, m, k, _) in &sessions {
            *recorded.entry(g).or_default() += m;
            let f = first.entry(g).or_insert(i64::MAX);
            *f = (*f).min(day_of(t));
            if k != EST {
                *count.entry(g).or_default() += 1;
            }
        }
        // Playtime summed over a game's versions.
        let mut owned: HashMap<i64, i64> = HashMap::new();
        for g in names.values() {
            *owned.entry(canon(g.id)).or_default() += g.playtime_min;
        }
        // Played for the first time this year: first session here, and no play from before recording.
        let is_new = |g: i64| first.get(&g).is_some_and(|f| in_year(*f)) && owned.get(&g).copied().unwrap_or(0) <= recorded.get(&g).copied().unwrap_or(0) + 60;
        let new_games: Vec<i64> = by_game.keys().copied().filter(|g| is_new(*g)).collect();

        // Every game, per month and for the year.
        let mut est: HashSet<(usize, i64)> = HashSet::new();
        for s in year_sessions.iter().filter(|s| s.3 == EST) {
            est.insert((ymd(day_of(s.1)).1 - 1, s.0));
        }
        let sorted = |m: &HashMap<i64, f32>, total: f32, month: Option<usize>| {
            let mut v: Vec<Played> = m
                .iter()
                .map(|(&g, &min)| Played {
                    id: disp(g),
                    minutes: min,
                    share: pct(min, total),
                    new: is_new(g) && month.is_none_or(|i| first.get(&g).is_some_and(|f| ymd(*f).1 - 1 == i)),
                    estimated: match month {
                        Some(i) => est.contains(&(i, g)),
                        None => (0..12).any(|i| est.contains(&(i, g))),
                    },
                    no_time: None,
                })
                .collect();
            v.sort_by(|a, b| b.minutes.total_cmp(&a.minutes).then(a.id.cmp(&b.id)));
            v
        };
        r.timeline = by_month.iter().enumerate().filter(|m| !m.1.is_empty()).map(|(i, m)| (i, sorted(m, m.values().sum(), Some(i)))).collect();
        r.played = sorted(&by_game, total, None);

        // Top 5.
        let mut ranked: Vec<(i64, f32)> = by_game.iter().map(|(g, m)| (*g, *m)).collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        for &(g, m) in ranked.iter().take(5) {
            let all: Vec<_> = year_sessions.iter().filter(|s| s.0 == g).collect();
            let mut months = [0.0f32; 12];
            for s in &all {
                months[ymd(day_of(s.1)).1 - 1] += s.2 as f32;
            }
            months.iter_mut().for_each(|v| *v = pct(*v, m));
            let mine: Vec<_> = all.iter().filter(|s| s.3 != EST).collect();
            let days: HashSet<i64> = mine.iter().map(|s| day_of(s.1)).collect();
            let first_day = all.iter().map(|s| day_of(s.1)).min().unwrap_or(start);
            let new = is_new(g);
            let (_, fm, _) = ymd(first_day);
            let line = if new { format!("You started this game in {year}, in {}", MONTHS[fm - 1]) } else { format!("You came back to it in {year}") };
            r.top.push(TopGame {
                id: disp(g),
                estimated: all.iter().filter(|s| s.3 == EST).map(|s| s.2 as f32).sum(),
                minutes: m,
                share: pct(m, total),
                sessions: mine.len(),
                longest: mine.iter().map(|s| s.2).max().unwrap_or(0),
                first_day,
                unlocks: year_unlocks.iter().filter(|u| u.0 == g).count(),
                streak: run_of(&days).map_or(0, |r| r.1),
                months,
                line,
            });
        }

        // Months, split by the top games.
        let name = |g: i64| game(g).map_or_else(|| "?".to_string(), |g| g.name.clone());
        for (i, m) in by_month.iter().enumerate() {
            let month_total: f32 = m.values().sum();
            let mut parts: Vec<(Option<usize>, f32)> = r.top.iter().enumerate().map(|(t, tg)| (Some(t), m.get(&canon(tg.id)).copied().unwrap_or(0.0))).filter(|p| p.1 > 0.0).collect();
            let rest = month_total - parts.iter().map(|p| p.1).sum::<f32>();
            if rest > 0.5 {
                parts.push((None, rest));
            }
            let mut games: Vec<(i64, f32)> = m.iter().map(|(g, v)| (*g, *v)).collect();
            games.sort_by(|a, b| b.1.total_cmp(&a.1));
            let mut tip = format!("{} {year}: {} ({} of the year)", MONTHS[i], hours(month_total), pct_text(pct(month_total, total)));
            for (g, v) in games.iter().take(5) {
                tip.push_str(&format!("\n{} · {}", name(disp(*g)), hours(*v)));
            }
            if games.len() > 5 {
                tip.push_str(&format!("\nand {} more", plural(games.len() as i64 - 5, "game")));
            }
            r.months.push(Month { total: month_total, parts, tip });
        }

        // Longest daily streak and what was played in it.
        r.streak = run_of(&played_days).map(|(first, days)| {
            let mut games: HashMap<i64, f32> = HashMap::new();
            for s in real.iter().filter(|s| (first..first + days).contains(&day_of(s.1))) {
                *games.entry(s.4).or_default() += s.2 as f32;
            }
            let mut games: Vec<(i64, f32)> = games.into_iter().collect();
            games.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            let mut seen = HashSet::new();
            Streak { first, days, games: games.into_iter().filter(|g| seen.insert(canon(g.0))).map(|g| g.0).collect() }
        });

        // Achievements.
        r.unlocked = year_unlocks.len();
        r.rare = year_unlocks.iter().filter(|u| u.3.is_some_and(|p| p > 0.0 && p < RARE)).count();
        let mut rarest: Vec<_> = year_unlocks.iter().filter(|u| u.3.is_some_and(|p| p > 0.0)).collect();
        rarest.sort_by(|a, b| a.3.unwrap_or(100.0).total_cmp(&b.3.unwrap_or(100.0)));
        r.rarest = rarest.iter().take(5).map(|u| Rare { game: u.5, name: u.1.to_string(), percent: u.3.unwrap_or(0.0), day: u.2, icon: u.4.to_string() }).collect();
        let mut per_day: BTreeMap<i64, usize> = BTreeMap::new();
        for u in &year_unlocks {
            *per_day.entry(u.2).or_default() += 1;
        }
        r.best_day = per_day.iter().max_by_key(|(d, n)| (**n, **d)).map(|(d, n)| (*d, *n));
        // Shown as the version that has the achievements, once per game.
        let mut sets: Vec<(i64, i64, i64)> = data.sets.iter().filter(|s| shown(&s.0) && s.2 > 1).map(|&(g, n, t)| (g, n, day(t))).filter(|s| in_year(s.2)).collect();
        sets.sort_by_key(|s| (canon(s.0), s.2));
        sets.dedup_by_key(|s| canon(s.0));
        sets.sort_by_key(|s| s.2);
        r.sets = sets;

        // Release age, genres, platforms, stores, series.
        let mut genres: HashMap<String, f32> = HashMap::new();
        let mut platforms: HashMap<String, f32> = HashMap::new();
        let mut stores: HashMap<String, f32> = HashMap::new();
        let mut series: HashMap<String, (f32, Vec<(i64, f32)>)> = HashMap::new();
        let list = |s: &Option<String>| s.as_deref().unwrap_or("").split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect::<HashSet<_>>();
        // By the version played: a Switch copy counts as Switch.
        for (&v, &m) in &per_version {
            let Some(gm) = game(v) else { continue };
            // Release date and genres from the main version when this one has none.
            let main = game(canon(v)).unwrap_or(gm);
            let age = gamut_core::versions::year(gm).or_else(|| gamut_core::versions::year(main)).map(|y| year as i32 - y);
            r.ages[match age {
                Some(a) if a <= 0 => 0,
                Some(a) if a <= RECENT_YEARS => 1,
                Some(_) => 2,
                None => 3,
            }] += m;
            let gs = if list(&gm.genres).is_empty() { list(&main.genres) } else { list(&gm.genres) };
            for x in gs.iter().map(|x| genre(x).to_string()).collect::<HashSet<_>>() {
                *genres.entry(x).or_default() += m;
            }
            let platform = gm.platform.as_deref().and_then(|p| p.split(',').map(str::trim).find(|p| !p.is_empty()));
            *platforms.entry(platform.unwrap_or(if gm.source == Source::Steam { "PC (Windows)" } else { "Not set" }).into()).or_default() += m;
            *stores.entry(Some(health::store(gm)).filter(|s| !s.is_empty()).unwrap_or("No store").into()).or_default() += m;
        }
        for (&g, &m) in &by_game {
            let Some(gm) = game(disp(g)) else { continue };
            for s in list(&gm.series) {
                let e = series.entry(s).or_default();
                e.0 += m;
                e.1.push((disp(g), m));
            }
        }
        let mut genres: Vec<(String, f32)> = genres.into_iter().collect();
        genres.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        genres.truncate(6);
        r.genres = genres;
        let rows = |m: HashMap<String, f32>| {
            let mut v: Vec<Row> = m.into_iter().map(|(label, v)| Row { text: format!("{} · {}", hours(v), pct_text(pct(v, total))), label, value: v, game: None }).collect();
            v.sort_by(|a, b| b.value.total_cmp(&a.value).then(a.label.cmp(&b.label)));
            v.truncate(6);
            v
        };
        (r.platforms, r.stores) = (rows(platforms), rows(stores));
        r.series = series.into_iter().filter(|s| s.1 .1.len() >= 2).max_by(|a, b| a.1 .0.total_cmp(&b.1 .0).then(b.0.cmp(&a.0))).map(|(s, (m, mut gs))| {
            gs.sort_by(|a, b| b.1.total_cmp(&a.1));
            (s, m, gs.into_iter().map(|g| g.0).collect())
        });

        // When: all sessions; Steam's (from scans) have approximate starts.
        r.week_rough = real.iter().any(|s| s.3 == 1);
        for &(_, start, min, _, _) in &real {
            let (mut t, end) = (start, start + min * 60);
            while t < end {
                let next = ((t.div_euclid(3600) + 1) * 3600).min(end);
                r.week[weekday(t.div_euclid(DAY))][(t.rem_euclid(DAY) / 3600) as usize] += (next - t) as f32 / 60.0;
                t = next;
            }
        }
        r.habit = habit(&r.week);

        // Finished: a dated change to Beaten/Completed from a status that wasn't one (Beaten → Completed isn't a new finish).
        // Games done without one (before logging began, bulk imports, upgrades) are dated by their last play or unlock.
        let mut finished: HashMap<i64, Finished> = HashMap::new();
        let mut dated: HashSet<i64> = HashSet::new();
        for (v, st, t, old, _) in data.status.iter().filter(|s| shown(&s.0) && !s.4) {
            let (g, d) = (canon(*v), day(*t));
            if is_done(st) && !is_done(old) {
                dated.insert(g);
                if in_year(d) {
                    finished.insert(g, Finished { id: *v, status: st.trim().to_string(), day: d, approx: false, hltb: None });
                }
            } else if !is_done(st) && in_year(d) {
                finished.remove(&g);
            }
        }
        let mut last: HashMap<i64, i64> = HashMap::new();
        for s in &sessions {
            let e = last.entry(s.0).or_default();
            *e = (*e).max(day_of(s.1));
        }
        for u in &unlocks {
            let e = last.entry(u.0).or_default();
            *e = (*e).max(u.2);
        }
        // Any version marked done counts, the most played first.
        let mut done: Vec<&&Game> = names.values().filter(|g| g.completion.as_deref().is_some_and(is_done)).collect();
        done.sort_by_key(|g| (std::cmp::Reverse(g.playtime_min), g.id));
        for g in done {
            let c = canon(g.id);
            let d = last.get(&c).copied().unwrap_or(0).max(if g.last_played > 0 { day(g.last_played) } else { 0 });
            if !dated.contains(&c) && !finished.contains_key(&c) && in_year(d) {
                finished.insert(c, Finished { id: g.id, status: g.completion.clone().unwrap_or_default().trim().to_string(), day: d, approx: true, hltb: None });
            }
        }
        let mut finished: Vec<Finished> = finished.into_values().collect();
        for f in &mut finished {
            f.hltb = data.hltb.get(&f.id).or(data.hltb.get(&canon(f.id))).filter(|h| h.main > 0).and_then(|h| {
                let mine = owned.get(&canon(f.id)).copied().unwrap_or(0) as f32;
                (mine > 0.0).then(|| {
                    let p = mine * 60.0 * 100.0 / h.main as f32;
                    format!("{} · {}% of HLTB", hours(mine), p.round() as i64)
                })
            });
        }
        finished.sort_by_key(|f| (f.day, f.id));
        r.finished = finished;

        // Played this year without any time for it: finished then, or last played then before recording began.
        let mut no_time: HashMap<i64, (i64, i64)> = HashMap::new();
        for f in &r.finished {
            no_time.insert(canon(f.id), (f.id, f.day));
        }
        let rec = rec_start.unwrap_or(i64::MAX);
        for g in names.values().filter(|g| g.last_played > 0 && g.playtime_min > 0) {
            let d = day(g.last_played);
            if in_year(d) && d < rec {
                no_time.entry(canon(g.id)).or_insert((g.id, d));
            }
        }
        let mut extra: Vec<(i64, i64)> = no_time.into_iter().filter(|(c, _)| !by_game.contains_key(c)).map(|(_, v)| v).collect();
        extra.sort_by_key(|e| (e.1, e.0));
        for (id, d) in extra {
            let p = Played { id, no_time: Some(d), ..Default::default() };
            r.played.push(p.clone());
            let m = ymd(d).1 - 1;
            match r.timeline.iter_mut().find(|t| t.0 == m) {
                Some(t) => t.1.push(p),
                None => r.timeline.push((m, vec![p])),
            }
        }
        r.timeline.sort_by_key(|t| t.0);

        // Backlog finally started: first played this year, owned since an earlier year.
        let mut backlog: Vec<(i64, i64)> = new_games.iter().filter_map(|&g| {
            let added = game(disp(g))?.added;
            let y = year_of(day(added));
            (added > 0 && y < year).then_some((disp(g), added))
        }).collect();
        backlog.sort_by_key(|b| b.1);
        r.backlog = backlog.iter().map(|&(g, added)| Moment { id: g, text: format!("In your library since {}", year_of(day(added))) }).collect();
        // Added this year, not played yet.
        let mut unplayed: Vec<&Game> = names.values().filter(|g| canon(g.id) == g.id && g.added > 0 && in_year(day(g.added)) && owned.get(&g.id).copied().unwrap_or(0) == 0).copied().collect();
        unplayed.sort_by_key(|g| std::cmp::Reverse(g.added));
        r.unplayed = (unplayed.len(), unplayed.iter().take(8).map(|g| g.id).collect());

        // Moments. A Steam session over 16 h is days lumped together while Gamut was closed.
        r.biggest = real.iter().filter(|s| s.3 != 1 || s.2 <= 16 * 60).max_by_key(|s| (s.2, -s.1)).map(|s| Moment {
            id: s.4,
            text: format!("{}{} on {}", if s.3 == 1 { "About " } else { "" }, hours(s.2 as f32), date(day_of(s.1))),
        });
        let mut one: Vec<(i64, i64)> = real
            .iter()
            .filter(|s| s.3 != 1 && s.2 >= 60 && count.get(&s.0) == Some(&1) && owned.get(&s.0).copied().unwrap_or(0) <= s.2 + 30)
            .map(|s| (s.4, s.2))
            .collect();
        one.sort_by_key(|o| std::cmp::Reverse(o.1));
        r.one_sitting = one.iter().take(6).map(|&(g, m)| {
            let done = game(g).and_then(|g| g.completion.as_deref()).is_some_and(is_done);
            Moment { id: g, text: format!("{} in one go{}", hours(m as f32), if done { ", and beaten" } else { "" }) }
        }).collect();
        // Returned after a year or more away (only seen with recorded sessions on both sides).
        let mut returned: Vec<(i64, i64)> = Vec::new();
        for g in by_game.keys() {
            let days: Vec<i64> = sessions.iter().filter(|s| s.0 == *g).map(|s| day_of(s.1)).collect();
            let Some(back) = days.iter().copied().filter(|d| in_year(*d)).min() else { continue };
            if let Some(before) = days.iter().copied().filter(|d| *d < back).max() {
                if back - before >= 365 {
                    returned.push((disp(*g), back - before));
                }
            }
        }
        returned.sort_by_key(|r| std::cmp::Reverse(r.1));
        r.returned = returned.iter().take(5).map(|&(g, gap)| {
            let y = gap / 365;
            Moment { id: g, text: format!("Back after {}", if y >= 2 { format!("{y} years") } else { format!("{} months", gap / 30) }) }
        }).collect();

        // Screenshots: spread over the year, top games' first.
        let mut shots: Vec<&Shot> = data.shots.iter().filter(|s| shown(&s.game_id) && in_year(day(s.taken))).collect();
        shots.sort_by_key(|s| s.taken);
        r.shot_count = shots.len();
        let pick = 12.min(shots.len());
        r.shots = (0..pick).map(|i| shots[i * shots.len() / pick.max(1)].clone()).collect();

        // This year against last year.
        let sum = |y: i64| -> Sum {
            let (a, b) = (jan1(y), jan1(y + 1));
            let ss: Vec<_> = sessions.iter().filter(|s| s.3 != EST && (a..b).contains(&day_of(s.1))).collect();
            let days: HashSet<i64> = ss.iter().map(|s| day_of(s.1)).collect();
            Sum {
                minutes: ss.iter().map(|s| s.2 as f32).sum(),
                games: ss.iter().map(|s| s.0).collect::<HashSet<_>>().len(),
                sessions: ss.len(),
                unlocks: unlocks.iter().filter(|u| (a..b).contains(&u.2)).count(),
                streak: run_of(&days).map_or(0, |r| r.1),
                finished: data.status.iter().filter(|s| shown(&s.0) && !s.4 && is_done(&s.1) && !is_done(&s.3) && (a..b).contains(&day(s.2))).map(|s| canon(s.0)).collect::<HashSet<_>>().len(),
            }
        };
        let (now, last) = (sum(year), sum(year - 1));
        // Play is only comparable when last year was recorded from (nearly) its start.
        let played_last = since.is_some_and(|s| s <= jan1(year - 1) + 14);
        let rel = |a: f32, b: f32| if b > 0.0 { a / b } else { 0.0 };
        if played_last {
            r.compare.push(("Playtime", hours(now.minutes), hours(last.minutes), rel(now.minutes, last.minutes)));
            r.compare.push(("Games played", num(now.games as i64), num(last.games as i64), rel(now.games as f32, last.games as f32)));
            r.compare.push(("Sessions", num(now.sessions as i64), num(last.sessions as i64), rel(now.sessions as f32, last.sessions as f32)));
            r.compare.push(("Longest streak", plural(now.streak, "day"), plural(last.streak, "day"), rel(now.streak as f32, last.streak as f32)));
        }
        if last.unlocks > 0 || now.unlocks > 0 {
            r.compare.push(("Achievements", num(now.unlocks as i64), num(last.unlocks as i64), rel(now.unlocks as f32, last.unlocks as f32)));
        }
        if data.status_since.map(day).is_some_and(|s| s <= jan1(year - 1) + 14) {
            r.compare.push(("Games finished", num(now.finished as i64), num(last.finished as i64), rel(now.finished as f32, last.finished as f32)));
        }

        // Headline numbers.
        // Deltas only between recorded years.
        let d = |a: f32, b: f32, m: bool| if played_last && r.estimated == 0.0 { delta(a, b, m) } else { String::new() };
        let played = if r.estimated > 0.0 { format!("~{}", hours(total)) } else { hours(total) };
        let est_note = if r.estimated > 0.0 { format!("{} estimated", hours(r.estimated)) } else { d(now.minutes, last.minutes, true) };
        r.big = vec![
            Big { value: played, label: "Played", note: est_note },
            Big { value: num(by_game.len() as i64), label: "Games played", note: d(now.games as f32, last.games as f32, false) },
            Big { value: num(new_games.len() as i64), label: "New to you", note: format!("{} returning", num((by_game.len() - new_games.len()) as i64)) },
            Big { value: num(real.len() as i64), label: "Sessions", note: format!("on {}", plural(played_days.len() as i64, "day")) },
            Big { value: num(r.unlocked as i64), label: "Achievements", note: if last.unlocks > 0 { delta(now.unlocks as f32, last.unlocks as f32, false) } else { String::new() } },
            Big { value: plural(r.streak.as_ref().map_or(0, |s| s.days), "day"), label: "Longest streak", note: String::new() },
        ];
        // No recorded sessions: days with play or unlocks, and games finished, instead.
        if !r.recorded {
            r.big[3] = Big { value: num(active.len() as i64), label: "Active days", note: "with play or unlocks".into() };
            r.big[5] = Big { value: num(r.finished.len() as i64), label: "Games finished", note: String::new() };
        }
        r
    }
}

/// Session kind for estimated play.
pub const EST: i64 = 3;

/// Play from before Gamut recorded it, guessed: each version's untracked time (its playtime minus
/// recorded sessions) spread evenly over its achievement days before `cutoff` (when its play began being recorded).
/// One "session" per day, at noon.
fn estimates(names: &HashMap<i64, &Game>, sessions: &[(i64, i64, i64, i64, i64)], unlocks: &[(i64, &str, i64, Option<f64>, &str, i64)], cutoff: &dyn Fn(i64) -> i64, canon: &dyn Fn(i64) -> i64) -> Vec<(i64, i64, i64, i64, i64)> {
    let mut recorded: HashMap<i64, i64> = HashMap::new();
    for s in sessions {
        *recorded.entry(s.4).or_default() += s.2;
    }
    let mut days: HashMap<i64, Vec<i64>> = HashMap::new();
    for u in unlocks.iter().filter(|u| u.2 < cutoff(u.5)) {
        days.entry(u.5).or_default().push(u.2);
    }
    let mut out = Vec::new();
    for (v, mut ds) in days {
        let Some(g) = names.get(&v) else { continue };
        let left = g.playtime_min - recorded.get(&v).copied().unwrap_or(0);
        if left <= 0 {
            continue;
        }
        ds.sort_unstable();
        ds.dedup();
        let n = ds.len() as i64;
        for (i, d) in ds.iter().enumerate() {
            let i = i as i64;
            let m = left * (i + 1) / n - left * i / n;
            if m > 0 {
                out.push((canon(v), d * DAY + 12 * 3600, m, EST, v));
            }
        }
    }
    out
}

/// A name for when you play, and why.
fn habit(week: &[[f32; 24]; 7]) -> (String, String) {
    let total: f32 = week.iter().flatten().sum();
    if total <= 0.0 {
        return (String::new(), String::new());
    }
    let hours_in = |hs: &[usize]| week.iter().map(|d| hs.iter().map(|h| d[*h]).sum::<f32>()).sum::<f32>();
    let night = pct(hours_in(&[22, 23, 0, 1, 2, 3]), total);
    let morning = pct(hours_in(&[5, 6, 7, 8]), total);
    let weekend = pct(week[5].iter().chain(week[6].iter()).sum(), total);
    let (d, h) = (0..7).flat_map(|d| (0..24).map(move |h| (d, h))).max_by(|a, b| week[a.0][a.1].total_cmp(&week[b.0][b.1])).unwrap_or((0, 0));
    let peak = format!("Your peak: {}s around {h:02}:00", WEEKDAYS_LONG[d]);
    if night >= 30.0 {
        ("Night owl".into(), format!("{} of your playtime was after 22:00. {peak}.", pct_text(night)))
    } else if morning >= 15.0 {
        ("Early bird".into(), format!("{} of your playtime was before 9:00. {peak}.", pct_text(morning)))
    } else if weekend >= 45.0 {
        ("Weekend warrior".into(), format!("{} of your playtime was on Saturdays and Sundays. {peak}.", pct_text(weekend)))
    } else {
        ("Any time is game time".into(), format!("You spread your play over the week. {peak}."))
    }
}

const WEEKDAYS_LONG: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

/// Once a year, from 1 December (when it opens) to the end of January: a note that the year's Replay is ready.
pub fn year_end_notice(lib: &Library) -> Option<String> {
    let (y, m, d) = ymd(day_of(gamut_core::local(gamut_core::now())));
    let year = match (m, d) {
        (12, _) => y,
        (1, _) => y - 1,
        _ => return None,
    };
    if lib.meta_value("replay_notice").ok().flatten().is_some_and(|v| v >= year) || lib.stats_since().ok().flatten().is_none() {
        return None;
    }
    lib.set_meta_value("replay_notice", year).ok()?;
    Some(format!("Your Gamut Replay {year} is ready: Statistics → Replay."))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn game(id: i64, name: &str, min: i64) -> Game {
        let mut g = Game::new_custom(name.into(), None);
        (g.id, g.playtime_min) = (id, min);
        g
    }

    const UTC: fn(i64) -> i64 = |t| t;

    /// Unix time of a UTC date and hour.
    pub(crate) fn at(y: i64, m: usize, d: i64, h: i64) -> i64 {
        (jan1(y) + (1..m).map(|k| [31, if y % 4 == 0 { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][k - 1]).sum::<i64>() + d - 1) * DAY + h * 3600
    }

    #[test]
    fn this_year_opens_in_december() {
        let games = vec![game(1, "A", 600)];
        let data = Data { sessions: vec![(1, at(2025, 6, 1, 12), 60, 0), (1, at(2026, 3, 1, 12), 60, 0)], since: Some(at(2025, 1, 1, 0)), ..Default::default() };
        let nov = at(2026, 11, 30, 0) / DAY;
        let r = Replay::build(&data, &games, &|i| i, Some(2026), nov, &UTC);
        assert_eq!((r.year, r.years.clone()), (2025, vec![2025]), "2026 isn't open in November");
        let only = Data { sessions: vec![(1, at(2026, 3, 1, 12), 60, 0)], ..Default::default() };
        assert!(Replay::build(&only, &games, &|i| i, None, nov, &UTC).locked);
        let dec = Replay::build(&data, &games, &|i| i, None, at(2026, 12, 1, 0) / DAY, &UTC);
        assert_eq!((dec.year, dec.locked), (2026, false));
    }

    #[test]
    fn jan1_and_years() {
        assert_eq!(ymd(jan1(2026)), (2026, 1, 1));
        assert_eq!(ymd(jan1(2024) - 1), (2023, 12, 31));
        assert_eq!(ymd(at(2026, 3, 14, 0) / DAY), (2026, 3, 14));
    }

    #[test]
    fn builds_a_year() {
        let mut games = vec![game(1, "Trails", 600), game(2, "Hunter", 300), game(3, "Old", 5000), game(4, "Bought", 0), game(5, "Alt Trails", 0)];
        games[0].added = at(2020, 5, 1, 0);
        games[0].completion = Some("Beaten".into());
        games[0].release_date = Some("2004".into());
        games[1].release_date = Some("2026-02-28".into());
        games[3].added = at(2026, 6, 1, 0);
        let data = Data {
            sessions: vec![
                (3, at(2023, 1, 1, 12), 120, 0),
                (1, at(2026, 1, 10, 23), 300, 0),
                (5, at(2026, 1, 11, 23), 300, 0),
                (2, at(2026, 2, 1, 20), 300, 1),
                (3, at(2026, 3, 1, 12), 60, 0),
                (2, at(2025, 3, 1, 12), 60, 0),
            ],
            unlocks: vec![(1, "Rare one".into(), at(2026, 1, 10, 23), Some(2.5), String::new()), (1, "Common".into(), at(2026, 1, 10, 23), Some(80.0), String::new()), (1, "Old".into(), at(2025, 1, 1, 0), None, String::new())],
            sets: vec![(1, 2, at(2026, 1, 10, 23))],
            status: vec![(1, "Beaten".into(), at(2026, 1, 12, 0), String::new(), false)],
            status_since: Some(at(2025, 12, 1, 0)),
            since: Some(at(2023, 1, 1, 0)),
            ..Default::default()
        };
        // Game 5 is a version of game 1.
        let canon = |id: i64| if id == 5 { 1 } else { id };
        let r = Replay::build(&data, &games, &canon, None, at(2026, 12, 16, 0) / DAY, &UTC);
        assert_eq!(r.year, 2026);
        assert_eq!(r.top.iter().map(|t| t.id).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(r.top[0].minutes, 600.0);
        assert!(r.top[0].line.starts_with("You started") && !r.top[1].line.starts_with("You started"), "Hunter was played in 2025");
        assert_eq!(r.streak.as_ref().map(|s| s.days), Some(2));
        assert_eq!((r.unlocked, r.rare), (2, 1));
        assert_eq!(r.rarest[0].name, "Rare one");
        assert_eq!(r.sets.len(), 1);
        assert_eq!(r.finished.iter().map(|f| (f.id, f.approx)).collect::<Vec<_>>(), [(1, false)]);
        assert_eq!(r.backlog.iter().map(|b| b.id).collect::<Vec<_>>(), [1]);
        assert_eq!(r.unplayed.0, 1);
        assert_eq!(r.returned.iter().map(|m| m.id).collect::<Vec<_>>(), [3]);
        assert_eq!(r.one_sitting.len(), 0);
        assert!(r.biggest.as_ref().is_some_and(|b| b.text.starts_with("5h")));
        assert_eq!(r.habit.0, "Night owl");
        // New (2026), recent (2004 is classic), none recent; Old has no date.
        assert_eq!(r.ages, [300.0, 0.0, 600.0, 60.0]);
        assert!(r.notes.iter().any(|n| n.contains("isn't over")));
        assert!(!r.compare.is_empty());
        assert_eq!(r.months[0].total, 600.0);
        assert_eq!(r.timeline.iter().map(|t| t.0).collect::<Vec<_>>(), [0, 1, 2]);
        assert!(r.timeline[0].1[0].new && r.timeline[0].1[0].share == 100.0);
        assert_eq!(r.played.len(), 3);
        // Last played in 2022, before recording: listed without time.
        games[2].last_played = at(2022, 5, 1, 0);
        let old = Replay::build(&data, &games, &canon, Some(2022), at(2026, 12, 16, 0) / DAY, &UTC);
        assert_eq!(old.played.iter().map(|p| (p.id, p.no_time.is_some())).collect::<Vec<_>>(), [(3, true)]);
        assert_eq!(old.timeline.iter().map(|t| t.0).collect::<Vec<_>>(), [4]);
    }

    #[test]
    fn shows_the_version_played_and_estimates_old_years() {
        // 1 is the main version (PC), 2 the Switch copy that was played; 3 has achievements from 2021.
        let mut games = vec![game(1, "XC3 PC", 30), game(2, "XC3", 600), game(3, "Persona", 1000), game(4, "P5 PC", 0)];
        games[1].platform = Some("Nintendo Switch".into());
        let data = Data {
            sessions: vec![(1, at(2026, 5, 1, 20), 30, 0), (2, at(2026, 5, 2, 20), 600, 0), (3, at(2026, 6, 1, 20), 100, 0)],
            unlocks: vec![(3, "A".into(), at(2021, 3, 1, 12), None, String::new()), (3, "B".into(), at(2021, 7, 1, 12), None, String::new()), (3, "C".into(), at(2026, 6, 1, 21), None, String::new())],
            sets: vec![(3, 3, at(2026, 6, 1, 21))],
            since: Some(at(2026, 1, 1, 0)),
            ..Default::default()
        };
        let canon = |id: i64| match id {
            2 => 1,
            4 => 3,
            _ => id,
        };
        // Persona's main is 4, its achievements are on 3.
        let canon = |id: i64| if id == 3 { 4 } else { canon(id) };
        let r = Replay::build(&data, &games, &canon, Some(2026), at(2026, 12, 16, 0) / DAY, &UTC);
        assert_eq!(r.top[0].id, 2);
        assert_eq!(r.platforms[0].label, "Nintendo Switch");
        assert_eq!(r.sets[0].0, 3);
        assert_eq!((r.estimated, r.recorded), (0.0, true));
        // 2021: Persona's 900 untracked minutes over its two achievement days.
        let old = Replay::build(&data, &games, &canon, Some(2021), at(2026, 12, 16, 0) / DAY, &UTC);
        assert_eq!((old.minutes, old.estimated, old.recorded), (900.0, 900.0, false));
        assert_eq!(old.top[0].id, 3);
        assert_eq!(old.top[0].sessions, 0);
        assert!(old.streak.is_none() && old.biggest.is_none());
        assert_eq!(old.big[3].label, "Active days");
        assert!(old.big[0].value.starts_with('~'));
        // Never more than the game's playtime.
        assert!(old.minutes + 100.0 <= 1000.0);
    }

    #[test]
    fn deck_year() {
        let games = vec![game(1, "PC game", 300), game(2, "Deck game", 300)];
        let k = gamut_core::deck::KIND;
        let data = Data {
            sessions: vec![(1, at(2026, 3, 1, 20), 300, 0), (2, at(2026, 3, 2, 20), 60, k), (2, at(2026, 3, 2, 22), 40, k), (1, at(2026, 4, 1, 20), 100, k)],
            scan_first: Some(at(2026, 1, 1, 0)),
            ..Default::default()
        };
        let r = Replay::build(&data, &games, &|id| id, Some(2026), at(2026, 12, 16, 0) / DAY, &UTC);
        assert!(r.notes.iter().all(|n| !n.contains("No play")));
        let d = r.deck.unwrap();
        assert_eq!((d.minutes, d.sessions, d.days, d.games), (200.0, 3, 2, vec![(1, 100.0), (2, 100.0)]));
        assert_eq!(d.share, 40.0);
    }

    #[test]
    fn deck_history_keeps_pc_estimates() {
        // Played on the Deck in 2023 (recorded), on the PC in 2024 (unrecorded, achievements), Gamut since 2026.
        let games = vec![game(5, "Mixed", 1000)];
        let data = Data {
            sessions: vec![(5, at(2023, 4, 1, 20), 100, gamut_core::deck::KIND), (5, at(2026, 2, 1, 20), 100, 1)],
            unlocks: vec![(5, "A".into(), at(2024, 3, 1, 12), None, String::new()), (5, "B".into(), at(2024, 9, 1, 12), None, String::new())],
            scan_first: Some(at(2026, 1, 1, 0)),
            ..Default::default()
        };
        let r = |y| Replay::build(&data, &games, &|id| id, Some(y), at(2026, 12, 16, 0) / DAY, &UTC);
        assert_eq!((r(2024).minutes, r(2024).estimated), (800.0, 800.0));
        assert_eq!((r(2023).minutes, r(2023).estimated), (100.0, 0.0));
        assert_eq!(r(2023).notes, vec!["Only Steam Deck play was recorded in 2023.".to_string()]);
    }

    #[test]
    fn upgrades_and_bulk_finishes_and_old_history() {
        // 1: beaten in 2025, set to Completed in 2026. 2: finished by a bulk import in 2026. 3: Playnite history from 2019.
        let mut games = vec![game(1, "SH2", 600), game(2, "Bulk", 100), game(3, "Emu", 60), game(4, "Steam old", 300)];
        games[0].completion = Some("Completed".into());
        games[0].last_played = at(2025, 10, 1, 0);
        games[1].completion = Some("Beaten".into());
        let data = Data {
            sessions: vec![(3, at(2019, 5, 1, 12), 60, 2), (2, at(2026, 3, 1, 12), 100, 0)],
            unlocks: vec![(4, "A".into(), at(2022, 3, 1, 12), None, String::new())],
            status: vec![(1, "Completed".into(), at(2026, 12, 1, 0), "Beaten".into(), false), (2, "Beaten".into(), at(2026, 12, 2, 0), String::new(), true)],
            status_since: Some(at(2026, 11, 1, 0)),
            since: Some(at(2019, 5, 1, 12)),
            scan_first: Some(at(2026, 1, 1, 0)),
            ..Default::default()
        };
        let today = at(2026, 12, 16, 0) / DAY;
        let y25 = Replay::build(&data, &games, &|i| i, Some(2025), today, &UTC);
        assert_eq!(y25.finished.iter().map(|f| (f.id, f.approx)).collect::<Vec<_>>(), [(1, true)], "an upgrade keeps the old finish");
        let y26 = Replay::build(&data, &games, &|i| i, Some(2026), today, &UTC);
        assert_eq!(y26.finished.iter().map(|f| (f.id, f.approx)).collect::<Vec<_>>(), [(2, true)], "a bulk finish is dated by last play");
        // Emu's 2019 history doesn't stop 2022's estimate for another game.
        let y22 = Replay::build(&data, &games, &|i| i, Some(2022), today, &UTC);
        assert_eq!(y22.estimated, 300.0);
    }

    #[test]
    fn recording_started_late_and_dates_by_last_play() {
        let mut games = vec![game(1, "A", 100)];
        games[0].completion = Some("Completed".into());
        let data = Data {
            sessions: vec![(1, at(2026, 6, 2, 12), 100, 0)],
            status_since: Some(at(2026, 9, 1, 0)),
            since: Some(at(2026, 6, 1, 0)),
            ..Default::default()
        };
        let r = Replay::build(&data, &games, &|i| i, Some(2026), at(2027, 1, 5, 0) / DAY, &UTC);
        assert!(r.notes.iter().any(|n| n.contains("started recording")));
        assert!(r.finished[0].approx);
        assert_eq!(r.one_sitting.len(), 1);
        assert!(r.compare.is_empty());
        // January defaults to the year just over.
        assert_eq!(Replay::build(&data, &games, &|i| i, None, at(2027, 1, 5, 0) / DAY, &UTC).year, 2026);
    }
}
