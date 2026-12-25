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
    /// nombre y detalle ya preparados para buscar (se usan con cada tecla)
    name_ix: Text,
    detail_ix: Text,
}

/// Un texto letra a letra: tal cual y normalizado (minúsculas sin acentos), con la misma longitud.
#[derive(Clone, Debug)]
pub struct Text {
    orig: Vec<char>,
    lower: Vec<char>,
}

impl Text {
    pub fn new(s: &str) -> Text {
        Text { orig: s.chars().collect(), lower: lower_chars(s) }
    }
}

impl Item {
    pub fn new(kind: Kind, name: String, detail: String) -> Item {
        let key = match &kind {
            Kind::Effect { match_name } => format!("effect:{match_name}"),
            Kind::Preset { path } => format!("preset:{path}"),
            Kind::Command { id } => format!("cmd:{id}"),
        };
        let (name_ix, detail_ix) = (Text::new(&name), Text::new(&detail));
        Item { key, kind, name, detail, name_ix, detail_ix }
    }
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub index: usize,
    pub score: i32,
    /// posiciones (en chars) del nombre que coinciden, para resaltarlas
    pub marks: Vec<usize>,
}

/// minúsculas sin acentos, carácter a carácter (misma longitud que el original, para que las marcas cuadren)
pub fn lower_chars(s: &str) -> Vec<char> {
    s.chars().map(|c| if c.is_ascii() { c.to_ascii_lowercase() } else { fold(c.to_lowercase().next().unwrap_or(c)) }).collect()
}

/// Quita el acento de las letras latinas: "correccion" encuentra "Corrección".
fn fold(c: char) -> char {
    match c {
        'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' | 'ā' => 'a',
        'é' | 'è' | 'ê' | 'ë' | 'ē' | 'ę' => 'e',
        'í' | 'ì' | 'î' | 'ï' | 'ī' => 'i',
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' | 'ō' => 'o',
        'ú' | 'ù' | 'û' | 'ü' | 'ū' => 'u',
        'ñ' | 'ń' => 'n',
        'ç' | 'ć' | 'č' => 'c',
        'ý' | 'ÿ' => 'y',
        'š' | 'ś' => 's',
        'ž' | 'ź' | 'ż' => 'z',
        _ => c,
    }
}

fn is_boundary(prev: Option<char>, c: char) -> bool {
    match prev {
        None => true,
        Some(p) => !p.is_alphanumeric() || (p.is_lowercase() && c.is_uppercase()) || (p.is_alphabetic() && c.is_numeric()),
    }
}

/// Coincidencia difusa al estilo fzf (simplificada): todos los caracteres de la consulta en orden;
/// premia inicio de palabra, rachas seguidas y el prefijo; penaliza huecos y nombres largos.
pub fn fuzzy(query: &[char], text: &Text) -> Option<(i32, Vec<usize>)> {
    if query.is_empty() {
        return Some((0, vec![]));
    }
    let (orig, lower) = (&text.orig[..], &text.lower[..]);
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
    // los alias se guardan en minúsculas pero con sus acentos
    let alias_key = st.aliases.get(&query.trim().to_lowercase());
    let q: String = lower_chars(query.trim()).into_iter().collect();
    let commands_only = q.starts_with('>');
    let q = q.trim_start_matches('>').trim();
    if q.is_empty() {
        return vec![];
    }
    // varias palabras: todas tienen que coincidir (en cualquier orden)
    let words: Vec<Vec<char>> = q.split_whitespace().map(|w| w.chars().collect()).collect();
    let whole: Vec<char> = q.chars().collect();

    let mut hits: Vec<Hit> = Vec::new();
    for (index, it) in items.iter().enumerate() {
        if commands_only && !matches!(it.kind, Kind::Command { .. }) {
            continue;
        }
        let mut best = fuzzy(&whole, &it.name_ix);
        if best.is_none() && words.len() > 1 {
            let mut total = 0;
            let mut marks = vec![];
            let mut ok = true;
            for w in &words {
                match fuzzy(w, &it.name_ix) {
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
            if let Some((s, _)) = fuzzy(&whole, &it.detail_ix) {
                if s > 100 {
                    best = Some((s / 3, vec![]));
                }
            }
        }
        let is_alias = alias_key == Some(&it.key);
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
        // el tope es por apartado: que 200 efectos no dejen fuera a los presets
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

#[cfg(test)]
mod tests {
    use super::*;

    fn fx(name: &str) -> Item {
        Item::new(Kind::Effect { match_name: name.into() }, name.into(), "Stylize".into())
    }

    #[test]
    fn many_effects_do_not_hide_presets() {
        let mut items: Vec<Item> = (0..400).map(|i| fx(&format!("Blur {i}"))).collect();
        items.push(Item::new(Kind::Preset { path: "a.ffx".into() }, "My soft blur preset".into(), "User Presets".into()));
        let g = grouped(&items, "blur", &Settings::default());
        assert_eq!(g.iter().map(|g| (g.label, g.hits.len())).collect::<Vec<_>>(), [("Effects", 60), ("Presets", 1)]);
    }

    #[test]
    fn accents_do_not_matter() {
        let items = vec![fx("Corrección de color")];
        for q in ["correccion", "corrección", "CORRECCIÓN"] {
            let h = search(&items, q, &Settings::default());
            assert_eq!(h.len(), 1, "{q}");
            assert_eq!(h[0].marks, (0..10).collect::<Vec<_>>());
        }
    }

    #[test]
    fn alias_goes_first() {
        let mut st = Settings::default();
        st.aliases.insert("ñu".into(), "effect:Glow".into());
        let items = vec![fx("Numbers"), fx("Glow")];
        let h = search(&items, "Ñu", &st);
        assert_eq!(items[h[0].index].name, "Glow");
    }
}
