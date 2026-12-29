//! Birleştirmelerin farkı (`diff --cc`): sonuç, bütün ebeveynlerle aynı anda
//! karşılaştırılır. Yalnızca bir yandan gelen parçalar gösterilmez.

use super::diff::{Files, Side, Style, heading, is_binary, line_changes, load, split};
use super::object::Res;
use super::repo::Repo;
use super::ui::{Out, quote};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Sonucun bir satırı ve ondan hemen önce silinmiş olanlar
#[derive(Default, Clone)]
struct Line<'a> {
    /// Satır hangi ebeveynlerde yok
    new: u32,
    /// (hangi ebeveynlerden silindiği, metni)
    lost: Vec<(u32, &'a [u8])>,
    /// Her ebeveyndeki satır numarası
    at: Vec<usize>,
    shown: bool,
    /// Önündeki silinmişler gösterilmez (parçanın kenarı)
    quiet: bool,
}

/// Bir ebeveynden silinenleri ötekilerinkiyle birleştirir; ortaklar bir kez
/// yazılır.
fn weave<'a>(old: &mut Vec<(u32, &'a [u8])>, new: &[&'a [u8]], bit: u32) {
    let (n, m) = (old.len(), new.len());
    if n == 0 || n * m > 4_000_000 {
        old.extend(new.iter().map(|l| (bit, *l)));
        return;
    }
    let mut t = alloc::vec![0u32; (n + 1) * (m + 1)];
    let at = |i: usize, j: usize| i * (m + 1) + j;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            t[at(i, j)] = if old[i].1 == new[j] { t[at(i + 1, j + 1)] + 1 } else { t[at(i + 1, j)].max(t[at(i, j + 1)]) };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::with_capacity(n + m);
    while i < n || j < m {
        if i < n && j < m && old[i].1 == new[j] {
            out.push((old[i].0 | bit, new[j]));
            (i, j) = (i + 1, j + 1);
        } else if j == m || i < n && t[at(i + 1, j)] >= t[at(i, j + 1)] {
            out.push(old[i]);
            i += 1;
        } else {
            out.push((bit, new[j]));
            j += 1;
        }
    }
    *old = out;
}

/// Parçanın son satırı yalnızca silinenler yüzünden içerideyse ondan önce biter.
fn tail(l: &[Line], begin: usize, i: usize) -> usize {
    if begin < i && l[i - 1].new == 0 { i - 1 } else { i }
}

/// Gösterilecek satırları seçer; hiç yoksa `false`.
fn choose(l: &mut [Line], ctx: usize, all: u32) -> bool {
    let end = l.len();
    let next = |l: &[Line], from: usize, want: bool| (from..end).find(|&i| l[i].shown == want).unwrap_or(end);
    l.iter_mut().for_each(|x| x.shown = x.new != 0 || !x.lost.is_empty());
    // Her satırı aynı ebeveynlerden farklı olan parça, bir yanın olduğu gibi
    // alınmış halidir: ilginç değil
    let mut i = next(l, 0, true);
    while i < end {
        let mut j = i + 1;
        while j < end {
            if !l[j].shown {
                let far = (tail(l, i, j) + ctx).min(end);
                match (j..far).rev().find(|&k| l[k].shown) {
                    Some(k) => j = k,
                    None => break,
                }
            }
            j += 1;
        }
        let mut kinds = l[i..j].iter().flat_map(|x| core::iter::once(x.new).chain(x.lost.iter().map(|x| x.0))).filter(|k| *k != 0);
        let first = kinds.next().unwrap_or(all);
        if first != all && kinds.all(|k| k == first) {
            l[i..j].iter_mut().for_each(|x| x.shown = false);
        }
        i = next(l, j, true);
    }
    // Çevresindeki satırlar
    let mut i = next(l, 0, true);
    if i == end {
        return false;
    }
    while i < end {
        for x in &mut l[i.saturating_sub(ctx)..i] {
            x.quiet |= !x.shown;
            x.shown = true;
        }
        loop {
            let stop = next(l, i, false);
            if stop == end {
                return true;
            }
            let more = next(l, stop, true);
            let j = tail(l, i, stop);
            if more < j + ctx {
                l[j..more].iter_mut().for_each(|x| x.shown = true);
                i = more;
                continue;
            }
            l[j..(j + ctx).min(end)].iter_mut().for_each(|x| x.shown = true);
            i = more;
            break;
        }
    }
    true
}

/// `path`in ebeveynlerdeki hallerini sonuçla karşılaştırır.
pub fn patch(repo: &Repo, out: &mut Out, path: &str, parents: &[Option<Side>], result: &Option<Side>, s: &Style) -> Res<()> {
    let body = |x: &Option<Side>| x.as_ref().map(|x| load(repo, x)).transpose().map(Option::unwrap_or_default);
    let now = body(result)?;
    let old: Vec<_> = parents.iter().map(body).collect::<Res<_>>()?;
    let all = (1u32 << parents.len()) - 1;
    let binary = is_binary(&now) || old.iter().any(|o| is_binary(o));
    let lines = split(&now);
    // Sonda silinenler için bir satır fazla
    let mut l: Vec<Line> = alloc::vec![Line::default(); lines.len() + 1];
    if !binary {
        for (n, o) in old.iter().enumerate() {
            let bit = 1 << n;
            let a = split(o);
            for c in line_changes(&a, &lines) {
                weave(&mut l[c.b0].lost, &a[c.a0..c.a1], bit);
                l[c.b0..c.b1].iter_mut().for_each(|x| x.new |= bit);
            }
            let mut at = 0;
            for x in &mut l {
                x.at.push(at);
                at += x.lost.iter().filter(|x| x.0 & bit != 0).count() + (x.new & bit == 0) as usize;
            }
        }
    }
    let modes: Vec<u32> = parents.iter().map(|p| p.as_ref().map_or(0, |p| p.mode)).collect();
    let mode = result.as_ref().map_or(0, |r| r.mode);
    let changed = modes.iter().any(|m| *m != mode);
    if !binary && !choose(&mut l, s.context, all) && !changed {
        return Ok(());
    }
    let short = |x: &Option<Side>| match x {
        Some(x) if s.full_index => x.id.to_string(),
        Some(x) if !x.id.is_zero() => repo.short(&x.id),
        _ => "0000000".into(),
    };
    let join = |v: Vec<String>| v.join(",");
    let mut head = alloc::vec![format!("diff --cc {}", quote(path)), format!("index {}..{}", join(parents.iter().map(short).collect()), short(result)),];
    if changed {
        let m = join(modes.iter().map(|m| format!("{m:06o}")).collect());
        head.push(match (result, modes.iter().all(|m| *m == 0)) {
            (None, _) => format!("deleted file mode {m}"),
            (_, true) => format!("new file mode {mode:06o}"),
            _ => format!("mode {m}..{mode:06o}"),
        });
    }
    if binary {
        head.iter().for_each(|h| out.paint_line("1", h));
        out.line("Binary files differ");
        return Ok(());
    }
    if l.iter().any(|x| x.shown) {
        head.push(if modes.iter().all(|m| *m == 0) { "--- /dev/null".into() } else { format!("--- {}", quote(&format!("a/{path}"))) });
        head.push(if result.is_none() { "+++ /dev/null".into() } else { format!("+++ {}", quote(&format!("b/{path}"))) });
    }
    head.iter().for_each(|h| out.paint_line("1", h));
    let marks = |bits: u32, c: char| -> String { (0..parents.len()).map(|i| if bits >> i & 1 == 1 { c } else { ' ' }).collect() };
    let mut i = 0;
    while let Some(from) = (i..l.len()).find(|&k| l[k].shown) {
        let to = (from..l.len()).find(|&k| !l[k].shown).unwrap_or(l.len());
        let at = "@".repeat(parents.len() + 1);
        let mut h = at.clone();
        for n in 0..parents.len() {
            let bit = 1u32 << n;
            let len: usize = l[from..to]
                .iter()
                .enumerate()
                .map(|(k, x)| if x.quiet { 0 } else { x.lost.iter().filter(|x| x.0 & bit != 0).count() } + (from + k < lines.len() && x.new & bit == 0) as usize)
                .sum();
            h += &format!(" -{},{len}", l[from].at[n] + 1);
        }
        out.paint("36", &format!("{h} +{},{} {at}", from + 1, to.min(lines.len()) - from));
        out.line(&heading(&lines, from));
        for (k, x) in l[from..to].iter().enumerate() {
            for (bits, t) in x.lost.iter().filter(|_| !x.quiet) {
                out.content("31", &marks(*bits, '-'), t);
            }
            if let Some(t) = lines.get(from + k) {
                out.content(if x.new == 0 { "" } else { "32" }, &marks(x.new, '+'), t);
            }
        }
        i = to;
    }
    Ok(())
}

/// Sonucu bütün ebeveynlerinkinden farklı olan yollar
pub fn paths(parents: &[Files], result: &Files) -> Vec<String> {
    let mut l: Vec<String> = parents.iter().flat_map(|p| p.keys()).chain(result.keys()).filter(|f| parents.iter().all(|p| p.get(*f) != result.get(*f))).cloned().collect();
    l.sort();
    l.dedup();
    l
}
