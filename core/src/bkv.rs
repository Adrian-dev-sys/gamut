//! Steam's binary KeyValues files in `appcache`: appinfo.vdf (apps), packageinfo.vdf (packages) and stats.
use anyhow::{bail, Context, Result};
use std::path::Path;

pub enum Val<'a> {
    Str(&'a [u8]),
    Int(i32),
    Float(f32),
}

impl Val<'_> {
    pub fn text(&self) -> Option<String> {
        match self {
            Val::Str(s) => Some(String::from_utf8_lossy(s).into_owned()),
            Val::Int(_) | Val::Float(_) => None,
        }
    }

    pub fn id(&self) -> Option<u32> {
        match self {
            Val::Str(s) => std::str::from_utf8(s).ok()?.trim().parse().ok(),
            Val::Int(i) => u32::try_from(*i).ok(),
            Val::Float(_) => None,
        }
    }

    pub fn num(&self) -> Option<f32> {
        match self {
            Val::Str(s) => std::str::from_utf8(s).ok()?.trim().parse().ok(),
            Val::Int(i) => Some(*i as f32),
            Val::Float(f) => Some(*f),
        }
    }
}

/// One app's or package's data, read while walking it.
pub struct Kv<'a> {
    b: &'a [u8],
    o: usize,
    strings: Option<&'a [&'a [u8]]>,
}

impl<'a> Kv<'a> {
    /// A whole file that is one KeyValues tree (the stats files).
    pub fn plain(b: &'a [u8]) -> Self {
        Kv { b, o: 0, strings: None }
    }

    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.o..self.o.checked_add(n)?)?;
        self.o += n;
        Some(s)
    }

    fn int(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn cstr(&mut self) -> Option<&'a [u8]> {
        let n = self.b.get(self.o..)?.iter().position(|&c| c == 0)?;
        let s = self.take(n)?;
        self.o += 1;
        Some(s)
    }

    /// Calls `leaf` with the section names, the key and the value of each text and number. None = broken data.
    pub fn walk(&mut self, leaf: &mut dyn FnMut(&[&[u8]], &[u8], Val)) -> Option<()> {
        self.section(&mut Vec::new(), leaf)
    }

    fn section(&mut self, path: &mut Vec<&'a [u8]>, leaf: &mut dyn FnMut(&[&[u8]], &[u8], Val)) -> Option<()> {
        // Broken data mustn't recurse forever.
        if path.len() > 32 {
            return None;
        }
        loop {
            let t = self.take(1)?[0];
            if t == 8 {
                return Some(());
            }
            let k = match self.strings {
                Some(s) => *s.get(usize::try_from(self.int()?).ok()?)?,
                None => self.cstr()?,
            };
            match t {
                0 => {
                    path.push(k);
                    self.section(path, leaf)?;
                    path.pop();
                }
                1 => leaf(path, k, Val::Str(self.cstr()?)),
                2 => leaf(path, k, Val::Int(self.int()?)),
                3 => leaf(path, k, Val::Float(f32::from_le_bytes(self.take(4)?.try_into().ok()?))),
                7 => {
                    self.take(8)?;
                }
                _ => return None,
            }
        }
    }
}

fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o.checked_add(4)?)?.try_into().ok()?))
}

/// Calls `each` for every app in Steam's app info: appinfo.vdf (format 28/29), or since Dec 2026 its shards.
pub fn apps(steam: &Path, mut each: impl FnMut(u32, Kv)) -> Result<()> {
    let dir = steam.join(r"appcache\appinfo");
    if !dir.is_dir() {
        return read_apps(&std::fs::read(steam.join(r"appcache\appinfo.vdf"))?, each);
    }
    let mut files: Vec<_> = std::fs::read_dir(&dir)?.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "vdf")).collect();
    files.sort();
    for f in files {
        read_shard(&std::fs::read(&f)?, &mut each).with_context(|| format!("{}", f.display()))?;
    }
    Ok(())
}

/// One `appinfo\appinfo_XX.vdf`: header, 80-byte index entries, string table, then each app's hash + KeyValues.
fn read_shard(b: &[u8], each: &mut impl FnMut(u32, Kv)) -> Result<()> {
    match u32_at(b, 0).context("empty appinfo shard")? {
        0x0756442a => {}
        m => bail!("unknown appinfo shard format {m:#x}"),
    }
    let h = |i: usize| u32_at(b, i * 4).map(|v| v as usize).context("short header");
    let (n, index, count, strings) = (h(4)?, h(5)?, h(6)?, h(7)?);
    if index != n * 80 {
        bail!("unexpected appinfo index size");
    }
    let st = 0x2c + index;
    let table: Vec<&[u8]> = b.get(st..st + strings).context("bad string table")?.split(|&c| c == 0).take(count).collect();
    let data = st + strings;
    for i in 0..n {
        let e = 0x2c + i * 80;
        let (app, off) = (u32_at(b, e).context("short index")?, u32_at(b, e + 4).context("short index")? as usize);
        each(app, Kv { b, o: data + off + 20, strings: Some(&table) });
    }
    Ok(())
}

fn read_apps(b: &[u8], mut each: impl FnMut(u32, Kv)) -> Result<()> {
    let strings: Option<Vec<&[u8]>> = match u32_at(b, 0).context("empty appinfo")? {
        0x07564429 => {
            let off = usize::try_from(i64::from_le_bytes(b.get(8..16).context("short")?.try_into()?))?;
            let n = u32_at(b, off).context("bad string table")? as usize;
            Some(b.get(off + 4..).context("bad string table")?.split(|&c| c == 0).take(n).collect())
        }
        0x07564428 => None,
        m => bail!("unknown appinfo format {m:#x}"),
    };
    let mut o = if strings.is_some() { 16 } else { 8 };
    while let Some(app) = u32_at(b, o).filter(|&a| a != 0) {
        let size = u32_at(b, o + 4).context("short")? as usize;
        // State, time, token, hash, change number, second hash.
        let kv = o + 8 + 4 + 4 + 8 + 20 + 4 + 20;
        each(app, Kv { b, o: kv, strings: strings.as_deref() });
        o += 8 + size;
    }
    Ok(())
}

/// Apps of the packages (licenses) Steam keeps on this PC, without free weekends. Not split by account.
pub fn licensed(steam: &Path) -> Result<std::collections::HashSet<u32>> {
    read_packages(&std::fs::read(steam.join(r"appcache\packageinfo.vdf"))?)
}

fn read_packages(b: &[u8]) -> Result<std::collections::HashSet<u32>> {
    match u32_at(b, 0).context("empty packageinfo")? {
        0x06565528 => {}
        m => bail!("unknown packageinfo format {m:#x}"),
    }
    let mut out = std::collections::HashSet::new();
    let mut o = 8;
    loop {
        if u32_at(b, o).context("packageinfo ends early")? == u32::MAX {
            return Ok(out);
        }
        // Id, hash, change number, token.
        let mut kv = Kv { b, o: o + 4 + 20 + 4 + 8, strings: None };
        let (mut apps, mut weekend) = (Vec::new(), false);
        kv.walk(&mut |path, k, v| {
            if path.last() == Some(&&b"appids"[..]) {
                apps.extend(v.id());
            }
            weekend |= k == b"freeweekend" && v.id().is_some_and(|n| n != 0);
        })
        .context("broken packageinfo")?;
        if !weekend {
            out.extend(apps);
        }
        o = kv.o;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn section(name: &str, body: &[u8]) -> Vec<u8> {
        [&[0], name.as_bytes(), &[0], body, &[8]].concat()
    }
    fn text(k: &str, v: &str) -> Vec<u8> {
        [&[1], k.as_bytes(), &[0], v.as_bytes(), &[0]].concat()
    }
    fn int(k: &str, v: i32) -> Vec<u8> {
        [&[2], k.as_bytes(), &[0], &v.to_le_bytes()[..]].concat()
    }

    #[test]
    fn reads_packages() {
        let mut b = [0x06565528u32.to_le_bytes(), 1u32.to_le_bytes()].concat();
        for (id, body) in [
            (5u32, section("appids", &[int("0", 10), int("1", 11)].concat())),
            (6, [section("appids", &int("0", 12)), section("extended", &text("freeweekend", "1"))].concat()),
            (7, [section("appids", &int("0", 13)), section("extended", &text("freeweekend", "0"))].concat()),
        ] {
            b.extend([&id.to_le_bytes()[..], &[0; 32]].concat());
            b.extend([section(&id.to_string(), &body), vec![8]].concat());
        }
        // Cut off: an error, not a partial list.
        assert!(read_packages(&b).is_err());
        b.extend(u32::MAX.to_le_bytes());
        assert_eq!(read_packages(&b).unwrap(), [10, 11, 13].into());
        assert!(read_packages(&[1, 2, 3, 4]).is_err());
    }

    #[test]
    fn reads_apps() {
        let kv = [section("appinfo", &section("common", &[text("type", "DLC"), int("parent", 10)].concat())), vec![8]].concat();
        let mut b = [0x07564428u32.to_le_bytes(), 1u32.to_le_bytes()].concat();
        b.extend([&20u32.to_le_bytes()[..], &((60 + kv.len()) as u32).to_le_bytes(), &[0; 60], &kv].concat());
        b.extend(0u32.to_le_bytes());
        let mut got = Vec::new();
        read_apps(&b, |app, mut kv| {
            kv.walk(&mut |path, k, v| got.push((app, path.len(), String::from_utf8_lossy(k).into_owned(), v.text(), v.id()))).unwrap();
        })
        .unwrap();
        assert_eq!(got, [(20, 2, "type".into(), Some("DLC".into()), None), (20, 2, "parent".into(), None, Some(10))]);
    }

    #[test]
    fn reads_shards() {
        // Keys are string table indices: appinfo, common, openvrsupport.
        let table = b"appinfo\0common\0openvrsupport\0".to_vec();
        let kv = |v: i32| [&[0u8, 0, 0, 0, 0, 0, 1, 0, 0, 0, 2, 2, 0, 0, 0][..], &v.to_le_bytes(), &[8, 8, 8]].concat();
        let (a, c) = ([&[7u8; 20][..], &kv(1)].concat(), [&[9u8; 20][..], &kv(0)].concat());
        let mut b: Vec<u8> = [0x0756442au32, 1, 0, 256, 2, 160, 3, table.len() as u32, (a.len() + c.len()) as u32].iter().flat_map(|v| v.to_le_bytes()).collect();
        b.extend([0; 8]);
        for (app, off) in [(30u32, 0u32), (31, a.len() as u32)] {
            b.extend([&app.to_le_bytes()[..], &off.to_le_bytes(), &[0; 72]].concat());
        }
        b.extend([table, a, c].concat());
        let mut got = Vec::new();
        read_shard(&b, &mut |app, mut kv| {
            kv.walk(&mut |path, k, v| got.push((app, path.len(), String::from_utf8_lossy(k).into_owned(), v.id()))).unwrap();
        })
        .unwrap();
        assert_eq!(got, [(30, 2, "openvrsupport".into(), Some(1)), (31, 2, "openvrsupport".into(), Some(0))]);
        assert!(read_shard(&b[..40], &mut |_, _| {}).is_err());
    }
}
