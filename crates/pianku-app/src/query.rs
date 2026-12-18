//! Library browsing: filters, search, sorting and facet counts for the video wall.

use pianku_core::store::{LibraryActressItem, LibraryVideoItem};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuickFilter {
    #[default]
    All,
    Favorite,
    Available,
    Finalized,
    Cloud,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortBy {
    #[default]
    ReleaseDesc,
    ReleaseAsc,
    DownloadedDesc,
    DownloadedAsc,
    CodeAsc,
    CodeDesc,
    RatingDesc,
    RatingAsc,
    DurationDesc,
    DurationAsc,
    SizeDesc,
    SizeAsc,
}

/// Everything the video wall filters by. `"all"` / empty / 0 mean "no filter".
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoQuery {
    pub query: String,
    pub quick_filter: QuickFilter,
    pub actress: String,
    pub genres: Vec<String>,
    pub series: String,
    pub maker: String,
    pub year: String,
    pub tag: String,
    pub min_rating: u8,
    pub sort_by: SortBy,
}

fn is_all(s: &str) -> bool {
    s.is_empty() || s == "all"
}

impl VideoQuery {
    pub fn has_active_filters(&self) -> bool {
        self.quick_filter != QuickFilter::All
            || !is_all(&self.actress)
            || !self.genres.is_empty()
            || !is_all(&self.series)
            || !is_all(&self.maker)
            || !is_all(&self.year)
            || !is_all(&self.tag)
            || self.min_rating > 0
            || !self.query.trim().is_empty()
    }
}

fn is_cloud(v: &LibraryVideoItem) -> bool {
    v.storage_mode == "cloud" || v.storage_mode == "both"
}

/// Alias lookup used by search: actress name → [jp_name, aliases…].
pub fn alias_map(actresses: &[LibraryActressItem]) -> HashMap<&str, Vec<&str>> {
    actresses
        .iter()
        .map(|a| {
            let mut v: Vec<&str> = Vec::with_capacity(a.aliases.len() + 1);
            if !a.jp_name.is_empty() {
                v.push(&a.jp_name);
            }
            v.extend(
                a.aliases
                    .iter()
                    .map(String::as_str)
                    .filter(|s| !s.is_empty()),
            );
            (a.name.as_str(), v)
        })
        .collect()
}

fn matches(
    v: &LibraryVideoItem,
    q: &VideoQuery,
    needle: &str,
    aliases: &HashMap<&str, Vec<&str>>,
) -> bool {
    match q.quick_filter {
        QuickFilter::All => {}
        QuickFilter::Favorite if !v.user.favorite => return false,
        QuickFilter::Available if v.file_status != "available" => return false,
        QuickFilter::Finalized if !v.user.finalized => return false,
        QuickFilter::Cloud if !is_cloud(v) => return false,
        _ => {}
    }
    if !is_all(&q.actress) && v.actress != q.actress && !v.user.co_actresses.contains(&q.actress) {
        return false;
    }
    if !is_all(&q.series) && v.series != q.series {
        return false;
    }
    if !is_all(&q.maker) && v.maker != q.maker {
        return false;
    }
    if !is_all(&q.year) && !v.release_date.starts_with(&q.year) {
        return false;
    }
    if !is_all(&q.tag) && !v.user.tags.contains(&q.tag) {
        return false;
    }
    if q.min_rating > 0 && v.user.rating < q.min_rating {
        return false;
    }
    if !q.genres.iter().all(|g| v.genres.contains(g)) {
        return false;
    }
    if !needle.is_empty() {
        let mut hay: Vec<&str> = vec![&v.code, &v.title, &v.jp_title, &v.actress, &v.credited_as];
        hay.extend(v.user.co_actresses.iter().map(String::as_str));
        hay.push(&v.series);
        hay.push(&v.maker);
        if let Some(a) = aliases.get(v.actress.as_str()) {
            hay.extend(a.iter().copied());
        }
        hay.extend(v.genres.iter().map(String::as_str));
        hay.extend(v.user.tags.iter().map(String::as_str));
        hay.push(&v.user.note);
        if !hay.join(" ").to_lowercase().contains(needle) {
            return false;
        }
    }
    true
}

fn compare(a: &LibraryVideoItem, b: &LibraryVideoItem, sort: SortBy) -> Ordering {
    match sort {
        SortBy::ReleaseDesc => b
            .release_date
            .cmp(&a.release_date)
            .then(b.downloaded_at.cmp(&a.downloaded_at)),
        SortBy::ReleaseAsc => a
            .release_date
            .is_empty()
            .cmp(&b.release_date.is_empty())
            .then_with(|| a.release_date.cmp(&b.release_date))
            .then_with(|| a.downloaded_at.cmp(&b.downloaded_at)),
        SortBy::DownloadedDesc => b.downloaded_at.cmp(&a.downloaded_at),
        SortBy::DownloadedAsc => a.downloaded_at.cmp(&b.downloaded_at),
        SortBy::CodeAsc => a.code.cmp(&b.code),
        SortBy::CodeDesc => b.code.cmp(&a.code),
        SortBy::RatingDesc => b
            .user
            .rating
            .cmp(&a.user.rating)
            .then(b.release_date.cmp(&a.release_date)),
        SortBy::RatingAsc => a
            .user
            .rating
            .cmp(&b.user.rating)
            .then(b.release_date.cmp(&a.release_date)),
        SortBy::DurationDesc => b.duration_secs.total_cmp(&a.duration_secs),
        SortBy::DurationAsc => a.duration_secs.total_cmp(&b.duration_secs),
        SortBy::SizeDesc => b.size_bytes.cmp(&a.size_bytes),
        SortBy::SizeAsc => a.size_bytes.cmp(&b.size_bytes),
    }
}

/// Filter + sort; returns indices into `videos` (stable for equal keys).
pub fn filter_videos(
    videos: &[LibraryVideoItem],
    actresses: &[LibraryActressItem],
    q: &VideoQuery,
) -> Vec<usize> {
    let needle = q.query.trim().to_lowercase();
    let aliases = alias_map(actresses);
    let mut idx: Vec<usize> = videos
        .iter()
        .enumerate()
        .filter(|(_, v)| matches(v, q, &needle, &aliases))
        .map(|(i, _)| i)
        .collect();
    idx.sort_by(|&a, &b| compare(&videos[a], &videos[b], q.sort_by));
    idx
}

/// `(value, count)` pairs for the filter sidebar.
pub type FacetCounts = Vec<(String, usize)>;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Facets {
    pub genres: FacetCounts,
    pub series: FacetCounts,
    pub makers: FacetCounts,
    /// Newest year first.
    pub years: FacetCounts,
    pub tags: FacetCounts,
    pub fav_count: usize,
    pub watched_count: usize,
    pub unwatched_count: usize,
    pub available_count: usize,
    pub trimmed_count: usize,
    pub finalized_count: usize,
    pub cloud_count: usize,
}

fn by_count(m: HashMap<&str, usize>) -> FacetCounts {
    let mut v: FacetCounts = m.into_iter().map(|(k, c)| (k.to_string(), c)).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v
}

pub fn facets(videos: &[LibraryVideoItem]) -> Facets {
    let mut genres: HashMap<&str, usize> = HashMap::new();
    let mut series: HashMap<&str, usize> = HashMap::new();
    let mut makers: HashMap<&str, usize> = HashMap::new();
    let mut years: HashMap<&str, usize> = HashMap::new();
    let mut tags: HashMap<&str, usize> = HashMap::new();
    let mut f = Facets::default();

    for v in videos {
        f.fav_count += v.user.favorite as usize;
        f.watched_count += v.user.watched as usize;
        f.available_count += (v.file_status == "available") as usize;
        f.trimmed_count += v.user.trimmed as usize;
        f.finalized_count += v.user.finalized as usize;
        f.cloud_count += is_cloud(v) as usize;
        for g in &v.genres {
            *genres.entry(g).or_default() += 1;
        }
        if !v.series.is_empty() {
            *series.entry(&v.series).or_default() += 1;
        }
        if !v.maker.is_empty() {
            *makers.entry(&v.maker).or_default() += 1;
        }
        if let Some(y) = v.release_date.get(..4) {
            *years.entry(y).or_default() += 1;
        }
        for t in &v.user.tags {
            *tags.entry(t).or_default() += 1;
        }
    }
    f.unwatched_count = videos.len() - f.watched_count;
    f.genres = by_count(genres);
    f.series = by_count(series);
    f.makers = by_count(makers);
    f.tags = by_count(tags);
    let mut y: FacetCounts = years.into_iter().map(|(k, c)| (k.to_string(), c)).collect();
    y.sort_by(|a, b| b.0.cmp(&a.0));
    f.years = y;
    f
}

/// Recount `video_count` / `available_count` of every actress (main or co-star credit).
pub fn recount_actresses(videos: &[LibraryVideoItem], actresses: &mut [LibraryActressItem]) {
    let mut total: HashMap<&str, usize> = HashMap::new();
    let mut avail: HashMap<&str, usize> = HashMap::new();
    for v in videos {
        let available = v.file_status == "available";
        let mut names: Vec<&str> = vec![v.actress.as_str()];
        for c in &v.user.co_actresses {
            if !names.contains(&c.as_str()) {
                names.push(c);
            }
        }
        for n in names {
            *total.entry(n).or_default() += 1;
            if available {
                *avail.entry(n).or_default() += 1;
            }
        }
    }
    for a in actresses.iter_mut() {
        a.video_count = total.get(a.name.as_str()).copied().unwrap_or(0);
        a.available_count = avail.get(a.name.as_str()).copied().unwrap_or(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(code: &str) -> LibraryVideoItem {
        LibraryVideoItem {
            code: code.to_string(),
            file_status: "available".into(),
            storage_mode: "local".into(),
            ..Default::default()
        }
    }

    fn codes(v: &[LibraryVideoItem], idx: &[usize]) -> Vec<String> {
        idx.iter().map(|&i| v[i].code.clone()).collect()
    }

    #[test]
    fn sorts_by_release_then_download() {
        let mut a = video("A");
        a.release_date = "2020-01-01".into();
        a.downloaded_at = 1;
        let mut b = video("B");
        b.release_date = "2021-01-01".into();
        let mut c = video("C");
        c.release_date = "2020-01-01".into();
        c.downloaded_at = 5;
        let v = vec![a, b, c];
        let idx = filter_videos(&v, &[], &VideoQuery::default());
        assert_eq!(codes(&v, &idx), ["B", "C", "A"]);

        let asc = filter_videos(
            &v,
            &[],
            &VideoQuery {
                sort_by: SortBy::ReleaseAsc,
                ..Default::default()
            },
        );
        assert_eq!(codes(&v, &asc), ["A", "C", "B"]);
    }

    #[test]
    fn sorts_asc_and_desc_variants() {
        let mut a = video("A");
        a.downloaded_at = 10;
        a.user.rating = 3;
        a.duration_secs = 100.0;
        a.size_bytes = 500;
        let mut b = video("B");
        b.downloaded_at = 20;
        b.user.rating = 5;
        b.duration_secs = 200.0;
        b.size_bytes = 1000;
        let v = vec![a, b];

        let by = |sort_by: SortBy| {
            codes(
                &v,
                &filter_videos(
                    &v,
                    &[],
                    &VideoQuery {
                        sort_by,
                        ..Default::default()
                    },
                ),
            )
        };
        assert_eq!(by(SortBy::DownloadedDesc), ["B", "A"]);
        assert_eq!(by(SortBy::DownloadedAsc), ["A", "B"]);
        assert_eq!(by(SortBy::CodeAsc), ["A", "B"]);
        assert_eq!(by(SortBy::CodeDesc), ["B", "A"]);
        assert_eq!(by(SortBy::RatingDesc), ["B", "A"]);
        assert_eq!(by(SortBy::RatingAsc), ["A", "B"]);
        assert_eq!(by(SortBy::DurationDesc), ["B", "A"]);
        assert_eq!(by(SortBy::DurationAsc), ["A", "B"]);
        assert_eq!(by(SortBy::SizeDesc), ["B", "A"]);
        assert_eq!(by(SortBy::SizeAsc), ["A", "B"]);
    }

    #[test]
    fn search_covers_aliases_tags_and_notes() {
        let mut a = video("ABC-001");
        a.actress = "Alice".into();
        let mut b = video("XYZ-002");
        b.user.note = "Great Scene".into();
        let mut c = video("QQQ-003");
        c.user.tags = vec!["Keeper".into()];
        let v = vec![a, b, c];
        let actresses = vec![LibraryActressItem {
            name: "Alice".into(),
            jp_name: "アリス".into(),
            aliases: vec!["Ally".into()],
            ..Default::default()
        }];
        let q = |s: &str| VideoQuery {
            query: s.into(),
            ..Default::default()
        };
        assert_eq!(
            codes(&v, &filter_videos(&v, &actresses, &q("アリス"))),
            ["ABC-001"]
        );
        assert_eq!(
            codes(&v, &filter_videos(&v, &actresses, &q(" ally "))),
            ["ABC-001"]
        );
        assert_eq!(
            codes(&v, &filter_videos(&v, &actresses, &q("great"))),
            ["XYZ-002"]
        );
        assert_eq!(
            codes(&v, &filter_videos(&v, &actresses, &q("KEEPER"))),
            ["QQQ-003"]
        );
    }

    #[test]
    fn filters_combine() {
        let mut a = video("A");
        a.actress = "X".into();
        a.genres = vec!["g1".into(), "g2".into()];
        a.user.rating = 4;
        a.user.favorite = true;
        let mut b = video("B");
        b.actress = "Y".into();
        b.user.co_actresses = vec!["X".into()];
        b.genres = vec!["g1".into()];
        let mut c = video("C");
        c.storage_mode = "cloud".into();
        c.file_status = "cloud".into();
        let v = vec![a, b, c];

        let q = VideoQuery {
            actress: "X".into(),
            sort_by: SortBy::CodeAsc,
            ..Default::default()
        };
        assert_eq!(codes(&v, &filter_videos(&v, &[], &q)), ["A", "B"]);

        let q = VideoQuery {
            genres: vec!["g1".into(), "g2".into()],
            ..Default::default()
        };
        assert_eq!(codes(&v, &filter_videos(&v, &[], &q)), ["A"]);

        let q = VideoQuery {
            min_rating: 3,
            ..Default::default()
        };
        assert_eq!(codes(&v, &filter_videos(&v, &[], &q)), ["A"]);

        let q = VideoQuery {
            quick_filter: QuickFilter::Cloud,
            ..Default::default()
        };
        assert_eq!(codes(&v, &filter_videos(&v, &[], &q)), ["C"]);

        let q = VideoQuery {
            quick_filter: QuickFilter::Available,
            actress: "all".into(),
            ..Default::default()
        };
        assert!(!q.has_active_filters() || q.quick_filter != QuickFilter::All);
        assert_eq!(filter_videos(&v, &[], &q).len(), 2);
    }

    #[test]
    fn facet_counts() {
        let mut a = video("A");
        a.genres = vec!["g1".into(), "g2".into()];
        a.release_date = "2020-05-01".into();
        a.user.watched = true;
        let mut b = video("B");
        b.genres = vec!["g1".into()];
        b.release_date = "2022".into();
        b.series = "S".into();
        let v = vec![a, b];
        let f = facets(&v);
        assert_eq!(f.genres, vec![("g1".into(), 2), ("g2".into(), 1)]);
        assert_eq!(f.years, vec![("2022".into(), 1), ("2020".into(), 1)]);
        assert_eq!(f.series, vec![("S".into(), 1)]);
        assert_eq!(
            (f.watched_count, f.unwatched_count, f.available_count),
            (1, 1, 2)
        );
    }

    #[test]
    fn actress_recount_includes_co_stars() {
        let mut a = video("A");
        a.actress = "X".into();
        let mut b = video("B");
        b.actress = "Y".into();
        b.user.co_actresses = vec!["X".into(), "Y".into()];
        b.file_status = "missing".into();
        let v = vec![a, b];
        let mut acts = vec![
            LibraryActressItem {
                name: "X".into(),
                ..Default::default()
            },
            LibraryActressItem {
                name: "Y".into(),
                ..Default::default()
            },
        ];
        recount_actresses(&v, &mut acts);
        assert_eq!((acts[0].video_count, acts[0].available_count), (2, 1));
        assert_eq!((acts[1].video_count, acts[1].available_count), (1, 0));
    }
}
