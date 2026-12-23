//! The repositories the login can reach.
use super::{Client, Error};
use serde_json::{Value, json};

/// The most GitHub gives at once.
const MOST: usize = 100;

const MINE: &str = "query($first:Int!){viewer{repositories(first:$first,\
affiliations:[OWNER,COLLABORATOR,ORGANIZATION_MEMBER],\
ownerAffiliations:[OWNER,COLLABORATOR,ORGANIZATION_MEMBER],\
orderBy:{field:PUSHED_AT,direction:DESC}){nodes{nameWithOwner description isPrivate}}}}";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Repository {
    /// "owner/name".
    pub(crate) name: String,
    pub(crate) about: String,
    pub(crate) private: bool,
}

pub(crate) fn mine(client: &Client) -> Result<Vec<Repository>, Error> {
    Ok(read(&client.query(MINE, json!({ "first": MOST }))?))
}

fn read(data: &Value) -> Vec<Repository> {
    let nodes = data["viewer"]["repositories"]["nodes"].as_array();
    nodes
        .into_iter()
        .flatten()
        .filter_map(|node| {
            Some(Repository {
                name: node["nameWithOwner"].as_str()?.to_owned(),
                about: node["description"].as_str().unwrap_or_default().to_owned(),
                private: node["isPrivate"].as_bool().unwrap_or_default(),
            })
        })
        .collect()
}

/// The first `most` of `repos` that hold every word of `query`: those whose
/// own name starts with it first, else in the order given.
pub(crate) fn matching<'a>(
    repos: &'a [Repository],
    query: &str,
    most: usize,
) -> Vec<&'a Repository> {
    let query = query.trim().to_lowercase();
    let mut found: Vec<(bool, &Repository)> = repos
        .iter()
        .filter_map(|repo| {
            let name = repo.name.to_lowercase();
            let about = repo.about.to_lowercase();
            let held = query
                .split_whitespace()
                .all(|word| name.contains(word) || about.contains(word));
            let own = name.split_once('/').map_or(name.as_str(), |(_, own)| own);
            held.then(|| (!own.starts_with(&query), repo))
        })
        .collect();
    found.sort_by_key(|(later, _)| *later);
    found.into_iter().take(most).map(|(_, repo)| repo).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(name: &str, about: &str) -> Repository {
        Repository {
            name: name.into(),
            about: about.into(),
            private: false,
        }
    }

    #[test]
    fn an_answer_becomes_repositories_without_the_unreadable_ones() {
        let data = json!({ "viewer": { "repositories": { "nodes": [
            { "nameWithOwner": "ada/engine", "description": null, "isPrivate": true },
            null,
        ] } } });
        let read = read(&data);
        assert_eq!(read.len(), 1);
        assert_eq!(
            (read[0].name.as_str(), read[0].private),
            ("ada/engine", true)
        );
        assert!(super::read(&json!({})).is_empty());
    }

    #[test]
    fn a_name_that_starts_with_the_words_comes_first() {
        let repos = [
            repo("ada/old-engine", "steam"),
            repo("ada/Engine", ""),
            repo("bob/notes", "about the engine"),
            repo("bob/other", ""),
        ];
        let names = |query, most| -> Vec<&str> {
            matching(&repos, query, most)
                .into_iter()
                .map(|repo| repo.name.as_str())
                .collect()
        };
        assert_eq!(
            names("engine", 9),
            ["ada/Engine", "ada/old-engine", "bob/notes"]
        );
        assert_eq!(names("ada steam", 9), ["ada/old-engine"]);
        assert_eq!(names("", 2), ["ada/old-engine", "ada/Engine"]);
    }
}
