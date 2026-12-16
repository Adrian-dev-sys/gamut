//! The Statistics tab: all-time totals, recorded activity, and what's in the library. Docs: docs/statistics.md.
use crate::theme::{self, ACCENT, CARD, CARD_HI, TEXT, TEXT_DIM};
use crate::thumbs::ThumbCache;
use egui::{pos2, vec2, Align2, Color32, CornerRadius, FontId, Rect, RichText, Sense, Stroke, Ui};
use gamut_core::{health, Game, Library, Source};
use std::collections::{BTreeMap, HashMap, HashSet};

pub(crate) const DAY: i64 = 86_400;
pub(crate) const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
pub(crate) const GAP: f32 = 16.0;
/// Covers are decoded at exactly this width.
const COVER_W: f32 = 124.0;
/// How much of the accent color each heatmap step has.
const STEPS: [f32; 4] = [0.28, 0.5, 0.75, 1.0];

/// Local day number (days since 1970-01-01 in local time).
/// The day of a local timestamp.
pub(crate) fn day_of(local: i64) -> i64 {
    local.div_euclid(DAY)
}

/// Day number → (year, month 1-12, day).
pub(crate) fn ymd(days: i64) -> (i64, usize, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m as usize, d)
}

fn month_of(day: i64) -> i64 {
    let (y, m, _) = ymd(day);
    y * 12 + m as i64 - 1
}

/// Monday = 0.
pub(crate) fn weekday(day: i64) -> usize {
    (day + 3).rem_euclid(7) as usize
}

pub(crate) fn date(day: i64) -> String {
    let (y, m, d) = ymd(day);
    format!("{d:02}/{m:02}/{y}")
}

/// "7,300"
pub(crate) fn num(n: i64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub(crate) fn hours(min: f32) -> String {
    match min.round() as i64 {
        0 => "0h".into(),
        m if m < 60 => format!("{m}m"),
        m if m < 1200 && m % 60 != 0 => format!("{}h {:02}m", m / 60, m % 60),
        m => format!("{}h", num(m / 60)),
    }
}

pub(crate) fn plural(n: i64, what: &str) -> String {
    format!("{} {what}{}", num(n), if n == 1 { "" } else { "s" })
}

fn games_text(v: f32) -> String {
    plural(v as i64, "game")
}

fn unlocks_text(v: f32) -> String {
    plural(v as i64, "achievement")
}

fn size(bytes: i64) -> String {
    let gb = bytes as f64 / 1_073_741_824.0;
    if gb >= 1024.0 { format!("{:.2} TB", gb / 1024.0) } else { format!("{gb:.1} GB") }
}

/// The same genre under two names (Steam's and IGDB's).
pub(crate) fn genre(g: &str) -> &str {
    match g {
        "Role-playing (RPG)" => "RPG",
        "Simulator" => "Simulation",
        g => g,
    }
}

#[derive(Clone, Copy, PartialEq)]
enum View {
    Overview,
    Activity,
    Games,
    Replay,
}

/// Where the play happened (Activity filter).
#[derive(Clone, Copy, PartialEq)]
enum Device {
    All,
    Pc,
    Deck,
}

impl Device {
    fn has(self, kind: i64) -> bool {
        match self {
            Device::All => true,
            Device::Pc => kind != gamut_core::deck::KIND,
            Device::Deck => kind == gamut_core::deck::KIND,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Span {
    Days,
    Months,
    Years,
}

/// (game id, local day, amount)
type Item = (i64, i64, f32);
type Names<'a> = HashMap<i64, &'a Game>;

/// One bar or heatmap cell: axis label, value, tooltip.
#[derive(Default, Clone)]
pub(crate) struct Bar {
    pub(crate) label: String,
    pub(crate) value: f32,
    pub(crate) tip: String,
}

/// A ranked row; with a game, a click opens it.
#[derive(Clone)]
pub(crate) struct Row {
    pub(crate) label: String,
    pub(crate) value: f32,
    pub(crate) text: String,
    pub(crate) game: Option<i64>,
}

pub(crate) struct Cover {
    pub(crate) id: i64,
    pub(crate) name: String,
    pub(crate) has_cover: bool,
    pub(crate) text: String,
}

#[derive(Default)]
pub(crate) struct Tile {
    pub(crate) label: &'static str,
    pub(crate) value: String,
    pub(crate) note: String,
    pub(crate) tip: &'static str,
}

pub(crate) fn tile(label: &'static str, value: String, note: String, tip: &'static str) -> Tile {
    Tile { label, value, note, tip }
}

/// What the chosen period shows.
#[derive(Default)]
struct Activity {
    tiles: Vec<Tile>,
    play: Vec<Bar>,
    unlocks: Vec<Bar>,
    top: Vec<Row>,
    /// Minutes by weekday and hour.
    week: [[f32; 24]; 7],
}

/// All-time numbers.
#[derive(Default)]
struct Totals {
    tiles: Vec<Tile>,
    top: Vec<Cover>,
    runners_up: Vec<Row>,
    platforms: Vec<Row>,
    genres: Vec<Row>,
    completion: Vec<Row>,
    lengths: Vec<Bar>,
    game_tiles: Vec<Tile>,
    unplayed: Vec<Cover>,
    stores: Vec<Row>,
    biggest: Vec<Row>,
    series: Vec<Row>,
    released: Vec<Bar>,
    added: Vec<Bar>,
    /// One cell per day of the last year, from a Monday: unlocks, playtime.
    calendars: [Vec<Bar>; 2],
}

/// Everything the tab shows, computed when it's read, not while drawing.
pub struct Stats {
    today: i64,
    since: Option<i64>,
    /// (game id, local start, minutes) on `device`.
    sessions: Vec<(i64, i64, i64)>,
    /// Every session with its kind; `sessions` is picked from it.
    all: Vec<(i64, i64, i64, i64)>,
    device: Device,
    unlocks: Vec<Item>,
    totals: Totals,
    activity: Activity,
    view: View,
    span: Span,
    calendar: usize,
    pub loaded: f64,
    pub dirty: bool,
    /// Built when its view is first opened.
    replay: Option<crate::replay_view::ReplayView>,
}

impl Stats {
    pub fn load(lib: &Library, games: &[Game], now: f64) -> Self {
        let off = &gamut_core::local;
        let today = day_of(off(gamut_core::now()));
        let sessions = lib.sessions_with_kind().unwrap_or_default();
        let unlocks = lib.unlock_times().unwrap_or_default();
        let since = lib.stats_since().ok().flatten();
        Stats::build(games, sessions, unlocks, since, (today, off), now)
    }

    fn build(games: &[Game], all: Vec<(i64, i64, i64, i64)>, unlocks: Vec<(i64, i64)>, since: Option<i64>, (today, off): (i64, &dyn Fn(i64) -> i64), now: f64) -> Self {
        let visible: Vec<&Game> = games.iter().filter(|g| !g.hidden).collect();
        let names: Names = visible.iter().map(|g| (g.id, *g)).collect();
        let all: Vec<_> = all.into_iter().filter(|s| names.contains_key(&s.0)).map(|(g, t, m, k)| (g, off(t), m, k)).collect();
        let sessions: Vec<_> = all.iter().map(|s| (s.0, s.1, s.2)).collect();
        let unlocks: Vec<Item> = unlocks.into_iter().filter(|u| names.contains_key(&u.0)).map(|(g, t)| (g, day_of(off(t)), 1.0)).collect();
        let since = since.map(|t| day_of(off(t)));
        let totals = totals(&visible, &names, &sessions, &unlocks, since, (today, off));
        let span = Span::Days;
        let activity = activity(&names, &sessions, &unlocks, span, today);
        Stats { today, since, sessions, all, device: Device::All, unlocks, totals, activity, view: View::Overview, span, calendar: 0, loaded: now, dirty: false, replay: None }
    }

    pub fn refresh(&mut self, lib: &Library, games: &[Game], now: f64) {
        let (view, span, calendar, device) = (self.view, self.span, self.calendar, self.device);
        let replay = self.replay.take().map(|mut r| {
            r.stale = true;
            r
        });
        *self = Stats { view, calendar, replay, ..Stats::load(lib, games, now) };
        self.set_span(span, device, games);
    }

    fn set_span(&mut self, span: Span, device: Device, games: &[Game]) {
        if span != self.span || device != self.device {
            let names: Names = games.iter().filter(|g| !g.hidden).map(|g| (g.id, g)).collect();
            (self.span, self.device) = (span, device);
            self.sessions = self.all.iter().filter(|s| device.has(s.3)).map(|s| (s.0, s.1, s.2)).collect();
            self.activity = activity(&names, &self.sessions, &self.unlocks, span, self.today);
        }
    }
}

/// Days of play: (minutes per game and day).
fn per_day(sessions: &[(i64, i64, i64)]) -> Vec<Item> {
    sessions.iter().map(|&(g, t, m)| (g, t.div_euclid(DAY), m as f32)).collect()
}

/// Current and longest run of days. Today only counts once played; until then the current run ends yesterday.
fn streaks(days: &HashSet<i64>, today: i64) -> (i64, i64) {
    let run = |mut d: i64| {
        let mut n = 0;
        while days.contains(&d) {
            n += 1;
            d -= 1;
        }
        n
    };
    let now = run(if days.contains(&today) { today } else { today - 1 });
    (now, days.iter().filter(|d| !days.contains(&(*d + 1))).map(|d| run(*d)).max().unwrap_or(0))
}

/// Groups items into bars, one per key, with the top 3 games in the tooltip.
fn group(items: &[Item], keys: impl Iterator<Item = i64>, key: impl Fn(i64) -> i64, label: impl Fn(i64) -> (String, String), names: &Names, fmt: fn(f32) -> String) -> Vec<Bar> {
    let mut per: HashMap<i64, HashMap<i64, f32>> = HashMap::new();
    for &(g, day, v) in items {
        *per.entry(key(day)).or_default().entry(g).or_default() += v;
    }
    let bar = |k| {
        let mut top: Vec<(i64, f32)> = per.get(&k).into_iter().flatten().map(|(g, v)| (*g, *v)).collect();
        top.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        let value = top.iter().map(|t| t.1).sum();
        let (label, long) = label(k);
        let mut tip = format!("{long}\n{}", fmt(value));
        for (game, v) in top.iter().take(3).filter_map(|(g, v)| Some((names.get(g)?, *v))) {
            tip.push_str(&format!("\n  {} · {}", game.name, fmt(v)));
        }
        Bar { label, value, tip }
    };
    keys.map(bar).collect()
}

fn day_label(d: i64) -> (String, String) {
    let (_, m, dd) = ymd(d);
    (format!("{dd}/{m}"), format!("{} {}", WEEKDAYS[weekday(d)], date(d)))
}

fn month_label(k: i64) -> (String, String) {
    let m = MONTHS[k.rem_euclid(12) as usize];
    (m.into(), format!("{m} {}", k.div_euclid(12)))
}

/// The last 30 days, 12 months, or every year (20 at most).
fn buckets(items: &[Item], span: Span, today: i64, names: &Names, fmt: fn(f32) -> String) -> Vec<Bar> {
    match span {
        Span::Days => group(items, today - 29..=today, |d| d, day_label, names, fmt),
        Span::Months => group(items, month_of(today) - 11..=month_of(today), month_of, month_label, names, fmt),
        Span::Years => {
            let this = ymd(today).0;
            let first = items.iter().map(|i| ymd(i.1).0).min().unwrap_or(this).max(this - 19);
            group(items, first..=this, |d| ymd(d).0, |k| (k.to_string(), k.to_string()), names, fmt)
        }
    }
}

fn in_span(day: i64, span: Span, today: i64) -> bool {
    match span {
        Span::Days => day > today - 30,
        Span::Months => month_of(day) > month_of(today) - 12,
        Span::Years => true,
    }
}

fn activity(names: &Names, sessions: &[(i64, i64, i64)], unlocks: &[Item], span: Span, today: i64) -> Activity {
    let recent: Vec<_> = sessions.iter().filter(|s| in_span(s.1.div_euclid(DAY), span, today)).copied().collect();
    let days = per_day(&recent);
    let unlocked: Vec<Item> = unlocks.iter().filter(|u| in_span(u.1, span, today)).copied().collect();
    let total: f32 = days.iter().map(|d| d.2).sum();
    let mut by_game: HashMap<i64, f32> = HashMap::new();
    let mut week = [[0.0f32; 24]; 7];
    for &(g, start, min) in &recent {
        *by_game.entry(g).or_default() += min as f32;
        // Split over the hours it ran through.
        let (mut t, end) = (start, start + min * 60);
        while t < end {
            let next = ((t.div_euclid(3600) + 1) * 3600).min(end);
            week[weekday(t.div_euclid(DAY))][(t.rem_euclid(DAY) / 3600) as usize] += (next - t) as f32 / 60.0;
            t = next;
        }
    }
    let active: HashSet<i64> = days.iter().map(|d| d.1).collect();
    let longest = recent.iter().max_by_key(|s| s.2);
    let name = |id: i64| names.get(&id).map_or(String::new(), |g| g.name.clone());
    let mut best: BTreeMap<i64, i64> = BTreeMap::new();
    for u in &unlocked {
        *best.entry(u.1).or_default() += 1;
    }
    let best = best.iter().max_by_key(|(d, n)| (**n, **d)).map_or(String::new(), |(d, n)| format!("Best day: {} on {}", num(*n), date(*d)));
    let mut top: Vec<Row> = by_game.iter().map(|(g, v)| Row { label: name(*g), value: *v, text: hours(*v), game: Some(*g) }).collect();
    sort(&mut top, 10);
    let average = if recent.is_empty() { 0.0 } else { total / recent.len() as f32 };
    const ABOUT: &str = "Steam sessions come from library scans, so their start is approximate; time played while Gamut was closed counts as one session";
    Activity {
        tiles: vec![
            tile("Playtime", hours(total), format!("on {}", plural(active.len() as i64, "day")), "Recorded playtime"),
            tile("Games played", num(by_game.len() as i64), plural(recent.len() as i64, "session"), "Games with recorded sessions"),
            tile("Average session", hours(average), String::new(), ABOUT),
            tile("Longest session", hours(longest.map_or(0.0, |s| s.2 as f32)), longest.map_or(String::new(), |s| name(s.0)), ABOUT),
            tile("Achievements", num(unlocked.len() as i64), best, "Achievements unlocked"),
        ],
        play: buckets(&days, span, today, names, hours),
        unlocks: buckets(&unlocked, span, today, names, unlocks_text),
        top,
        week,
    }
}

fn totals(games: &[&Game], names: &Names, sessions: &[(i64, i64, i64)], unlocks: &[Item], since: Option<i64>, (today, off): (i64, &dyn Fn(i64) -> i64)) -> Totals {
    let count = games.len() as i64;
    let percent = |n: i64| if count == 0 { 0 } else { (n as f64 * 100.0 / count as f64).round() as i64 };
    let mut played: Vec<&Game> = games.iter().filter(|g| g.playtime_min > 0).copied().collect();
    played.sort_by(|a, b| b.playtime_min.cmp(&a.playtime_min).then_with(|| a.name.cmp(&b.name)));
    let total: i64 = played.iter().map(|g| g.playtime_min).sum();
    let median = played.get(played.len() / 2).map_or(0, |g| g.playtime_min);
    let average = if played.is_empty() { 0.0 } else { total as f32 / played.len() as f32 };
    let days = per_day(sessions);
    let month = |m: i64| days.iter().filter(|s| month_of(s.1) == m).map(|s| s.2).sum::<f32>();
    let (streak, longest) = streaks(&days.iter().map(|s| s.1).collect(), today);
    let this = month_of(today);
    // Only a month recorded from its first day is worth comparing.
    let month_note = match since {
        Some(d) if month_of(d - 1) < this - 1 => format!("{} last month", hours(month(this - 1))),
        Some(d) if month_of(d) >= this - 1 => format!("Recorded since {}", date(d)),
        _ => String::new(),
    };
    let cover = |g: &Game, text: String| Cover { id: g.id, name: g.name.clone(), has_cover: g.has_cover, text };

    // Time (and games) per platform, genre, series and store.
    let mut platforms: HashMap<String, f32> = HashMap::new();
    let mut genres: HashMap<String, f32> = HashMap::new();
    let mut series: HashMap<String, f32> = HashMap::new();
    let mut stores: HashMap<String, (i64, i64)> = HashMap::new();
    let mut completion: HashMap<String, f32> = HashMap::new();
    for g in games {
        let min = g.playtime_min as f32;
        if min > 0.0 {
            let platform = g.platform.as_deref().and_then(|p| p.split(',').map(str::trim).find(|p| !p.is_empty()));
            let platform = platform.unwrap_or(if g.source == Source::Steam { "PC (Windows)" } else { "Not set" });
            *platforms.entry(platform.into()).or_default() += min;
            let list = |s: &Option<String>| s.as_deref().unwrap_or("").split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect::<HashSet<_>>();
            for x in list(&g.genres).iter().map(|x| genre(x)).collect::<HashSet<_>>() {
                *genres.entry(x.into()).or_default() += min;
            }
            for x in list(&g.series) {
                *series.entry(x).or_default() += min;
            }
        }
        let store = Some(health::store(g)).filter(|s| !s.is_empty()).unwrap_or("No store");
        let s = stores.entry(store.into()).or_default();
        (s.0, s.1) = (s.0 + 1, s.1 + g.playtime_min);
        let status = g.status().unwrap_or("Not set");
        *completion.entry(status.into()).or_default() += 1.0;
    }
    let mut stores: Vec<Row> = stores
        .into_iter()
        .map(|(label, (n, min))| Row { label, value: n as f32, text: if min > 0 { format!("{} · {}", games_text(n as f32), hours(min as f32)) } else { games_text(n as f32) }, game: None })
        .collect();
    sort(&mut stores, 10);

    // Disk space.
    let installed: Vec<&Game> = games.iter().filter(|g| g.installed).copied().collect();
    let mut sized: Vec<(&Game, i64)> = installed.iter().filter_map(|g| Some((*g, g.install_size.filter(|s| *s > 0)?))).collect();
    sized.sort_by_key(|s| std::cmp::Reverse(s.1));
    let space: i64 = sized.iter().map(|s| s.1).sum();
    let biggest = sized.iter().take(10).map(|(g, s)| Row { label: g.name.clone(), value: *s as f32, text: size(*s), game: Some(g.id) }).collect();

    // Release years; anything older than 40 years shares the first bar.
    let year = |g: &Game| g.release_date.as_deref().and_then(gamut_core::sync::release_year).map(i64::from).filter(|y| (1950..=ymd(today).0 + 5).contains(y));
    let released: Vec<(&Game, i64)> = games.iter().filter_map(|g| Some((*g, year(g)?))).collect();
    let oldest = released.iter().min_by(|a, b| (a.1, &a.0.name).cmp(&(b.1, &b.0.name)));
    let (first, last) = (released.iter().map(|r| r.1).min(), released.iter().map(|r| r.1).max());
    let released_bars = match (first, last) {
        (Some(a), Some(b)) => {
            let start = a.max(b - 39);
            let mut n: HashMap<i64, i64> = HashMap::new();
            for (_, y) in &released {
                *n.entry((*y).max(start)).or_default() += 1;
            }
            let bar = |y: i64| {
                let value = n.get(&y).copied().unwrap_or(0) as f32;
                let older = if y == start && a < start { " and earlier" } else { "" };
                Bar { label: y.to_string(), value, tip: format!("{y}{older}\n{}", games_text(value)) }
            };
            (start..=b).map(bar).collect()
        }
        _ => Vec::new(),
    };

    let added: Vec<Item> = games.iter().filter(|g| g.added > 0).map(|g| (g.id, day_of(off(g.added)), 1.0)).collect();
    let this_year = added.iter().filter(|a| ymd(a.1).0 == ymd(today).0).count() as i64;
    const LIMITS: [(&str, i64); 6] = [("<1", 1), ("1–5", 5), ("5–20", 20), ("20–50", 50), ("50–100", 100), ("100+", i64::MAX)];
    let lengths = LIMITS.iter().enumerate().map(|(i, (label, to))| {
        let from = if i == 0 { 0 } else { LIMITS[i - 1].1 };
        let n = played.iter().filter(|g| g.playtime_min / 60 >= from && g.playtime_min / 60 < *to).count() as f32;
        Bar { label: label.to_string(), value: n, tip: format!("{label} hours\n{}", games_text(n)) }
    });
    let start = today - 52 * 7 - weekday(today) as i64;
    let calendar = |items: &[Item], fmt| group(items, start..=today, |d| d, day_label, names, fmt);

    Totals {
        tiles: vec![
            tile("Total playtime", hours(total as f32), format!("{:.0} days of play", total as f64 / 1440.0), "All games, including playtime from before Gamut"),
            tile("Games played", num(played.len() as i64), format!("{}% of {}", percent(played.len() as i64), num(count)), "Games with any playtime"),
            tile("Typical game", hours(median as f32), format!("{} on average", hours(average)), "You've played half of your games for less than this, half for longer"),
            tile("This month", hours(month(this)), month_note, "Playtime recorded this month"),
            tile("Play streak", plural(streak, "day"), format!("Longest: {}", plural(longest, "day")), "Days in a row with recorded play"),
        ],
        top: played.iter().take(8).map(|g| cover(g, hours(g.playtime_min as f32))).collect(),
        runners_up: played.iter().take(20).map(|g| Row { label: g.name.clone(), value: g.playtime_min as f32, text: hours(g.playtime_min as f32), game: Some(g.id) }).collect(),
        platforms: ranked(platforms, 10, &hours),
        genres: ranked(genres, 10, &hours),
        series: ranked(series, 10, &hours),
        completion: ranked(completion, 8, &|v| format!("{} · {}%", num(v as i64), percent(v as i64))),
        lengths: lengths.collect(),
        game_tiles: vec![
            tile("Games", num(count), plural(stores.iter().filter(|s| s.label != "No store").count() as i64, "store"), "Not counting hidden games"),
            tile("Installed", num(installed.len() as i64), format!("{}% of your games", percent(installed.len() as i64)), "Games that are ready to play"),
            tile("Disk space", size(space), format!("for {}", games_text(sized.len() as f32)), "Installed games whose size is known"),
            tile("Added this year", num(this_year), String::new(), "When games were first added, here or in Playnite"),
            tile("Oldest game", oldest.map_or("–".into(), |o| o.1.to_string()), oldest.map_or(String::new(), |o| o.0.name.clone()), "By release date"),
        ],
        unplayed: best_unplayed(games).into_iter().take(8).map(|(g, s)| cover(g, format!("Score {s}"))).collect(),
        stores,
        biggest,
        released: released_bars,
        added: buckets(&added, Span::Months, today, &Names::new(), games_text),
        calendars: [calendar(unlocks, unlocks_text), calendar(&days, hours)],
    }
}

/// Never played on any platform or store, by the average of both scores (one alone is often from a few votes).
fn best_unplayed<'a>(games: &[&'a Game]) -> Vec<(&'a Game, i64)> {
    let fresh = |g: &Game| {
        let status = g.status().unwrap_or("").to_lowercase();
        g.playtime_min == 0 && matches!(status.as_str(), "" | "not played" | "plan to play")
    };
    let played: HashSet<String> = games.iter().filter(|g| !fresh(g)).map(|g| health::loose_key(&g.name)).collect();
    let score = |g: &Game| Some((g.critic_score.filter(|s| *s > 0)? + g.community_score.filter(|s| *s > 0)? + 1) / 2);
    let mut best: Vec<(&Game, i64)> = games.iter().filter(|g| fresh(g)).filter_map(|g| Some((*g, score(g)?))).collect();
    best.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.name.cmp(&b.0.name)));
    let mut seen = played;
    best.retain(|(g, _)| seen.insert(health::loose_key(&g.name)));
    best
}

fn sort(rows: &mut Vec<Row>, n: usize) {
    rows.sort_by(|a, b| b.value.total_cmp(&a.value).then_with(|| a.label.cmp(&b.label)));
    rows.truncate(n);
}

fn ranked(m: HashMap<String, f32>, n: usize, fmt: &dyn Fn(f32) -> String) -> Vec<Row> {
    let mut rows: Vec<Row> = m.into_iter().map(|(label, value)| Row { label, value, text: fmt(value), game: None }).collect();
    sort(&mut rows, n);
    rows
}

/// What Replay reads besides the games.
pub struct Sources<'a> {
    pub lib: &'a Library,
    pub shots: &'a [gamut_core::screenshots::Shot],
    pub paths: &'a gamut_core::Paths,
}

/// Screenshots Replay asked to open in the viewer.
pub fn take_shot(st: &mut Stats) -> Option<(Vec<std::path::PathBuf>, usize)> {
    st.replay.as_mut().and_then(|r| r.view_shot.take())
}

/// Draws the tab; returns a game the user clicked.
pub fn show(ui: &mut Ui, st: &mut Stats, games: &[Game], thumbs: &mut ThumbCache, src: &Sources) -> Option<i64> {
    thumbs.set_width((COVER_W * ui.ctx().pixels_per_point()).round() as u32);
    let mut open = None;
    // Each view keeps its own scroll position.
    let key = ("stats_tab", st.view as u8);
    let area = theme::to_top_area(ui, egui::ScrollArea::vertical().id_salt(key).auto_shrink([false, false]), key);
    let out = area.show(ui, |ui| {
        crate::ach_tab::page(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.add_space(10.0);
            let (mut span, mut device) = (st.span, st.device);
            theme::toolbar(ui, |ui| {
                for (v, label) in [(View::Overview, "Overview"), (View::Activity, "Activity"), (View::Games, "Your games"), (View::Replay, "Replay")] {
                    ui.selectable_value(&mut st.view, v, RichText::new(label).size(theme::body() + 1.0));
                }
                if st.view == View::Activity {
                    ui.separator();
                    for (s, label) in [(Span::Days, "30 days"), (Span::Months, "12 months"), (Span::Years, "All years")] {
                        ui.selectable_value(&mut span, s, label);
                    }
                    if st.all.iter().any(|s| s.3 == gamut_core::deck::KIND) {
                        ui.separator();
                        for (d, label) in [(Device::All, "All devices"), (Device::Pc, "PC"), (Device::Deck, "Steam Deck")] {
                            ui.selectable_value(&mut device, d, label);
                        }
                    }
                }
            });
            ui.add_space(GAP - 8.0);
            match st.view {
                View::Overview => {
                    replay_prompt(ui, st);
                    overview(ui, &st.totals, thumbs, &mut open)
                }
                View::Replay => {
                    let rv = st.replay.get_or_insert_with(|| crate::replay_view::ReplayView::load(ui.ctx(), src.lib, games, src.shots));
                    if rv.stale {
                        let year = Some(rv.r.year);
                        rv.reload(src.lib, games, src.shots, year);
                    }
                    crate::replay_view::show(ui, rv, games, thumbs, src.paths, &mut open);
                }
                View::Activity => recorded(ui, st, &mut open),
                View::Games => your_games(ui, &st.totals, thumbs, &mut open),
            }
            st.set_span(span, device, games);
            ui.add_space(28.0);
        });
    });
    theme::to_top_after(ui, &out, key);
    open
}

/// In December and January: a banner that opens the year's Replay.
fn replay_prompt(ui: &mut Ui, st: &mut Stats) {
    let (y, m, _) = ymd(st.today);
    let year = match m {
        12 => y,
        1 => y - 1,
        _ => return,
    };
    if st.sessions.is_empty() && st.unlocks.is_empty() {
        return;
    }
    let clicked = egui::Frame::new().fill(ACCENT().gamma_multiply(0.25)).stroke(Stroke::new(1.0, ACCENT())).corner_radius(10).inner_margin(14).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Your Gamut Replay {year} is ready")).font(theme::bold(theme::body() + 4.0)).color(TEXT()));
            ui.label(RichText::new("Your year in games: top games, habits, streaks and more").color(TEXT_DIM()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.button("Open Replay").clicked()).inner
        })
        .inner
    });
    if clicked.inner {
        st.view = View::Replay;
    }
    ui.add_space(GAP - 8.0);
}

fn overview(ui: &mut Ui, t: &Totals, thumbs: &mut ThumbCache, open: &mut Option<i64>) {
    tiles(ui, &t.tiles);
    card(ui, "Most played", "All time", 0.0, |ui| {
        let shown = covers(ui, &t.top, thumbs, open);
        if t.top.is_empty() {
            empty(ui, "Nothing played yet. Play something and it shows up here.");
        }
        let rest = t.runners_up.get(shown..(shown + 10).min(t.runners_up.len())).unwrap_or_default();
        if !rest.is_empty() {
            ui.add_space(12.0);
            let max = t.runners_up[0].value;
            let (a, b) = rest.split_at(rest.len().div_ceil(2));
            columns(ui, 32.0, |ui, i| hbars(ui, if i == 0 { a } else { b }, max, open));
        }
    });
    pair(ui, "platforms", ["Playtime by platform", "Playtime by genre"], ["All time", "A game can count for several"], |ui, i| {
        ranking(ui, if i == 0 { &t.platforms } else { &t.genres }, "Nothing played yet.", open)
    });
    pair(ui, "progress", ["Completion status", "How long you play games"], ["Share of all games", "Games by hours played"], |ui, i| {
        if i == 0 {
            ranking(ui, &t.completion, "No games yet.", open);
        } else {
            column_chart(ui, "lengths", &t.lengths, false);
        }
    });
}

fn recorded(ui: &mut Ui, st: &mut Stats, open: &mut Option<i64>) {
    let a = &st.activity;
    tiles(ui, &a.tiles);
    let since = match st.device {
        Device::Deck => "Recorded on the Steam Deck by Gamut Recorder (and the PlayTime plugin before it)".to_string(),
        _ => st.since.map_or(String::new(), |d| format!("Recorded since {}: games Gamut starts, and Steam's from library scans", date(d))),
    };
    let nothing = "Nothing recorded for this period. Play something and it shows up here.";
    card(ui, "Playtime", &since, 0.0, |ui| {
        if a.play.iter().all(|b| b.value == 0.0) { empty(ui, nothing) } else { column_chart(ui, "play", &a.play, true) }
    });
    card(ui, "Achievements unlocked", if st.device == Device::All { "" } else { "All devices" }, 0.0, |ui| {
        if st.unlocks.is_empty() {
            empty(ui, "None yet. Add a Steam or RetroAchievements key in Settings, or import games from GOG, Xbox, PlayStation or the EA App.");
        } else if a.unlocks.iter().all(|b| b.value == 0.0) {
            empty(ui, "None in this period.");
        } else {
            column_chart(ui, "ach", &a.unlocks, false);
        }
    });
    pair(ui, "habits", ["Most played", "When you play"], ["In this period", "By weekday and hour; Steam's times are approximate"], |ui, i| {
        if i == 0 {
            ranking(ui, &a.top, nothing, open);
        } else if a.top.is_empty() {
            empty(ui, nothing);
        } else {
            week(ui, &a.week);
        }
    });
    let mut which = st.calendar;
    card(ui, "Last 12 months, day by day", if st.device == Device::All { "" } else { "All devices" }, 0.0, |ui| {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut which, 0, "Achievements");
            ui.selectable_value(&mut which, 1, "Playtime");
        });
        ui.add_space(4.0);
        calendar(ui, &st.totals.calendars[which], st.today);
    });
    st.calendar = which;
}

fn your_games(ui: &mut Ui, t: &Totals, thumbs: &mut ThumbCache, open: &mut Option<i64>) {
    tiles(ui, &t.game_tiles);
    card(ui, "Best rated, not played yet", "Average of critic and community scores. Games you've played on another platform are left out.", 0.0, |ui| {
        if t.unplayed.is_empty() {
            empty(ui, "None right now: these need both scores, which come with game metadata.");
        }
        covers(ui, &t.unplayed, thumbs, open);
    });
    pair(ui, "stores", ["Games by store", "Biggest installed games"], ["With their playtime", "By size on disk"], |ui, i| {
        ranking(ui, if i == 0 { &t.stores } else { &t.biggest }, "No known sizes yet.", open)
    });
    card(ui, "Release years", "When your games first came out", 0.0, |ui| {
        if t.released.is_empty() { empty(ui, "Release dates come with game metadata.") } else { column_chart(ui, "released", &t.released, false) }
    });
    pair(ui, "series", ["Playtime by series", "Added to your library"], ["A game can count for several", "Last 12 months"], |ui, i| {
        if i == 0 {
            ranking(ui, &t.series, "No series with playtime yet; they come with game metadata.", open);
        } else {
            column_chart(ui, "added", &t.added, false);
        }
    });
}

pub(crate) fn empty(ui: &mut Ui, text: &str) {
    ui.label(theme::note(text));
}

/// Text cut to fit `width`.
pub(crate) fn fit(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    ui.painter().layout_job(job)
}

/// Equally wide number tiles, in as few full rows as fit.
pub(crate) fn tiles(ui: &mut Ui, list: &[Tile]) {
    let (b, avail) = (theme::body(), ui.available_width());
    let per_row = [list.len(), 3, 2, 1].into_iter().find(|n| (avail + GAP) / (*n).max(1) as f32 - GAP >= 165.0).unwrap_or(1).max(1);
    for row in list.chunks(per_row) {
        let w = (avail - GAP * (row.len() - 1) as f32) / row.len() as f32;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for t in row {
                let (r, resp) = ui.allocate_exact_size(vec2(w, b * 5.4 + 24.0), Sense::hover());
                let p = ui.painter();
                p.add(theme::card_shadow().as_shape(r, 10));
                p.rect(r, 10.0, CARD_HI(), Stroke::new(1.0, theme::edge()), egui::StrokeKind::Inside);
                let inner = w - 32.0;
                let mut y = r.top() + 12.0;
                for (text, font, color) in [
                    (t.label, FontId::proportional(b), TEXT_DIM()),
                    (&t.value, theme::bold(b + 11.0), TEXT()),
                    (&t.note, FontId::proportional(b - 1.0), TEXT_DIM()),
                ] {
                    let g = fit(ui, text, font, color, inner);
                    let h = g.size().y;
                    ui.painter().galley(pos2(r.left() + 16.0, y), g, color);
                    y += h + 3.0;
                }
                resp.on_hover_text(if t.note.is_empty() { t.tip.to_string() } else { format!("{}\n{}", t.note, t.tip) });
            }
        });
        ui.add_space(GAP - 8.0);
    }
}

/// A titled card. Its content takes up at least `min_h`; returns the height it needed.
pub(crate) fn card(ui: &mut Ui, title: &str, about: &str, min_h: f32, add: impl FnOnce(&mut Ui)) -> f32 {
    let h = theme::card(ui, title, |ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
        // Accent on accent is hard to read.
        ui.visuals_mut().selection.stroke.color = TEXT();
        let h = ui.scope(|ui| {
            if !about.is_empty() {
                ui.label(RichText::new(about).size(theme::body() - 1.0).color(TEXT_DIM()));
                ui.add_space(6.0);
            }
            add(ui);
        });
        let h = h.response.rect.height();
        ui.add_space((min_h - h).max(0.0));
        h
    });
    ui.add_space(GAP - 8.0);
    h
}

/// Two equally wide columns, or one above the other when there's little room.
pub(crate) fn columns(ui: &mut Ui, gap: f32, mut add: impl FnMut(&mut Ui, usize)) {
    let avail = ui.available_width();
    if avail < 720.0 {
        return (0..2).for_each(|i| add(ui, i));
    }
    let w = (avail - gap) / 2.0;
    let y = ui.spacing().item_spacing;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for i in 0..2 {
            ui.allocate_ui_with_layout(vec2(w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(w);
                ui.spacing_mut().item_spacing = y;
                add(ui, i);
            });
        }
    });
}

/// Two cards next to each other, as tall as the taller one was last frame.
pub(crate) fn pair(ui: &mut Ui, id: &str, titles: [&str; 2], about: [&str; 2], mut add: impl FnMut(&mut Ui, usize)) {
    let id = ui.scope_id().with(("stats_pair", id));
    let side = ui.available_width() >= 720.0;
    let min = ui.data(|d| d.get_temp::<f32>(id)).filter(|_| side).unwrap_or(0.0);
    let mut tallest = 0.0f32;
    columns(ui, GAP, |ui, i| tallest = tallest.max(card(ui, titles[i], about[i], min, |ui| add(ui, i))));
    if side {
        // Each card already left its gap.
        ui.add_space(-8.0);
    }
    if side && (tallest - min).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(id, tallest));
        ui.ctx().request_repaint();
    }
}

/// A row of covers with a name and a number; returns how many fit.
pub(crate) fn covers(ui: &mut Ui, list: &[Cover], thumbs: &mut ThumbCache, open: &mut Option<i64>) -> usize {
    let (b, avail) = (theme::body(), ui.available_width());
    let fits = (((avail + 12.0) / (COVER_W + 12.0)).floor().max(1.0) as usize).min(list.len());
    let gap = if fits > 1 { ((avail - COVER_W * fits as f32) / (fits - 1) as f32).min(28.0) } else { 0.0 };
    let ppp = ui.ctx().pixels_per_point();
    let px = (COVER_W * ppp).round();
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for c in &list[..fits] {
            let (r, resp) = ui.allocate_exact_size(vec2(COVER_W, COVER_W * 1.5 + b * 2.0 + 20.0), Sense::click());
            if !ui.is_rect_visible(r) {
                continue;
            }
            // Pixel-aligned at the decoded size, so the texture maps 1:1.
            let cover = Rect::from_min_size(egui::emath::GuiRounding::round_to_pixels(r.min, ppp), vec2(px, (px * 1.5).round()) / ppp);
            match thumbs.get(c.id, c.has_cover) {
                Some(t) => egui::Image::from_texture(t).corner_radius(6).paint_at(ui, cover),
                None => _ = ui.painter().rect_filled(cover, 6.0, CARD_HI()),
            }
            if resp.hovered() {
                ui.painter().rect_stroke(cover, 6.0, Stroke::new(2.0, ACCENT()), egui::StrokeKind::Outside);
            }
            let name = fit(ui, &c.name, FontId::proportional(b), TEXT(), COVER_W);
            let text = fit(ui, &c.text, theme::bold(b), TEXT(), COVER_W);
            let y = cover.bottom() + 8.0;
            let next = y + name.size().y + 2.0;
            ui.painter().galley(pos2(r.left(), y), name, TEXT());
            ui.painter().galley(pos2(r.left(), next), text, TEXT());
            if resp.on_hover_text(format!("{}\n{}", c.name, c.text)).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                *open = Some(c.id);
            }
        }
    });
    fits
}

/// The axis step and how many of them cover `max`: whole numbers, or whole parts of an hour.
fn axis(max: f32, minutes: bool) -> (f32, usize) {
    let small: &[f32] = if minutes { &[1.0, 5.0, 10.0, 15.0, 30.0] } else { &[] };
    let unit = if minutes { 60.0 } else { 1.0 };
    let big = (0..8).flat_map(|e| [1.0, 2.0, 5.0].map(|m| m * 10f32.powi(e) * unit));
    let max = max.max(1.0);
    let step = small.iter().copied().chain(big).find(|s| max / s <= 4.0).unwrap_or(max);
    (step, (max / step).ceil() as usize)
}

/// Single-hue column chart with a quiet grid; the highest bar has its value, the others a tooltip.
pub(crate) fn column_chart(ui: &mut Ui, id: &str, bars: &[Bar], minutes: bool) {
    let fmt = |v: f32| if minutes { hours(v) } else { num(v as i64) };
    let small = FontId::proportional(theme::body() - 1.5);
    let (axis_w, top_h, plot_h, label_h) = (56.0, small.size + 8.0, 170.0, small.size + 12.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), top_h + plot_h + label_h), Sense::hover());
    if !ui.is_rect_visible(rect) || bars.is_empty() {
        return;
    }
    let plot = Rect::from_min_size(pos2(rect.left() + axis_w, rect.top() + top_h), vec2(rect.width() - axis_w, plot_h));
    let highest = bars.iter().map(|b| b.value).fold(0.0, f32::max);
    let (step, n) = axis(highest, minutes);
    let max = step * n as f32;
    let p = ui.painter();
    let grid = CARD().lerp_to_gamma(TEXT_DIM(), 0.18);
    for i in 0..=n {
        let y = plot.bottom() - plot.height() * i as f32 / n as f32;
        p.hline(plot.x_range(), y, Stroke::new(1.0, grid));
        p.text(pos2(plot.left() - 10.0, y), Align2::RIGHT_CENTER, fmt(step * i as f32), small.clone(), TEXT_DIM());
    }
    let slot = plot.width() / bars.len() as f32;
    let bar_w = (slot * 0.62).clamp(2.0, 40.0);
    // Label every bar when there's room, else every few.
    let width = |b: &Bar| p.layout_no_wrap(b.label.clone(), small.clone(), TEXT_DIM()).size().x;
    let widest = bars.iter().map(width).fold(0.0, f32::max) + 6.0;
    let every = ((widest / slot).ceil() as usize).max(1);
    let peak = bars.iter().position(|b| b.value == highest && highest > 0.0);
    let hover = ui.input(|i| i.pointer.hover_pos());
    for (i, b) in bars.iter().enumerate() {
        let cx = plot.left() + slot * (i as f32 + 0.5);
        let col = Rect::from_min_max(pos2(cx - slot / 2.0, plot.top()), pos2(cx + slot / 2.0, plot.bottom()));
        let hot = hover.is_some_and(|h| col.contains(h) && ui.clip_rect().contains(h));
        let h = if b.value > 0.0 { (plot.height() * b.value / max).max(2.0) } else { 0.0 };
        let bar = Rect::from_min_max(pos2(cx - bar_w / 2.0, plot.bottom() - h), pos2(cx + bar_w / 2.0, plot.bottom()));
        let fill = if hot { ACCENT().lerp_to_gamma(Color32::WHITE, 0.35) } else { ACCENT() };
        ui.painter().rect_filled(bar, CornerRadius { nw: 4, ne: 4, sw: 0, se: 0 }, fill);
        if peak == Some(i) {
            // Kept inside the chart at both ends.
            let g = ui.painter().layout_no_wrap(fmt(b.value), theme::bold(small.size), TEXT());
            let x = (cx - g.size().x / 2.0).clamp(plot.left(), (plot.right() - g.size().x).max(plot.left()));
            // Hides the grid line behind it.
            let at = Rect::from_min_size(pos2(x, bar.top() - g.size().y - 3.0), g.size());
            ui.painter().rect_filled(at.expand2(vec2(3.0, 0.0)), 0.0, CARD());
            ui.painter().galley(at.min, g, TEXT());
        }
        if i % every == (bars.len() - 1) % every {
            ui.painter().text(pos2(cx, plot.bottom() + 8.0), Align2::CENTER_TOP, &b.label, small.clone(), TEXT_DIM());
        }
        ui.interact(col, ui.scope_id().with(("stats_bar", id, i)), Sense::hover()).on_hover_text(&b.tip);
    }
}

pub(crate) fn ranking(ui: &mut Ui, rows: &[Row], none: &str, open: &mut Option<i64>) {
    if rows.is_empty() {
        return empty(ui, none);
    }
    hbars(ui, rows, rows.iter().map(|r| r.value).fold(0.0, f32::max), open);
}

/// Ranked horizontal bars: label, bar, value. The values share a column as wide as the widest one.
pub(crate) fn hbars(ui: &mut Ui, rows: &[Row], max: f32, open: &mut Option<i64>) {
    let b = theme::body();
    let values: Vec<_> = rows.iter().map(|r| ui.painter().layout_no_wrap(r.text.clone(), FontId::proportional(b), TEXT())).collect();
    let value_w = values.iter().map(|g| g.size().x).fold(0.0, f32::max);
    for (row, value) in rows.iter().zip(values) {
        let sense = if row.game.is_some() { Sense::click() } else { Sense::hover() };
        let (rect, mut resp) = ui.allocate_exact_size(vec2(ui.available_width(), b + 16.0), sense);
        if !ui.is_rect_visible(rect) {
            continue;
        }
        if resp.hovered() && row.game.is_some() {
            ui.painter().rect_filled(rect.expand2(vec2(6.0, 0.0)), 5.0, CARD().lerp_to_gamma(CARD_HI(), 0.5));
            resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        }
        let label_w = ((rect.width() - value_w) * 0.5).min(240.0);
        let label = fit(ui, &row.label, FontId::proportional(b), TEXT(), label_w - 12.0);
        let cy = rect.center().y;
        let p = ui.painter();
        p.galley(pos2(rect.left(), cy - label.size().y / 2.0), label, TEXT());
        let track = Rect::from_min_max(pos2(rect.left() + label_w, cy - 4.0), pos2(rect.right() - value_w - 14.0, cy + 4.0));
        if track.width() > 8.0 {
            p.rect_filled(track, 4.0, theme::well());
            let w = (track.width() * row.value / max.max(1.0)).clamp(4.0, track.width());
            p.rect_filled(Rect::from_min_size(track.min, vec2(w, track.height())), 4.0, ACCENT());
        }
        p.galley(pos2(rect.right() - value.size().x, cy - value.size().y / 2.0), value, TEXT());
        if resp.on_hover_text(format!("{}\n{}", row.label, row.text)).clicked() {
            *open = row.game;
        }
    }
}

fn step_color(step: usize) -> Color32 {
    // Darker than the card, so an empty cell doesn't look like a low one.
    if step == 0 { theme::well() } else { CARD_HI().lerp_to_gamma(ACCENT(), STEPS[step - 1]) }
}

/// Splits the non-zero values into four equal groups, so one huge day doesn't hide the rest.
fn cuts(values: impl Iterator<Item = f32>) -> [f32; 3] {
    let mut v: Vec<f32> = values.filter(|v| *v > 0.0).collect();
    v.sort_by(f32::total_cmp);
    [1, 2, 3].map(|q| v.get((v.len() * q / 4).min(v.len().saturating_sub(1))).copied().unwrap_or(0.0))
}

fn step_of(v: f32, cuts: &[f32; 3]) -> usize {
    if v <= 0.0 { 0 } else { 1 + cuts.iter().filter(|c| v > **c).count() }
}

fn legend(ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let text = |t| RichText::new(t).size(theme::body() - 1.5).color(TEXT_DIM());
        ui.label(text("Less"));
        for s in 0..=STEPS.len() {
            let (r, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
            ui.painter().rect_filled(r, 3.0, step_color(s));
        }
        ui.label(text("More"));
    });
}

/// Playtime by weekday (rows) and hour (columns).
pub(crate) fn week(ui: &mut Ui, data: &[[f32; 24]; 7]) {
    let small = FontId::proportional(theme::body() - 1.5);
    let (left, top, row_h) = (40.0, small.size + 8.0, 28.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), top + row_h * 7.0), Sense::hover());
    let w = (rect.width() - left) / 24.0;
    let cuts = cuts(data.iter().flatten().copied());
    let cell = |d: usize, h: usize| Rect::from_min_size(pos2(rect.left() + left + w * h as f32, rect.top() + top + row_h * d as f32), vec2(w, row_h)).shrink(1.0);
    for h in (0..24).step_by(6) {
        ui.painter().text(pos2(cell(0, h).left(), rect.top()), Align2::LEFT_TOP, format!("{h:02}:00"), small.clone(), TEXT_DIM());
    }
    let mut tip = None;
    for (d, hours_of) in data.iter().enumerate() {
        ui.painter().text(pos2(rect.left(), cell(d, 0).center().y), Align2::LEFT_CENTER, WEEKDAYS[d], small.clone(), TEXT_DIM());
        for (h, v) in hours_of.iter().enumerate() {
            let r = cell(d, h);
            ui.painter().rect_filled(r, 3.0, step_color(step_of(*v, &cuts)));
            if resp.hover_pos().is_some_and(|p| r.expand(1.0).contains(p)) {
                ui.painter().rect_stroke(r, 3.0, Stroke::new(1.0, TEXT()), egui::StrokeKind::Inside);
                tip = Some(format!("{} {h:02}:00–{:02}:00\n{}", WEEKDAYS[d], h + 1, hours(*v)));
            }
        }
    }
    if let Some(t) = tip {
        resp.on_hover_text_at_pointer(t);
    }
    legend(ui);
}

/// One cell per day, one column per week; `days` starts on a Monday and ends today.
fn calendar(ui: &mut Ui, days: &[Bar], today: i64) {
    let small = FontId::proportional(theme::body() - 1.5);
    let (left, top) = (40.0, small.size + 8.0);
    let step = ((ui.available_width() - left) / days.len().div_ceil(7).max(1) as f32).min(22.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), top + step * 7.0), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let cuts = cuts(days.iter().map(|d| d.value));
    let first = today + 1 - days.len() as i64;
    for d in [0, 2, 4] {
        let y = rect.top() + top + step * (d as f32 + 0.5);
        ui.painter().text(pos2(rect.left(), y), Align2::LEFT_CENTER, WEEKDAYS[d], small.clone(), TEXT_DIM());
    }
    let mut tip = None;
    for (i, day) in days.iter().enumerate() {
        let (col, row) = (i / 7, i % 7);
        let r = Rect::from_min_size(pos2(rect.left() + left + step * col as f32, rect.top() + top + step * row as f32), vec2(step, step)).shrink(1.0);
        // Months are named above the week they start in, unless it would be cut off.
        let (_, m, d) = ymd(first + i as i64);
        if d == 1 && r.left() + 26.0 < rect.right() {
            ui.painter().text(pos2(r.left(), rect.top()), Align2::LEFT_TOP, MONTHS[m - 1], small.clone(), TEXT_DIM());
        }
        ui.painter().rect_filled(r, 3.0, step_color(step_of(day.value, &cuts)));
        if resp.hover_pos().is_some_and(|p| r.expand(1.0).contains(p)) {
            ui.painter().rect_stroke(r, 3.0, Stroke::new(1.0, TEXT()), egui::StrokeKind::Inside);
            tip = Some(&day.tip);
        }
    }
    if let Some(t) = tip {
        resp.on_hover_text_at_pointer(t);
    }
    legend(ui);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(id: i64, name: &str, min: i64) -> Game {
        Game { id, playtime_min: min, ..Game::new_custom(name.into(), None) }
    }

    #[test]
    fn calendar_helpers() {
        assert_eq!(ymd(0), (1970, 1, 1));
        assert_eq!(ymd(20_418), (2025, 11, 26));
        assert_eq!(WEEKDAYS[weekday(0)], "Thu");
        assert_eq!(month_of(20_418), 2025 * 12 + 10);
        assert_eq!(day_of(DAY - 1 + 3600), 1, "local time moves late evening into the next day");
        assert_eq!(streaks(&HashSet::from([1, 2, 3, 8, 9]), 10), (2, 3));
        assert_eq!(streaks(&HashSet::new(), 10), (0, 0));
    }

    #[test]
    fn texts_and_axes() {
        assert_eq!([0.0, 45.0, 120.0, 125.0, 438_000.0].map(hours), ["0h", "45m", "2h", "2h 05m", "7,300h"]);
        assert_eq!([7, 999, 1000, 1_234_567].map(num), ["7", "999", "1,000", "1,234,567"]);
        assert_eq!((size(1_610_612_736), size(2_199_023_255_552)), ("1.5 GB".into(), "2.00 TB".into()));
        assert_eq!((axis(166.0, true), axis(0.0, true), axis(255.0, false), axis(3.0, false)), ((60.0, 3), (1.0, 1), (100.0, 3), (1.0, 3)));
        let c = cuts([0.0, 1.0, 2.0, 3.0, 518.0].into_iter());
        assert_eq!([0.0, 1.0, 518.0].map(|v| step_of(v, &c)), [0, 1, 3]);
        assert_eq!(step_of(5.0, &cuts([5.0].into_iter())), 1);
    }

    #[test]
    fn buckets_last_30_days_with_top_games() {
        let bars = buckets(&[(1, 100, 30.0), (2, 100, 60.0), (1, 95, 15.0), (1, 10, 999.0)], Span::Days, 100, &Names::new(), hours);
        assert_eq!(bars.len(), 30);
        assert_eq!(bars[29].value, 90.0);
        assert_eq!(bars[24].value, 15.0);
        assert_eq!(bars.iter().map(|b| b.value).sum::<f32>(), 105.0, "older days fall outside");
    }

    #[test]
    fn release_years() {
        let year = gamut_core::sync::release_year;
        for d in ["2018", "2018-11", "2018-11-16", "16 Nov, 2018", "Nov 16, 2018", "Q4 2018"] {
            assert_eq!(year(d), Some(2018), "{d}");
        }
        assert_eq!(year("Coming soon"), None);
    }

    #[test]
    fn sums_up_games() {
        let mut a = game(1, "A", 600);
        (a.genres, a.series) = (Some("RPG, Role-playing (RPG), Action".into()), Some("S".into()));
        a.release_date = Some("16 Nov, 2018".into());
        let mut b = game(2, "B", 30);
        (b.genres, b.source, b.release_date) = (Some("Role-playing (RPG)".into()), Source::Steam, Some("1960".into()));
        (b.installed, b.install_size) = (true, Some(1_073_741_824));
        let hidden = Game { hidden: true, ..game(3, "Hidden", 9999) };
        // Monday 5 January 1970, 23:30, for an hour.
        let start = 4 * DAY + 23 * 3600 + 1800;
        let st = Stats::build(&[a, b, hidden], vec![(1, start, 60, 0), (3, start, 600, 0)], vec![(1, start), (3, start)], Some(start), (20_418, &|t| t), 0.0);
        let t = &st.totals;
        let rows = |r: &[Row]| r.iter().map(|r| (r.label.clone(), r.value)).collect::<Vec<_>>();
        assert_eq!(rows(&t.genres), [("RPG".to_string(), 630.0), ("Action".into(), 600.0)]);
        assert_eq!(rows(&t.platforms), [("Not set".to_string(), 600.0), ("PC (Windows)".into(), 30.0)]);
        assert_eq!(t.lengths.iter().map(|b| b.value).collect::<Vec<_>>(), [1.0, 0.0, 1.0, 0.0, 0.0, 0.0]);
        assert_eq!((t.released.len(), t.released[0].value, t.released[0].tip.contains("earlier")), (40, 1.0, true));
        assert_eq!((t.biggest.len(), t.biggest[0].text.as_str()), (1, "1.0 GB"));
        assert_eq!(st.unlocks.len(), 1);
        let names = Names::new();
        let all = activity(&names, &st.sessions, &st.unlocks, Span::Years, 5);
        assert_eq!((all.week[0][23], all.week[1][0]), (30.0, 30.0), "split at midnight");
    }

    #[test]
    fn draws_every_view() {
        let ctx = egui::Context::default();
        let dir = std::env::temp_dir().join(format!("gamut-stats-{}", std::process::id()));
        let mut thumbs = ThumbCache::new(&ctx, gamut_core::Paths::at(dir.clone()).unwrap(), 0);
        let games: Vec<Game> = (1..30).map(|i| game(i, "A game with quite a long name, so it has to be cut off", i * i * 40)).collect();
        let sessions = (1..30).map(|i| (i, (20_418 - i) * DAY, i * 30, i % 5)).collect();
        let full = Stats::build(&games, sessions, vec![(1, 20_000 * DAY), (2, 20_410 * DAY)], Some(20_000 * DAY), (20_418, &|t| t + 3600), 0.0);
        let empty = Stats::build(&[], vec![], vec![], None, (20_418, &|t| t), 0.0);
        std::fs::create_dir_all(&dir).unwrap();
        let lib = Library::open(&dir.join("t.db")).unwrap();
        let paths = gamut_core::Paths::at(dir.clone()).unwrap();
        let src = Sources { lib: &lib, shots: &[], paths: &paths };
        for (mut st, games) in [(full, &games[..]), (empty, &[])] {
            for (view, span) in [(View::Overview, Span::Days), (View::Activity, Span::Days), (View::Activity, Span::Months), (View::Activity, Span::Years), (View::Games, Span::Days), (View::Replay, Span::Days)] {
                st.view = view;
                st.set_span(span, if span == Span::Months { Device::Deck } else { Device::All }, games);
                for w in [300.0, 800.0, 1200.0, 1900.0] {
                    let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(w, 4000.0))), ..Default::default() };
                    ctx.run_ui(input, |ui| _ = show(ui, &mut st, games, &mut thumbs, &src)).textures_delta.clear();
                }
            }
        }
        drop(lib);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn best_rated_leaves_out_played_copies() {
        let rated = |id, name: &str, min, critic, community: Option<i64>| Game { critic_score: Some(critic), community_score: community, ..game(id, name, min) };
        let mut beaten = rated(6, "Beaten", 0, 99, Some(99));
        beaten.completion = Some("Beaten".into());
        let mut waiting = rated(7, "Waiting", 0, 70, Some(80));
        waiting.completion = Some("Not Played".into());
        let games = [
            rated(1, "Persona 5 Royal", 8000, 95, Some(95)),
            rated(2, "Persona 5 Royal", 0, 95, Some(95)),
            rated(3, "One score", 0, 100, None),
            rated(4, "Great", 0, 90, Some(91)),
            rated(5, "Great", 0, 90, Some(91)),
            beaten,
            waiting,
        ];
        let got: Vec<_> = best_unplayed(&games.iter().collect::<Vec<_>>()).iter().map(|(g, s)| (g.id, *s)).collect();
        assert_eq!(got, [(4, 91), (7, 75)]);
    }
}
