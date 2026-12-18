//! Actress page: collection-status filters, counts and per-actress video lists.

use pianku_core::store::{LibraryActressItem, LibraryVideoItem};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActressStatusFilter {
    #[default]
    All,
    Favorite,
    SoloDone,
    CollabDone,
    CaughtUp,
    Collecting,
    Unmarked,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CollabFilter {
    #[default]
    All,
    Solo,
    Collab,
}

pub fn effective_missing(a: &LibraryActressItem) -> usize {
    (a.user.missing_count as usize).max(a.user.missing_codes.len())
}

pub fn is_solo_done(a: &LibraryActressItem) -> bool {
    a.user.solo_completed || (a.user.collection_status == "completed" && !a.user.collab_completed)
}

pub fn is_collab_done(a: &LibraryActressItem) -> bool {
    a.user.collab_completed
}

fn is_collecting(a: &LibraryActressItem) -> bool {
    a.user.collection_status == "collecting" || effective_missing(a) > 0
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ActressStatusCounts {
    pub favorite: usize,
    pub solo_done: usize,
    pub collab_done: usize,
    pub caught_up: usize,
    pub collecting: usize,
    pub unmarked: usize,
}

pub fn status_counts(actresses: &[LibraryActressItem]) -> ActressStatusCounts {
    let mut c = ActressStatusCounts::default();
    for a in actresses {
        let sd = is_solo_done(a);
        let cd = is_collab_done(a);
        let st = a.user.collection_status.as_str();
        if a.user.favorite {
            c.favorite += 1;
        }
        if sd {
            c.solo_done += 1;
        }
        if cd {
            c.collab_done += 1;
        }
        if st == "caught_up" {
            c.caught_up += 1;
        } else if is_collecting(a) {
            c.collecting += 1;
        } else if !sd && !cd && st.is_empty() {
            c.unmarked += 1;
        }
    }
    c
}

/// Names of actresses matching the status filter and search text, in input order.
pub fn filter_actresses(
    actresses: &[LibraryActressItem],
    status: ActressStatusFilter,
    search: &str,
) -> Vec<String> {
    let q = search.trim().to_lowercase();
    actresses
        .iter()
        .filter(|a| {
            let sd = is_solo_done(a);
            let cd = is_collab_done(a);
            let st = a.user.collection_status.as_str();
            let ok = match status {
                ActressStatusFilter::All => true,
                ActressStatusFilter::Favorite => a.user.favorite,
                ActressStatusFilter::SoloDone => sd,
                ActressStatusFilter::CollabDone => cd,
                ActressStatusFilter::CaughtUp => st == "caught_up",
                ActressStatusFilter::Collecting => is_collecting(a),
                ActressStatusFilter::Unmarked => {
                    !(sd || cd || !st.is_empty() || effective_missing(a) > 0)
                }
            };
            if !ok {
                return false;
            }
            q.is_empty()
                || a.name.to_lowercase().contains(&q)
                || a.jp_name.to_lowercase().contains(&q)
                || a.aliases.iter().any(|al| al.to_lowercase().contains(&q))
                || a.user.note.to_lowercase().contains(&q)
        })
        .map(|a| a.name.clone())
        .collect()
}

pub fn is_collab_video(v: &LibraryVideoItem) -> bool {
    v.actress == "多人合演"
        || v.user
            .co_actresses
            .iter()
            .any(|c| !c.is_empty() && *c != v.actress)
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ActressVideos {
    /// Codes after the solo/collab filter, in library order.
    pub codes: Vec<String>,
    pub solo_count: usize,
    pub collab_count: usize,
}

/// Videos crediting `name` (main or co-star), with solo / collab split.
pub fn actress_videos(
    videos: &[LibraryVideoItem],
    name: &str,
    filter: CollabFilter,
) -> ActressVideos {
    let mut out = ActressVideos::default();
    for v in videos
        .iter()
        .filter(|v| v.actress == name || v.user.co_actresses.iter().any(|c| c == name))
    {
        let collab = is_collab_video(v);
        if collab {
            out.collab_count += 1;
        } else {
            out.solo_count += 1;
        }
        let keep = match filter {
            CollabFilter::All => true,
            CollabFilter::Solo => !collab,
            CollabFilter::Collab => collab,
        };
        if keep {
            out.codes.push(v.code.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actress(name: &str) -> LibraryActressItem {
        LibraryActressItem {
            name: name.into(),
            ..Default::default()
        }
    }

    #[test]
    fn statuses() {
        let mut a = actress("A");
        a.user.solo_completed = true;
        a.user.favorite = true;
        let mut b = actress("B");
        b.user.collection_status = "caught_up".into();
        let mut c = actress("C");
        c.user.missing_codes = vec!["X-1".into()];
        let d = actress("D");
        let mut e = actress("E");
        e.user.collection_status = "completed".into();
        let all = vec![a, b, c, d, e];
        let n = status_counts(&all);
        assert_eq!(
            (
                n.favorite,
                n.solo_done,
                n.collab_done,
                n.caught_up,
                n.collecting,
                n.unmarked
            ),
            (1, 2, 0, 1, 1, 1)
        );
        assert_eq!(
            filter_actresses(&all, ActressStatusFilter::Favorite, ""),
            ["A"]
        );
        assert_eq!(
            filter_actresses(&all, ActressStatusFilter::SoloDone, ""),
            ["A", "E"]
        );
        assert_eq!(
            filter_actresses(&all, ActressStatusFilter::Unmarked, ""),
            ["D"]
        );
        assert_eq!(
            filter_actresses(&all, ActressStatusFilter::Collecting, ""),
            ["C"]
        );
    }

    #[test]
    fn search_matches_aliases() {
        let mut a = actress("Alice");
        a.aliases = vec!["Ally".into()];
        let all = vec![a, actress("Bob")];
        assert_eq!(
            filter_actresses(&all, ActressStatusFilter::All, "ALL"),
            ["Alice"]
        );
    }

    #[test]
    fn solo_and_collab_split() {
        let v1 = LibraryVideoItem {
            code: "S".into(),
            actress: "A".into(),
            ..Default::default()
        };
        let mut v2 = LibraryVideoItem {
            code: "C".into(),
            actress: "B".into(),
            ..Default::default()
        };
        v2.user.co_actresses = vec!["A".into()];
        let v3 = LibraryVideoItem {
            code: "O".into(),
            actress: "B".into(),
            ..Default::default()
        };
        let vids = vec![v1, v2, v3];
        let r = actress_videos(&vids, "A", CollabFilter::All);
        assert_eq!(
            (r.codes.clone(), r.solo_count, r.collab_count),
            (vec!["S".into(), "C".into()], 1, 1)
        );
        assert_eq!(
            actress_videos(&vids, "A", CollabFilter::Collab).codes,
            ["C"]
        );
    }
}
