//! What git says it is doing while it fetches.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    #[default]
    Connecting,
    /// The server is picking what to send.
    Preparing,
    Receiving,
    Unpacking,
    Writing,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    pub stage: Stage,
    /// 0 to 100, over all stages.
    pub percent: f32,
    /// Received so far and how fast, in git's words: "12.40 MiB | 6.10 MiB/s".
    pub rate: Option<String>,
}

/// Each line's start, its stage, and the share of the whole it covers.
const LINES: [(&str, Stage, f32, f32); 5] = [
    ("remote: Counting objects:", Stage::Preparing, 0., 2.),
    ("remote: Compressing objects:", Stage::Preparing, 2., 5.),
    ("Receiving objects:", Stage::Receiving, 5., 85.),
    ("Resolving deltas:", Stage::Unpacking, 85., 95.),
    ("Updating files:", Stage::Writing, 95., 100.),
];

/// `None` for a line that is no progress.
pub(super) fn read(line: &str) -> Option<Progress> {
    let (rest, stage, from, to) = LINES.iter().find_map(|(start, stage, from, to)| {
        Some((line.strip_prefix(start)?, *stage, *from, *to))
    })?;
    let (percent, rest) = rest.split_once('%')?;
    let percent: f32 = percent.trim().parse().ok()?;
    // " (450/1000), 1.20 MiB | 3.00 MiB/s", then ", done." at the end.
    let rate = rest
        .split_once("), ")
        .map(|(_, rate)| rate.trim_end_matches(", done."))
        .filter(|rate| rate.contains("iB") || rate.contains("bytes"));
    Some(Progress {
        stage,
        percent: from + (to - from) * percent.clamp(0., 100.) / 100.,
        rate: rate.map(str::to_owned),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_s_lines_become_one_rising_percentage() {
        let percent = |line| read(line).unwrap().percent;
        let lines = [
            "remote: Counting objects:  50% (5/10)",
            "remote: Compressing objects: 100% (8/8), done.",
            "Receiving objects:  45% (450/1000), 1.20 MiB | 3.00 MiB/s",
            "Receiving objects: 100% (1000/1000), 2.40 MiB | 3.10 MiB/s, done.",
            "Resolving deltas:  10% (1/10)",
            "Updating files: 100% (7/7), done.",
        ];
        let all: Vec<f32> = lines.into_iter().map(percent).collect();
        assert!(all.is_sorted(), "{all:?}");
        assert_eq!(all.last(), Some(&100.));
        assert_eq!(
            read(lines[3]).unwrap().rate.as_deref(),
            Some("2.40 MiB | 3.10 MiB/s")
        );
        assert_eq!(read(lines[4]).unwrap().rate, None);
    }

    #[test]
    fn other_lines_are_left_for_the_error() {
        for line in ["Cloning into 'a'...", "fatal: it broke", "remote: hello"] {
            assert_eq!(read(line), None);
        }
    }
}
