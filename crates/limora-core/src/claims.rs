use std::path::Path;

pub fn owner<'a, T: 'a>(
    spaces: &'a [T],
    path: &Path,
    settled: bool,
    folder: impl Fn(&'a T) -> &'a Path,
    worktrees: impl Fn(&'a T) -> Vec<(&'a Path, bool)>,
) -> Option<usize> {
    if !path.is_absolute() {
        return None;
    }
    let deepest = |with_gone: bool| -> Option<usize> {
        let mut best: Option<((usize, bool), usize)> = None;
        for (at, space) in spaces.iter().enumerate() {
            let own = folder(space);
            let claims = worktrees(space)
                .into_iter()
                .filter(|(worktree, gone)| (with_gone || !gone) && !own.starts_with(worktree))
                .map(|(worktree, _)| (worktree, false))
                .chain([(own, true)]);
            for (claim, is_own) in claims {
                let rank = (claim.components().count(), is_own);
                if path.starts_with(claim) && best.is_none_or(|(best, _)| rank > best) {
                    best = Some((rank, at));
                }
            }
        }
        best.map(|(_, at)| at)
    };
    deepest(settled)
}

#[cfg(test)]
mod tests {
    use super::owner;
    use std::path::{Path, PathBuf};

    struct Space(PathBuf, Vec<(PathBuf, bool)>);

    fn find_settled(spaces: &[Space], path: &str, settled: bool) -> Option<usize> {
        owner(
            spaces,
            Path::new(path),
            settled,
            |space| &space.0,
            |space| {
                space
                    .1
                    .iter()
                    .map(|(path, gone)| (path.as_path(), *gone))
                    .collect()
            },
        )
    }

    fn find(spaces: &[Space], path: &str) -> Option<usize> {
        find_settled(spaces, path, false)
    }

    #[test]
    fn the_deepest_claim_owns_a_path_and_a_space_folder_wins_ties() {
        let p = PathBuf::from;
        let spaces = [
            Space(p("/w"), vec![]),
            Space(p("/r/sub"), vec![(p("/r"), false)]),
            Space(
                p("/w/app"),
                vec![
                    (p("/w/app"), false),
                    (p("/t/app-fix"), false),
                    (p("/t/app-old"), true),
                    (p("/x"), false),
                ],
            ),
            Space(p("/x"), vec![]),
        ];
        assert_eq!(find(&spaces, "/w/app/src"), Some(2));
        assert_eq!(find(&spaces, "/w/other"), Some(0));
        assert_eq!(find(&spaces, "/t/app-fix/src"), Some(2));
        assert_eq!(
            find(&spaces, "/t/app-old"),
            None,
            "a gone worktree claims nothing"
        );
        assert_eq!(
            find(&spaces, "/r/other"),
            None,
            "a checkout above the space is not claimed"
        );
        assert_eq!(
            find(&spaces, "/x/y"),
            Some(3),
            "a space folder beats a worktree claim"
        );
        assert_eq!(find(&spaces, "/ww"), None);
        assert_eq!(find(&spaces, "relative"), None);
    }

    #[test]
    fn a_settled_session_still_belongs_to_its_gone_worktrees_space() {
        let p = PathBuf::from;
        let spaces = [
            Space(p("/t"), vec![]),
            Space(p("/w/app"), vec![(p("/t/app-old"), true)]),
        ];
        assert_eq!(find_settled(&spaces, "/t/app-old/src", true), Some(1));
        assert_eq!(find_settled(&spaces, "/t/app-old/src", false), Some(0));
        assert_eq!(find_settled(&spaces, "/elsewhere", true), None);
    }
}
