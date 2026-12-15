pub fn playtime(min: i64) -> String {
    match min {
        0 => "Never played".into(),
        m if m < 60 => format!("{m}m"),
        m => format!("{}h {}m", m / 60, m % 60),
    }
}

/// A game's playtime. Some stores say when it was played but not for how long, and short plays count as 0.
pub fn game_time(min: i64, last_played: i64) -> String {
    if min == 0 && last_played > 0 { "None recorded".into() } else { playtime(min) }
}

/// Unix seconds → the local "DD/MM/YYYY"; 0 (never) stays "Never".
pub fn local_date(unix: i64) -> String {
    if unix <= 0 {
        return date(unix);
    }
    date(gamut_core::local(unix))
}

/// Unix seconds → "DD/MM/YYYY" (UTC; use [`local_date`] for what's shown).
pub fn date(unix: i64) -> String {
    if unix <= 0 {
        return "Never".into();
    }
    // Howard Hinnant's civil-from-days
    let z = unix.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{d:02}/{m:02}/{y:04}")
}

/// Release dates from Steam ("9 Jun, 2009", "Jun 9, 2009") or Playnite ("2009-06-09") → "DD/MM/YYYY".
/// Partial dates (just a year, "Q3 2024", "Coming soon") are shown as they are.
pub fn release(s: &str) -> String {
    const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let month = |t: &str| MONTHS.iter().position(|m| t.to_ascii_lowercase().starts_with(m)).map(|i| i + 1);
    let num = |t: &str| t.trim_matches(|c: char| !c.is_ascii_digit()).parse::<u32>().ok();
    let parts: Vec<&str> = s.split(|c: char| c == '-' || c == ' ' || c == ',' || c == '.').filter(|p| !p.is_empty()).collect();
    let dmy = match parts.as_slice() {
        [y, m, d] if y.len() == 4 => num(y).zip(num(m)).zip(num(d)).map(|((y, m), d)| (d, m, y)),
        [d, m, y] if month(m).is_some() => num(d).zip(num(y)).map(|(d, y)| (d, month(m).unwrap() as u32, y)),
        [m, d, y] if month(m).is_some() => num(d).zip(num(y)).map(|(d, y)| (d, month(m).unwrap() as u32, y)),
        _ => None,
    };
    match dmy {
        Some((d, m, y)) if (1..=31).contains(&d) && (1..=12).contains(&m) => format!("{d:02}/{m:02}/{y:04}"),
        _ => s.to_string(),
    }
}

/// Typed release date back to storage form: "DD/MM/YYYY" -> "YYYY-MM-DD"; anything else is kept.
pub fn release_input(s: &str) -> String {
    let p: Vec<&str> = s.trim().split('/').collect();
    match p.as_slice() {
        [d, m, y] if y.len() == 4 => match (d.parse::<u32>(), m.parse::<u32>(), y.parse::<u32>()) {
            (Ok(d), Ok(m), Ok(y)) if (1..=31).contains(&d) && (1..=12).contains(&m) => format!("{y:04}-{m:02}-{d:02}"),
            _ => s.trim().to_string(),
        },
        _ => s.trim().to_string(),
    }
}

pub fn opt(s: &str) -> Option<String> {
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// Part of a natural sort key: digit runs compare as numbers, so "#56" sorts before "#556".
#[derive(PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum NatPart {
    Num(u128),
    Text(String),
}

/// Case-insensitive natural sort key for a name.
pub fn nat_key(s: &str) -> Vec<NatPart> {
    let mut out = Vec::new();
    let mut chars = s.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_ascii_digit() {
            let mut n: u128 = 0;
            while let Some(d) = chars.peek().and_then(|c| c.to_digit(10)) {
                n = n.saturating_mul(10).saturating_add(d as u128);
                chars.next();
            }
            out.push(NatPart::Num(n));
        } else {
            let mut t = String::new();
            while let Some(&c) = chars.peek().filter(|c| !c.is_ascii_digit()) {
                t.extend(c.to_lowercase());
                chars.next();
            }
            out.push(NatPart::Text(t));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn natural_order() {
        let mut v = vec!["Game #556", "game #56", "Game #9", "Game", "Game 2: Rise", "Game 10"];
        v.sort_by_key(|s| super::nat_key(s));
        assert_eq!(v, ["Game", "Game 2: Rise", "Game 10", "Game #9", "game #56", "Game #556"]);
    }

    #[test]
    fn release_round_trip() {
        assert_eq!(super::release_input("27/09/2022"), "2022-09-27");
        assert_eq!(super::release(&super::release_input("05/10/2016")), "05/10/2016");
        assert_eq!(super::release_input("2016"), "2016");
    }

    #[test]
    fn played_without_minutes_is_not_never_played() {
        let got = [(0, 0), (0, 5), (90, 0), (90, 5)].map(|(m, t)| super::game_time(m, t));
        assert_eq!(got, ["Never played", "None recorded", "1h 30m", "1h 30m"]);
    }

    #[test]
    fn dates() {
        assert_eq!(super::date(0), "Never");
        // Local time adds the UTC offset: "never" must not become a 1970 date first.
        assert_eq!(super::local_date(0), "Never");
        assert_eq!(super::date(1_700_000_000), "14/11/2023");
        assert_eq!(super::release("2009-6-9"), "09/06/2009");
        assert_eq!(super::release("9 Jun, 2009"), "09/06/2009");
        assert_eq!(super::release("Jun 9, 2009"), "09/06/2009");
        assert_eq!(super::release("2009"), "2009");
        assert_eq!(super::release("Coming soon"), "Coming soon");
    }
}

/// Lower case without accents, ™/® or punctuation, words split by single spaces: "Pokémon™: Let's Go" → "pokemon let s go".
pub fn fold_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars().flat_map(char::to_lowercase) {
        let c = match c {
            'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'č' => 'c',
            'è'..='ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
            'ì'..='ï' | 'ī' | 'į' | 'ı' => 'i',
            'ñ' | 'ń' | 'ň' => 'n',
            'ò'..='ö' | 'ø' | 'ō' | 'ő' => 'o',
            'ù'..='ü' | 'ū' | 'ů' | 'ű' => 'u',
            'ý' | 'ÿ' => 'y',
            'ś' | 'š' | 'ș' | 'ş' => 's',
            'ț' | 'ţ' | 'ť' => 't',
            'ź' | 'ż' | 'ž' => 'z',
            'ł' => 'l',
            'ß' => {
                out.push_str("ss");
                continue;
            }
            'æ' => {
                out.push_str("ae");
                continue;
            }
            c if c.is_alphanumeric() => c,
            _ => ' ',
        };
        if c != ' ' || (!out.ends_with(' ') && !out.is_empty()) {
            out.push(c);
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// A search: every word somewhere in the name, in any order ("batman lego"), or the whole query
/// with spaces ignored ("spiderman" finds "Spider-Man").
pub struct Query {
    words: Vec<String>,
    joined: String,
}

impl Query {
    pub fn new(q: &str) -> Self {
        let f = fold_text(q);
        Query { joined: f.replace(' ', ""), words: f.split(' ').filter(|w| !w.is_empty()).map(str::to_string).collect() }
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    pub fn matches(&self, name: &str) -> bool {
        if self.is_empty() {
            return true;
        }
        let n = fold_text(name);
        self.words.iter().all(|w| n.contains(w.as_str())) || n.replace(' ', "").contains(&self.joined)
    }
}

#[cfg(test)]
mod search_tests {
    use super::*;

    #[test]
    fn search_ignores_symbols_accents_and_order() {
        assert_eq!(fold_text("  Pokémon™: Let's Go!  "), "pokemon let s go");
        let hit = |q: &str, n: &str| Query::new(q).matches(n);
        assert!(hit("lego batman", "LEGO® Batman™: The Videogame"));
        assert!(hit("batman lego", "LEGO® Batman™: The Videogame"));
        assert!(hit("pokemon", "Pokémon Violet"));
        assert!(hit("POKÉMON", "Pokemon Violet"));
        assert!(hit("spiderman", "Marvel's Spider-Man 2"));
        assert!(hit("spider-man", "Marvel's Spiderman 2"));
        assert!(hit("marvels", "Marvel's Spider-Man 2"));
        assert!(hit("", "Anything"));
        assert!(hit("™", "Anything"));
        assert!(!hit("lego superman", "LEGO® Batman™"));
        assert!(!hit("zelda", "Pokémon Violet"));
        assert!(hit("strasse", "Straße Racer"));
    }
}
