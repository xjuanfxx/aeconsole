//! Lo que se puede buscar (efectos, presets, comandos) y la búsqueda difusa.

use crate::settings::Settings;

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Effect { match_name: String },
    Preset { path: String },
    Command { id: String },
}

#[derive(Clone, Debug)]
pub struct Item {
    pub key: String,
    pub kind: Kind,
    pub name: String,
    pub detail: String,
    /// texto en minúsculas sobre el que se busca
    lower: Vec<char>,
}

impl Item {
    pub fn new(kind: Kind, name: String, detail: String) -> Item {
        let key = match &kind {
            Kind::Effect { match_name } => format!("effect:{match_name}"),
            Kind::Preset { path } => format!("preset:{path}"),
            Kind::Command { id } => format!("cmd:{id}"),
        };
        let lower = lower_chars(&name);
        Item { key, kind, name, detail, lower }
    }
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub index: usize,
    pub score: i32,
    /// posiciones (en chars) del nombre que coinciden, para resaltarlas
    pub marks: Vec<usize>,
}

/// minúsculas carácter a carácter (misma longitud que el original, para que las marcas cuadren)
pub fn lower_chars(s: &str) -> Vec<char> {
    s.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect()
}

fn is_boundary(prev: Option<char>, c: char) -> bool {
    match prev {
        None => true,
        Some(p) => !p.is_alphanumeric() || (p.is_lowercase() && c.is_uppercase()) || (p.is_alphabetic() && c.is_numeric()),
    }
}

/// Coincidencia difusa al estilo fzf (simplificada): todos los caracteres de la consulta en orden;
/// premia inicio de palabra, rachas seguidas y el prefijo; penaliza huecos y nombres largos.
pub fn fuzzy(query: &[char], name: &str, lower: &[char]) -> Option<(i32, Vec<usize>)> {
    if query.is_empty() {
        return Some((0, vec![]));
    }
    let orig: Vec<char> = name.chars().collect();
    // 1) coincidencia de subcadena: la mejor si existe
    if let Some(pos) = find_sub(lower, query) {
        let boundary = is_boundary(if pos == 0 { None } else { orig.get(pos - 1).copied() }, orig.get(pos).copied().unwrap_or(' '));
        let mut s = 100 + query.len() as i32 * 12;
        if pos == 0 {
            s += 60;
        } else if boundary {
            s += 35;
        }
        if query.len() == lower.len() {
            s += 50;
        }
        s -= (lower.len() as i32) / 3;
        return Some((s, (pos..pos + query.len()).collect()));
    }
    // 2) en orden, prefiriendo inicios de palabra (iniciales: "gb" → Gaussian Blur)
    let mut marks = Vec::with_capacity(query.len());
    let mut qi = 0;
    let mut score = 0;
    let mut last: Option<usize> = None;
    let mut i = 0;
    while i < lower.len() && qi < query.len() {
        if lower[i] == query[qi] {
            // si hay un inicio de palabra más adelante con este carácter y no es una racha, saltar a él
            let in_run = last.map(|l| l + 1 == i).unwrap_or(false);
            let here_boundary = is_boundary(if i == 0 { None } else { Some(orig[i - 1]) }, orig[i]);
            if !in_run && !here_boundary {
                if let Some(j) = (i + 1..lower.len()).find(|&j| lower[j] == query[qi] && is_boundary(Some(orig[j - 1]), orig[j])) {
                    i = j;
                }
            }
            let b = is_boundary(if i == 0 { None } else { Some(orig[i - 1]) }, orig[i]);
            score += 10;
            if b {
                score += 22;
            }
            if let Some(l) = last {
                if l + 1 == i {
                    score += 14;
                } else {
                    score -= ((i - l - 1) as i32).min(8);
                }
            } else if i == 0 {
                score += 15;
            }
            marks.push(i);
            last = Some(i);
            qi += 1;
        }
        i += 1;
    }
    if qi < query.len() {
        return None;
    }
    score -= (lower.len() as i32) / 4;
    Some((score, marks))
}

fn find_sub(hay: &[char], needle: &[char]) -> Option<usize> {
    if needle.len() > hay.len() {
        return None;
    }
    (0..=hay.len() - needle.len()).find(|&i| hay[i..i + needle.len()] == *needle)
}

/// Resultados ordenados para una consulta.
pub fn search(items: &[Item], query: &str, st: &Settings) -> Vec<Hit> {
    let q: String = lower_chars(query.trim()).into_iter().collect();
    let commands_only = q.starts_with('>');
    let q = q.trim_start_matches('>').trim();
    if q.is_empty() {
        return vec![];
    }
    // varias palabras: todas tienen que coincidir (en cualquier orden)
    let words: Vec<Vec<char>> = q.split_whitespace().map(|w| w.chars().collect()).collect();
    let whole: Vec<char> = q.chars().collect();
    let alias_key = st.aliases.get(q).cloned();

    let mut hits: Vec<Hit> = Vec::new();
    for (index, it) in items.iter().enumerate() {
        if commands_only && !matches!(it.kind, Kind::Command { .. }) {
            continue;
        }
        let mut best = fuzzy(&whole, &it.name, &it.lower);
        if best.is_none() && words.len() > 1 {
            let mut total = 0;
            let mut marks = vec![];
            let mut ok = true;
            for w in &words {
                match fuzzy(w, &it.name, &it.lower) {
                    Some((s, m)) => {
                        total += s;
                        marks.extend(m);
                    }
                    None => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                marks.sort_unstable();
                marks.dedup();
                best = Some((total - 20, marks));
            }
        }
        // también por categoría (más flojo)
        if best.is_none() && !it.detail.is_empty() {
            let dl = lower_chars(&it.detail);
            if let Some((s, _)) = fuzzy(&whole, &it.detail, &dl) {
                if s > 100 {
                    best = Some((s / 3, vec![]));
                }
            }
        }
        let is_alias = alias_key.as_deref() == Some(it.key.as_str());
        if best.is_none() && !is_alias {
            continue;
        }
        let (mut score, marks) = best.unwrap_or((0, vec![]));
        if is_alias {
            score += 10_000;
        }
        if st.is_favorite(&it.key) {
            score += 25;
        }
        let uses = st.usage.get(&it.key).copied().unwrap_or(0);
        score += ((uses as f32 + 1.0).ln() * 14.0) as i32;
        match &it.kind {
            Kind::Effect { .. } if it.detail == "Obsolete" => score -= 40,
            Kind::Preset { .. } => score -= 8,
            Kind::Command { .. } if !commands_only => score -= 15,
            _ => {}
        }
        hits.push(Hit { index, score, marks });
    }
    hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| items[a.index].name.len().cmp(&items[b.index].name.len())));
    hits.truncate(200);
    hits
}

/// Un apartado de la lista (Effects, Presets, Commands, Favorites, Recent…).
pub struct Group {
    pub label: &'static str,
    pub hits: Vec<Hit>,
}

/// Resultados separados por tipo, como FXConsole. Los apartados se ordenan por su mejor resultado,
/// así un alias de un preset sigue saliendo primero.
pub fn grouped(items: &[Item], query: &str, st: &Settings) -> Vec<Group> {
    let q = query.trim();
    if q.is_empty() {
        return empty_groups(items, st);
    }
    if q == ">" {
        let hits = items
            .iter()
            .enumerate()
            .filter(|(_, it)| matches!(it.kind, Kind::Command { .. }))
            .map(|(index, _)| Hit { index, score: 0, marks: vec![] })
            .collect();
        return vec![Group { label: "Commands", hits }];
    }
    let mut fx = Group { label: "Effects", hits: vec![] };
    let mut pr = Group { label: "Presets", hits: vec![] };
    let mut cm = Group { label: "Commands", hits: vec![] };
    for h in search(items, q, st) {
        let g = match items[h.index].kind {
            Kind::Effect { .. } => &mut fx,
            Kind::Preset { .. } => &mut pr,
            Kind::Command { .. } => &mut cm,
        };
        if g.hits.len() < 60 {
            g.hits.push(h);
        }
    }
    let mut out: Vec<Group> = [fx, pr, cm].into_iter().filter(|g| !g.hits.is_empty()).collect();
    out.sort_by_key(|g| -g.hits[0].score);
    out
}

fn empty_groups(items: &[Item], st: &Settings) -> Vec<Group> {
    let find = |k: &str| items.iter().position(|i| i.key == k);
    let fav: Vec<Hit> = st.favorites.iter().filter_map(|k| find(k)).map(|index| Hit { index, score: 0, marks: vec![] }).collect();
    let rec: Vec<Hit> = st
        .recent
        .iter()
        .filter(|k| !st.is_favorite(k))
        .filter_map(|k| find(k))
        .take(8)
        .map(|index| Hit { index, score: 0, marks: vec![] })
        .collect();
    let mut out = vec![];
    if !fav.is_empty() {
        out.push(Group { label: "Favorites", hits: fav });
    }
    if !rec.is_empty() {
        out.push(Group { label: "Recent", hits: rec });
    }
    if out.is_empty() {
        let hits = ["ADBE Gaussian Blur 2", "ADBE Glo2", "ADBE CurvesCustom", "ADBE Easy Levels2", "ADBE Fill", "ADBE Drop Shadow", "ADBE Tint", "ADBE Geometry2"]
            .iter()
            .filter_map(|mn| find(&format!("effect:{mn}")))
            .map(|index| Hit { index, score: 0, marks: vec![] })
            .collect();
        out.push(Group { label: "Suggested", hits });
    }
    out
}
