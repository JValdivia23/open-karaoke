//! Song catalogue search (iTunes, falling back to Deezer) and time-synced
//! lyrics from LRCLIB. All are free public APIs that need no key.

use crate::tools::http;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SongMeta {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Seconds.
    pub duration: f64,
    pub artwork: Option<String>,
    pub year: Option<String>,
    pub explicit: bool,
}

/// Strip Latin accents and fold to lowercase ASCII-ish words for matching and deduping.
fn fold_char(c: char) -> Option<char> {
    if ('\u{0300}'..='\u{036f}').contains(&c) {
        return None;
    }
    Some(match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' => 'i',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
        'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
        'ç' | 'ć' | 'č' => 'c',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        'ś' | 'ş' | 'š' => 's',
        other => other,
    })
}

fn norm_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = true;
    for c in s.chars().flat_map(char::to_lowercase).filter_map(fold_char) {
        if c.is_alphanumeric() {
            out.push(c);
            space = false;
        } else if !space {
            out.push(' ');
            space = true;
        }
    }
    out.trim_end().to_string()
}

fn relevance_score(query_norm: &str, query_words: &[&str], song: &SongMeta) -> f64 {
    let title_n = norm_text(&song.title);
    let clean_n = norm_text(&clean_title(&song.title));
    let artist_n = norm_text(&song.artist);
    let combined = format!("{title_n} {artist_n}");
    let mut score = 0.0;
    if !query_words.is_empty() {
        let matched = query_words.iter().filter(|w| combined.split_whitespace().any(|t| t == **w)).count();
        score += 0.25 * (matched as f64 / query_words.len() as f64);
    }
    if !query_norm.is_empty() && (title_n == query_norm || clean_n == query_norm) {
        score += 0.2;
    }
    score
}

fn merge_songs(query: &str, itunes: Result<Vec<SongMeta>, String>, deezer: Result<Vec<SongMeta>, String>) -> Result<Vec<SongMeta>, String> {
    let (it, dz) = match (itunes, deezer) {
        (Ok(a), Ok(b)) => (a, b),
        (Ok(a), Err(_)) => (a, Vec::new()),
        (Err(_), Ok(b)) => (Vec::new(), b),
        (Err(e), Err(_)) => return Err(e),
    };

    const RRF_K: f64 = 3.0;
    let query_norm = norm_text(query);
    let query_words: Vec<&str> = query_norm.split_whitespace().collect();

    // (dedupe key, track, rrf score, relevance bonus)
    let mut merged: Vec<((String, String), SongMeta, f64, f64)> = Vec::new();
    for (is_itunes, list) in [(true, it), (false, dz)] {
        for (rank, song) in list.into_iter().enumerate() {
            let core_title = norm_text(&clean_title(&song.title));
            let title_key = if core_title.is_empty() { norm_text(&song.title) } else { core_title };
            let artist_key = norm_text(&primary_artist(&song.artist));
            let key = (title_key, artist_key);
            let rrf = 1.0 / (RRF_K + rank as f64);

            if let Some(existing) = merged.iter_mut().find(|(k, s, _, _)| {
                k == &key && (s.duration <= 0.0 || song.duration <= 0.0 || (s.duration - song.duration).abs() <= 5.0)
            }) {
                existing.2 += rrf;
                // Prefer iTunes metadata when it carries a release year, otherwise keep whichever has more detail.
                if (existing.1.year.is_none() && song.year.is_some()) || (!is_itunes && existing.1.artwork.is_none() && song.artwork.is_some()) {
                    existing.3 = relevance_score(&query_norm, &query_words, &song);
                    existing.1 = song;
                }
            } else {
                let rel = relevance_score(&query_norm, &query_words, &song);
                merged.push((key, song, rrf, rel));
            }
        }
    }

    merged.sort_by(|a, b| (b.2 + b.3).partial_cmp(&(a.2 + a.3)).unwrap_or(std::cmp::Ordering::Equal));
    Ok(merged.into_iter().take(40).map(|(_, s, _, _)| s).collect())
}

pub async fn search_songs(query: &str) -> Result<Vec<SongMeta>, String> {
    let (it, dz) = tokio::join!(itunes(query), deezer(query));
    merge_songs(query, it, dz)
}

async fn itunes(query: &str) -> Result<Vec<SongMeta>, String> {
    let json: Value = http()
        .get("https://itunes.apple.com/search")
        .query(&[("term", query), ("entity", "song"), ("media", "music"), ("limit", "40")])
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    Ok(json["results"]
        .as_array()
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|r| {
            Some(SongMeta {
                id: format!("itunes:{}", r["trackId"].as_u64()?),
                title: r["trackName"].as_str()?.to_string(),
                artist: r["artistName"].as_str()?.to_string(),
                album: r["collectionName"].as_str().unwrap_or_default().to_string(),
                duration: r["trackTimeMillis"].as_f64().unwrap_or(0.0) / 1000.0,
                artwork: r["artworkUrl100"].as_str().map(|u| u.replace("100x100bb", "600x600bb")),
                year: r["releaseDate"].as_str().map(|d| d.chars().take(4).collect()),
                explicit: r["trackExplicitness"].as_str() == Some("explicit"),
            })
        })
        .collect())
}

async fn deezer(query: &str) -> Result<Vec<SongMeta>, String> {
    let json: Value = http()
        .get("https://api.deezer.com/search")
        .query(&[("q", query), ("limit", "40")])
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    Ok(json["data"]
        .as_array()
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|r| {
            Some(SongMeta {
                id: format!("deezer:{}", r["id"].as_u64()?),
                title: r["title"].as_str()?.to_string(),
                artist: r["artist"]["name"].as_str()?.to_string(),
                album: r["album"]["title"].as_str().unwrap_or_default().to_string(),
                duration: r["duration"].as_f64().unwrap_or(0.0),
                artwork: r["album"]["cover_xl"].as_str().map(str::to_string),
                year: None,
                explicit: r["explicit_lyrics"].as_bool().unwrap_or(false),
            })
        })
        .collect())
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Lyrics {
    /// LRC text with line (and sometimes word) timestamps.
    pub synced: Option<String>,
    pub plain: Option<String>,
    pub instrumental: bool,
}

const TITLE_NOISE: &[&str] = &[
    "remaster",
    "live",
    "version",
    "edit",
    "edicion",
    "mix",
    "mono",
    "stereo",
    "from",
    "feat",
    "ft.",
    "single",
    "acoustic",
    "acustic",
    "en vivo",
    "en directo",
    "musica original",
    "homenaje",
];

/// Strip decorations that stop lyric databases from matching:
/// "Song (feat. X) - Remastered 2011" → "Song".
pub fn clean_title(title: &str) -> String {
    let mut t = title.to_string();
    for sep in [" - ", " – ", " — "] {
        if let Some(i) = t.find(sep) {
            let tail = norm_text(&t[i + sep.len()..]);
            if TITLE_NOISE.iter().any(|k| tail.contains(k)) {
                t.truncate(i);
            }
        }
    }
    for (open, close) in [('(', ')'), ('[', ']')] {
        while let (Some(a), Some(b)) = (t.find(open), t.find(close)) {
            if b <= a {
                break;
            }
            let inner = norm_text(&t[a + 1..b]);
            if TITLE_NOISE.iter().chain(["with ", "explicit", "clean"].iter()).any(|k| inner.contains(k)) {
                t.replace_range(a..=b, "");
            } else {
                break;
            }
        }
    }
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn primary_artist(artist: &str) -> String {
    let lower = artist.to_lowercase();
    let mut cut = artist.len();
    for sep in [", ", " & ", " feat", " ft.", " x ", " and "] {
        if let Some(i) = lower.find(sep) {
            cut = cut.min(i);
        }
    }
    artist[..cut].trim().to_string()
}

fn to_lyrics(v: &Value) -> Lyrics {
    let s = |k: &str| v[k].as_str().filter(|s| !s.trim().is_empty()).map(str::to_string);
    Lyrics { synced: s("syncedLyrics"), plain: s("plainLyrics"), instrumental: v["instrumental"].as_bool().unwrap_or(false) }
}

pub async fn lyrics(artist: &str, title: &str, album: &str, duration: f64) -> Result<Lyrics, String> {
    let client = http();
    let title_c = clean_title(title);
    let artist_c = primary_artist(artist);

    // Exact signature match first; LRCLIB requires duration within ±2 s.
    if duration > 0.0 {
        for (a, t, al) in [(artist, title, album), (artist_c.as_str(), title_c.as_str(), album)] {
            let resp = client
                .get("https://lrclib.net/api/get")
                .query(&[("artist_name", a), ("track_name", t), ("album_name", al), ("duration", &(duration.round() as i64).to_string())])
                .send()
                .await
                .map_err(|e| e.to_string())?;
            if resp.status().is_success() {
                let v: Value = resp.json().await.map_err(|e| e.to_string())?;
                let l = to_lyrics(&v);
                if l.synced.is_some() || l.instrumental {
                    return Ok(l);
                }
            }
        }
    }

    // Fuzzy search; prefer synced lyrics with the closest duration.
    let mut best: Option<(f64, Lyrics)> = None;
    for query in [
        vec![("track_name", title_c.as_str()), ("artist_name", artist_c.as_str())],
        vec![("q", &format!("{artist_c} {title_c}"))],
    ] {
        let resp = client.get("https://lrclib.net/api/search").query(&query).send().await.map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            continue;
        }
        let arr: Value = resp.json().await.map_err(|e| e.to_string())?;
        for item in arr.as_array().map(|a| a.as_slice()).unwrap_or_default() {
            let l = to_lyrics(item);
            if l.synced.is_none() && l.plain.is_none() {
                continue;
            }
            let d = item["duration"].as_f64().unwrap_or(0.0);
            let mut cost = if duration > 0.0 { (d - duration).abs() } else { 0.0 };
            if l.synced.is_none() {
                cost += 1000.0;
            }
            if best.as_ref().map(|b| cost < b.0).unwrap_or(true) {
                best = Some((cost, l));
            }
        }
        if best.as_ref().map(|b| b.0 < 5.0).unwrap_or(false) {
            break;
        }
    }
    Ok(best.map(|b| b.1).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_titles() {
        assert_eq!(clean_title("Song (feat. Someone) - Remastered 2011"), "Song");
        assert_eq!(clean_title("Song [Live]"), "Song");
        assert_eq!(clean_title("Love (Is All)"), "Love (Is All)");
        assert_eq!(clean_title("Avenida Larco A (feat. Someone) [Música Original de la Obra]"), "Avenida Larco A");
        assert_eq!(clean_title("Av. Larco (Homenaje a Frágil)"), "Av. Larco");
        assert_eq!(clean_title("Canción - En Vivo en Lima"), "Canción");
        assert_eq!(clean_title("Canción (Versión Acústica)"), "Canción");
        assert_eq!(clean_title("Canción (En Directo)"), "Canción");
        assert_eq!(clean_title("Amor (Es Todo)"), "Amor (Es Todo)");
        assert_eq!(primary_artist("A & B"), "A");
        assert_eq!(primary_artist("A, B feat. C"), "A");
    }

    #[test]
    fn merges_and_dedupes_itunes_and_deezer() {
        let mk = |id: &str, title: &str, artist: &str, duration: f64, year: Option<&str>| SongMeta {
            id: id.into(),
            title: title.into(),
            artist: artist.into(),
            album: String::new(),
            duration,
            artwork: None,
            year: year.map(str::to_string),
            explicit: false,
        };

        // iTunes misses Frágil's original; Deezer returns it first.
        let it = vec![
            mk("itunes:1", "Avenida Larco / Por Tu Amor / Las Torres", "Los Mendez", 582.0, Some("2000")),
            mk("itunes:2", "Avenida Larco", "Sesiones Capitales", 201.0, Some("2018")),
        ];
        let dz = vec![
            mk("deezer:1", "Avenida Larco", "Fragil", 227.0, None),
            mk("deezer:2", "Avenida Larco / Por Tu Amor / Las Torres", "Los Mendez", 582.0, None),
            mk("deezer:3", "Avenida Larco", "Frágil", 228.0, None),
        ];
        let merged = merge_songs("Avenida Larco", Ok(it), Ok(dz)).unwrap();
        assert_eq!(merged.len(), 3, "expected accent/duration duplicate Frágil/Fragil and Los Mendez to collapse");
        assert_eq!(merged[0].id, "deezer:1");
        assert_eq!(merged[1].id, "itunes:1");
        assert_eq!(merged[1].year.as_deref(), Some("2000"));

        // If one provider errors, the other still succeeds.
        let dz_only = merge_songs("Avenida Larco", Err("timeout".into()), Ok(vec![mk("deezer:1", "Avenida Larco", "Fragil", 227.0, None)])).unwrap();
        assert_eq!(dz_only.len(), 1);
        assert!(merge_songs("x", Err("a".into()), Err("b".into())).is_err());

        // Artist + title query puts original ahead of tribute.
        let it2 = vec![mk("itunes:10", "Av. Larco (Homenaje a Frágil)", "Antay Tenores", 220.0, Some("2020"))];
        let dz2 = vec![mk("deezer:10", "Avenida Larco", "Fragil", 227.0, None)];
        let merged2 = merge_songs("Avenida Larco Fragil", Ok(it2), Ok(dz2)).unwrap();
        assert_eq!(merged2[0].id, "deezer:10");
    }
}
