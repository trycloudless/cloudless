//! Sort order of the file table on a backup report (POLISH-1). Pure, so every
//! comparator is unit tested without a browser.
//!
//! - A running job opens in "activity" order: files in progress first, then
//!   the most recently recorded ones. Job-file ids are UUID v7 (time-ordered),
//!   so a higher id is a newer row.
//! - A finished job opens sorted by file name A-Z.
//! - The File, Original size, Stored and Status headers sort on click; a second
//!   click on the same header flips the direction. Sorting is stable: equal
//!   rows keep the order they had.

use std::cmp::Ordering;

use api_types::backup_job::DecryptedBackupJobFileSummary;

use crate::components::common::file_basename;

/// A column the user can sort by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileSortKey {
    /// File name (natural order, case-insensitive), then the full path.
    Name,
    /// Source size.
    OriginalSize,
    /// Bytes this run wrote to storage.
    Stored,
    /// Failed, in progress, skipped, completed.
    Status,
}

/// Direction of a column sort.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDir {
    Asc,
    Desc,
}

/// How the table is ordered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileOrder {
    /// In progress first, then newest first (the default while running).
    Activity,
    /// By a column, in a direction.
    By(FileSortKey, SortDir),
}

impl FileOrder {
    /// The order a report opens in: activity while the job runs, file name
    /// A-Z once it is finished.
    pub fn default_for(running: bool) -> Self {
        if running {
            FileOrder::Activity
        } else {
            FileOrder::By(FileSortKey::Name, SortDir::Asc)
        }
    }

    /// The order after a click on `key`'s header: the same column flips
    /// direction; another column starts in its natural direction (names A-Z,
    /// sizes largest first, status with failures first).
    pub fn toggled(self, key: FileSortKey) -> Self {
        match self {
            FileOrder::By(current, dir) if current == key => FileOrder::By(
                key,
                match dir {
                    SortDir::Asc => SortDir::Desc,
                    SortDir::Desc => SortDir::Asc,
                },
            ),
            _ => FileOrder::By(key, first_direction(key)),
        }
    }

    /// `aria-sort` value of `key`'s header: "ascending", "descending" or
    /// "none" (also "none" for every column in activity order).
    pub fn aria_sort(self, key: FileSortKey) -> &'static str {
        match self {
            FileOrder::By(k, SortDir::Asc) if k == key => "ascending",
            FileOrder::By(k, SortDir::Desc) if k == key => "descending",
            _ => "none",
        }
    }

    /// Visible arrow of `key`'s header: "▲" ascending, "▼" descending, empty
    /// when the table is not sorted by it.
    pub fn arrow(self, key: FileSortKey) -> &'static str {
        match self.aria_sort(key) {
            "ascending" => "\u{25b2}",
            "descending" => "\u{25bc}",
            _ => "",
        }
    }
}

/// Direction a column starts in on its first click.
fn first_direction(key: FileSortKey) -> SortDir {
    match key {
        FileSortKey::Name | FileSortKey::Status => SortDir::Asc,
        FileSortKey::OriginalSize | FileSortKey::Stored => SortDir::Desc,
    }
}

/// Rank of a file status for sorting: what needs attention comes first.
pub fn status_rank(status: &str) -> u8 {
    match status {
        "failed" => 0,
        "in_progress" | "running" => 1,
        "skipped" => 2,
        "completed" => 3,
        _ => 4,
    }
}

/// True for a file the run is still working on.
fn in_progress(status: &str) -> bool {
    matches!(status, "in_progress" | "running")
}

/// One run of a name: digits compare as numbers, text compares case-blind.
#[derive(Debug, PartialEq, Eq)]
enum Segment<'a> {
    Digits(&'a str),
    Text(&'a str),
}

/// Splits `s` into runs of ASCII digits and runs of everything else.
fn segments(s: &str) -> Vec<Segment<'_>> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut digits: Option<bool> = None;
    for (i, c) in s.char_indices() {
        let is_digit = c.is_ascii_digit();
        match digits {
            Some(d) if d != is_digit => {
                out.push(if d {
                    Segment::Digits(&s[start..i])
                } else {
                    Segment::Text(&s[start..i])
                });
                start = i;
            }
            _ => {}
        }
        digits = Some(is_digit);
    }
    if let Some(d) = digits {
        out.push(if d {
            Segment::Digits(&s[start..])
        } else {
            Segment::Text(&s[start..])
        });
    }
    out
}

/// Compares two digit runs by value without parsing (any length): fewer
/// significant digits is smaller, then digit by digit.
fn cmp_digits(a: &str, b: &str) -> Ordering {
    let a = a.trim_start_matches('0');
    let b = b.trim_start_matches('0');
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

/// Natural, case-insensitive order: "file2" before "File10", "a" before "B".
/// Names equal apart from case or leading zeros are then ordered by their
/// exact text, so the order is total and repeatable.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let sa = segments(a);
    let sb = segments(b);
    for (x, y) in sa.iter().zip(sb.iter()) {
        let ord = match (x, y) {
            (Segment::Digits(x), Segment::Digits(y)) => cmp_digits(x, y),
            (Segment::Text(x), Segment::Text(y)) => x.to_lowercase().cmp(&y.to_lowercase()),
            // Digits sort before text, as in most file browsers.
            (Segment::Digits(_), Segment::Text(_)) => Ordering::Less,
            (Segment::Text(_), Segment::Digits(_)) => Ordering::Greater,
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    sa.len().cmp(&sb.len()).then_with(|| a.cmp(b))
}

/// Ascending comparison of two files by `key`.
fn cmp_by(
    key: FileSortKey,
    a: &DecryptedBackupJobFileSummary,
    b: &DecryptedBackupJobFileSummary,
) -> Ordering {
    match key {
        FileSortKey::Name => {
            natural_cmp(&file_basename(&a.file_path), &file_basename(&b.file_path))
                .then_with(|| natural_cmp(&a.file_path, &b.file_path))
        }
        FileSortKey::OriginalSize => a.original_size.cmp(&b.original_size),
        FileSortKey::Stored => a.uploaded_size.cmp(&b.uploaded_size),
        FileSortKey::Status => status_rank(&a.status).cmp(&status_rank(&b.status)),
    }
}

/// Sorts `files` in place by `order`. Stable: rows that compare equal keep
/// their relative order (also when descending).
pub fn sort_files(files: &mut [DecryptedBackupJobFileSummary], order: FileOrder) {
    match order {
        FileOrder::Activity => files.sort_by(|a, b| {
            // In progress first (true before false), then newest id first.
            in_progress(&b.status)
                .cmp(&in_progress(&a.status))
                .then_with(|| b.id.cmp(&a.id))
        }),
        FileOrder::By(key, SortDir::Asc) => files.sort_by(|a, b| cmp_by(key, a, b)),
        FileOrder::By(key, SortDir::Desc) => files.sort_by(|a, b| cmp_by(key, a, b).reverse()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    /// A report row with a path, sizes and status. Ids grow with each call (as
    /// UUID v7 ids grow with time), so a later call is a "newer" row; a counter
    /// keeps that exact even within one millisecond.
    fn file(path: &str, original: i64, stored: i64, status: &str) -> DecryptedBackupJobFileSummary {
        use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        DecryptedBackupJobFileSummary {
            id: Uuid::from_u128(u128::from(NEXT.fetch_add(1, AtomicOrdering::SeqCst))),
            file_path: path.to_string(),
            original_size: original,
            uploaded_size: stored,
            deduplicated_size: 0,
            total_chunks: 1,
            deduplicated_chunks: 0,
            status: status.to_string(),
            error_message: None,
        }
    }

    /// Paths of `files` in their current order.
    fn paths(files: &[DecryptedBackupJobFileSummary]) -> Vec<&str> {
        files.iter().map(|f| f.file_path.as_str()).collect()
    }

    /// Natural order: numbers by value, case ignored, digits before text,
    /// leading zeros only break exact ties.
    #[test]
    fn natural_order_with_mixed_case_and_numbers() {
        let mut names = vec![
            "file10.txt",
            "File2.txt",
            "file1.txt",
            "b.txt",
            "A.txt",
            "10.txt",
            "9.txt",
        ];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            names,
            vec![
                "9.txt",
                "10.txt",
                "A.txt",
                "b.txt",
                "file1.txt",
                "File2.txt",
                "file10.txt"
            ]
        );

        assert_eq!(
            natural_cmp("img007", "img7"),
            "img007".cmp("img7"),
            "zeros break the tie by text"
        );
        assert_eq!(natural_cmp("a", "a"), Ordering::Equal);
        assert_eq!(natural_cmp("a", "a1"), Ordering::Less);
        assert_eq!(natural_cmp("", "a"), Ordering::Less);
        // A number longer than u64 still compares by value.
        assert_eq!(
            natural_cmp("x99999999999999999999999", "x100000000000000000000000"),
            Ordering::Less
        );
    }

    /// Names sort by file name first, then by the full path for equal names.
    #[test]
    fn name_sort_uses_the_basename_then_the_path() {
        let mut files = vec![
            file("/b/report.pdf", 1, 1, "completed"),
            file("/a/zeta.txt", 1, 1, "completed"),
            file("/a/report.pdf", 1, 1, "completed"),
        ];
        sort_files(&mut files, FileOrder::By(FileSortKey::Name, SortDir::Asc));
        assert_eq!(
            paths(&files),
            vec!["/a/report.pdf", "/b/report.pdf", "/a/zeta.txt"]
        );
        sort_files(&mut files, FileOrder::By(FileSortKey::Name, SortDir::Desc));
        assert_eq!(
            paths(&files),
            vec!["/a/zeta.txt", "/b/report.pdf", "/a/report.pdf"]
        );
    }

    /// Sizes sort numerically (not as text), both columns, both directions.
    #[test]
    fn sizes_sort_numerically() {
        let mut files = vec![
            file("/small", 9, 900, "completed"),
            file("/big", 1000, 5, "completed"),
            file("/mid", 100, 50, "completed"),
        ];
        sort_files(
            &mut files,
            FileOrder::By(FileSortKey::OriginalSize, SortDir::Desc),
        );
        assert_eq!(paths(&files), vec!["/big", "/mid", "/small"]);
        sort_files(
            &mut files,
            FileOrder::By(FileSortKey::OriginalSize, SortDir::Asc),
        );
        assert_eq!(paths(&files), vec!["/small", "/mid", "/big"]);
        sort_files(
            &mut files,
            FileOrder::By(FileSortKey::Stored, SortDir::Desc),
        );
        assert_eq!(paths(&files), vec!["/small", "/mid", "/big"]);
    }

    /// Status order puts failures first, then in progress, skipped, completed.
    #[test]
    fn status_order_puts_failures_first() {
        let mut files = vec![
            file("/done", 1, 1, "completed"),
            file("/skip", 1, 1, "skipped"),
            file("/run", 1, 1, "in_progress"),
            file("/fail", 1, 1, "failed"),
        ];
        sort_files(&mut files, FileOrder::By(FileSortKey::Status, SortDir::Asc));
        assert_eq!(paths(&files), vec!["/fail", "/run", "/skip", "/done"]);
        assert_eq!(status_rank("running"), status_rank("in_progress"));
        assert!(status_rank("something_new") > status_rank("completed"));
    }

    /// Equal rows keep their order, ascending and descending (stable sort).
    #[test]
    fn ties_are_stable() {
        let mut files = vec![
            file("/first", 10, 1, "completed"),
            file("/second", 10, 1, "completed"),
            file("/third", 10, 1, "completed"),
        ];
        sort_files(
            &mut files,
            FileOrder::By(FileSortKey::OriginalSize, SortDir::Asc),
        );
        assert_eq!(paths(&files), vec!["/first", "/second", "/third"]);
        sort_files(
            &mut files,
            FileOrder::By(FileSortKey::OriginalSize, SortDir::Desc),
        );
        assert_eq!(paths(&files), vec!["/first", "/second", "/third"]);
        sort_files(
            &mut files,
            FileOrder::By(FileSortKey::Status, SortDir::Desc),
        );
        assert_eq!(paths(&files), vec!["/first", "/second", "/third"]);
    }

    /// Activity order: in-progress rows first, then the newest rows first.
    #[test]
    fn activity_order_shows_in_progress_then_newest() {
        let mut files = vec![
            file("/old-done", 1, 1, "completed"),
            file("/running", 1, 1, "in_progress"),
            file("/new-done", 1, 1, "completed"),
            file("/new-fail", 1, 1, "failed"),
        ];
        sort_files(&mut files, FileOrder::Activity);
        assert_eq!(
            paths(&files),
            vec!["/running", "/new-fail", "/new-done", "/old-done"]
        );
    }

    /// Default order follows the job state; header clicks toggle and switch.
    #[test]
    fn default_order_and_header_toggles() {
        assert_eq!(FileOrder::default_for(true), FileOrder::Activity);
        let finished = FileOrder::default_for(false);
        assert_eq!(finished, FileOrder::By(FileSortKey::Name, SortDir::Asc));

        // Same column flips; another column starts in its natural direction.
        assert_eq!(
            finished.toggled(FileSortKey::Name),
            FileOrder::By(FileSortKey::Name, SortDir::Desc)
        );
        assert_eq!(
            finished
                .toggled(FileSortKey::Name)
                .toggled(FileSortKey::Name),
            FileOrder::By(FileSortKey::Name, SortDir::Asc)
        );
        assert_eq!(
            finished.toggled(FileSortKey::Stored),
            FileOrder::By(FileSortKey::Stored, SortDir::Desc)
        );
        assert_eq!(
            FileOrder::Activity.toggled(FileSortKey::Status),
            FileOrder::By(FileSortKey::Status, SortDir::Asc)
        );
        assert_eq!(
            FileOrder::Activity.toggled(FileSortKey::Name),
            FileOrder::By(FileSortKey::Name, SortDir::Asc)
        );
    }

    /// aria-sort and the arrow name only the sorted column.
    #[test]
    fn aria_sort_and_arrow() {
        let order = FileOrder::By(FileSortKey::OriginalSize, SortDir::Desc);
        assert_eq!(order.aria_sort(FileSortKey::OriginalSize), "descending");
        assert_eq!(order.arrow(FileSortKey::OriginalSize), "\u{25bc}");
        assert_eq!(order.aria_sort(FileSortKey::Name), "none");
        assert_eq!(order.arrow(FileSortKey::Name), "");
        let asc = FileOrder::By(FileSortKey::Name, SortDir::Asc);
        assert_eq!(asc.aria_sort(FileSortKey::Name), "ascending");
        assert_eq!(asc.arrow(FileSortKey::Name), "\u{25b2}");
        assert_eq!(FileOrder::Activity.aria_sort(FileSortKey::Status), "none");
    }
}
