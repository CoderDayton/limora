//! Pull requests as GitHub describes them. Its answers are read field by
//! field, and what is missing or unknown reads as empty.
use crate::desktop::github::{Client, Error};
use limora_git::pull::{Ends, Slug};
use serde_json::{Value, json};
use std::time::{Duration, SystemTime};

/// What every row shows, all of it quick for GitHub to answer.
const ROW: &str = "fragment Row on PullRequest{id number title state isDraft url createdAt \
updatedAt baseRefName baseRefOid headRefName headRefOid headRef{id} isCrossRepository viewerDidAuthor mergeable \
additions deletions author{login} headRepositoryOwner{login} comments{totalCount} \
labels(first:8){nodes{name color}} statusCheckRollup{contexts{checkRunCountsByState{count state} \
statusContextCountsByState{count state}}}}";

const RULES: &str = "fragment Rules on Repository{id url viewerPermission \
viewerDefaultMergeMethod mergeCommitAllowed squashMergeAllowed rebaseMergeAllowed \
autoMergeAllowed deleteBranchOnMerge mergeQueue{id} defaultBranchRef{name}}";

const LIST: &str = "query($owner:String!,$name:String!,$first:Int!,$states:[PullRequestState!],\
$head:String!,$ask:Boolean!){viewer{login} repository(owner:$owner,name:$name){...Rules \
pullRequestTemplates{body} open:pullRequests(states:OPEN){totalCount} \
list:pullRequests(first:$first,states:$states,orderBy:{field:UPDATED_AT,direction:DESC})\
{totalCount nodes{...Row}} head:pullRequests(first:5,headRefName:$head,\
orderBy:{field:CREATED_AT,direction:DESC})@include(if:$ask){nodes{...Row}}}}";

/// Reviews take GitHub several times longer, so they arrive on their own.
const REVIEWS: &str = "query($owner:String!,$name:String!,$first:Int!,$states:[PullRequestState!],\
$head:String!,$ask:Boolean!){repository(owner:$owner,name:$name){\
list:pullRequests(first:$first,states:$states,orderBy:{field:UPDATED_AT,direction:DESC})\
{nodes{number reviewDecision viewerLatestReviewRequest{id}}} head:pullRequests(first:5,\
headRefName:$head,orderBy:{field:CREATED_AT,direction:DESC})@include(if:$ask)\
{nodes{number reviewDecision viewerLatestReviewRequest{id}}}}}";

const DETAIL: &str = "query($owner:String!,$name:String!,$number:Int!){\
repository(owner:$owner,name:$name){...Rules pullRequest(number:$number){...Row body mergeStateStatus \
reviewDecision viewerLatestReviewRequest{id} mergedAt closedAt viewerCanUpdate viewerCanUpdateBranch \
changedFiles isInMergeQueue mergedBy{login} autoMergeRequest{mergeMethod} \
reviewRequests(first:20){nodes{requestedReviewer{__typename ... on User{login} ... on Team{name} \
... on Bot{login}}}} latestReviews(first:30){nodes{author{login} state}} \
timeline:comments(last:80){totalCount nodes{author{login} body createdAt}} \
reviews(last:50){nodes{author{login} state body submittedAt}} \
reviewThreads(first:80){nodes{id isResolved isOutdated path line viewerCanReply viewerCanResolve \
viewerCanUnresolve comments(first:30){nodes{author{login} body createdAt}}}} \
commits(last:100){totalCount nodes{commit{oid messageHeadline committedDate \
author{name user{login}} statusCheckRollup{state}}}} \
rollup:statusCheckRollup{contexts(first:100){nodes{__typename ... on CheckRun{name status \
conclusion detailsUrl startedAt completedAt isRequired(pullRequestNumber:$number) \
checkSuite{workflowRun{databaseId workflow{name}}}} ... on StatusContext{context state targetUrl \
description isRequired(pullRequestNumber:$number)}}}}}}}";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Status {
    Open,
    Draft,
    Merged,
    Closed,
}

impl Status {
    pub(crate) fn live(self) -> bool {
        matches!(self, Self::Open | Self::Draft)
    }
}

/// Which pull requests the list holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum Filter {
    #[default]
    Open,
    Merged,
    Closed,
}

impl Filter {
    fn state(self) -> &'static str {
        match self {
            Self::Open => "OPEN",
            Self::Merged => "MERGED",
            Self::Closed => "CLOSED",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    Approved,
    Changes,
    Needed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Checks {
    pub(crate) passed: usize,
    pub(crate) failed: usize,
    pub(crate) running: usize,
    pub(crate) skipped: usize,
}

impl Checks {
    pub(crate) fn total(self) -> usize {
        self.passed + self.failed + self.running + self.skipped
    }

    fn add(&mut self, outcome: Outcome, count: usize) {
        *match outcome {
            Outcome::Passed => &mut self.passed,
            Outcome::Failed => &mut self.failed,
            Outcome::Running => &mut self.running,
            Outcome::Skipped => &mut self.skipped,
        } += count;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Outcome {
    Failed,
    Running,
    Passed,
    Skipped,
}

impl Outcome {
    fn read(state: &str) -> Self {
        match state {
            "SUCCESS" => Self::Passed,
            "NEUTRAL" | "SKIPPED" | "STALE" => Self::Skipped,
            "FAILURE" | "ERROR" | "TIMED_OUT" | "CANCELLED" | "STARTUP_FAILURE"
            | "ACTION_REQUIRED" => Self::Failed,
            _ => Self::Running,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Label {
    pub(crate) name: String,
    /// `0xRRGGBB`.
    pub(crate) color: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Pull {
    pub(crate) id: String,
    pub(crate) number: u64,
    pub(crate) title: String,
    pub(crate) status: Status,
    pub(crate) url: String,
    pub(crate) created: SystemTime,
    pub(crate) updated: SystemTime,
    pub(crate) base: String,
    pub(crate) base_id: String,
    pub(crate) head: String,
    pub(crate) head_id: String,
    pub(crate) head_owner: String,
    /// The branch on GitHub, while it is there.
    pub(crate) head_ref: Option<String>,
    pub(crate) fork: bool,
    pub(crate) mine: bool,
    pub(crate) author: String,
    pub(crate) added: usize,
    pub(crate) removed: usize,
    pub(crate) conflicts: bool,
    pub(crate) comments: usize,
    pub(crate) labels: Vec<Label>,
    pub(crate) checks: Checks,
    pub(crate) decision: Option<Decision>,
    /// Whether a review is asked of the signed-in account.
    pub(crate) asked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Method {
    Squash,
    Merge,
    Rebase,
}

impl Method {
    fn read(text: &str) -> Option<Self> {
        match text {
            "SQUASH" => Some(Self::Squash),
            "MERGE" => Some(Self::Merge),
            "REBASE" => Some(Self::Rebase),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Squash => "SQUASH",
            Self::Merge => "MERGE",
            Self::Rebase => "REBASE",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Squash => "Squash",
            Self::Merge => "Merge commit",
            Self::Rebase => "Rebase",
        }
    }
}

/// What the repository allows, and this account in it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Repo {
    pub(crate) id: String,
    pub(crate) url: String,
    pub(crate) can_write: bool,
    /// Allowed ways to merge, the account's usual one first.
    pub(crate) methods: Vec<Method>,
    pub(crate) auto_merge: bool,
    pub(crate) deletes_branch: bool,
    pub(crate) queue: bool,
    pub(crate) default_branch: String,
    pub(crate) template: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Listing {
    pub(crate) viewer: String,
    pub(crate) repo: Repo,
    pub(crate) open: usize,
    /// How many the filter matches, loaded or not.
    pub(crate) total: usize,
    pub(crate) pulls: Vec<Pull>,
    /// Pull requests from a branch named like the checked-out one.
    pub(crate) heads: Vec<Pull>,
}

/// A pull request's number, review decision, and whether it asks for you.
pub(crate) type Reviews = Vec<(u64, Option<Decision>, bool)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mergeable {
    Clean,
    /// Can merge, though a check that is not required failed or still runs.
    Unstable,
    Behind,
    Blocked,
    Conflicts,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    Approved,
    Changes,
    Commented,
    Dismissed,
    /// Asked, and not answered yet.
    Waiting,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Note {
    pub(crate) author: String,
    pub(crate) body: String,
    pub(crate) at: SystemTime,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Thread {
    pub(crate) id: String,
    pub(crate) path: String,
    pub(crate) line: Option<u64>,
    pub(crate) resolved: bool,
    pub(crate) outdated: bool,
    pub(crate) can_reply: bool,
    pub(crate) can_resolve: bool,
    pub(crate) notes: Vec<Note>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Entry {
    Comment(Note),
    Review(Verdict, Note),
    Thread(Thread),
}

impl Entry {
    fn at(&self) -> SystemTime {
        match self {
            Self::Comment(note) | Self::Review(_, note) => note.at,
            Self::Thread(thread) => thread
                .notes
                .first()
                .map_or(SystemTime::UNIX_EPOCH, |note| note.at),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Check {
    pub(crate) name: String,
    /// The workflow it belongs to, or what the service says.
    pub(crate) group: String,
    pub(crate) outcome: Outcome,
    pub(crate) required: bool,
    pub(crate) url: String,
    pub(crate) took: Option<Duration>,
    /// The Actions run it belongs to, which can be run again.
    pub(crate) run: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Commit {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) author: String,
    pub(crate) at: SystemTime,
    pub(crate) outcome: Option<Outcome>,
}

/// One pull request with everything its own view shows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Detail {
    pub(crate) pull: Pull,
    pub(crate) repo: Repo,
    pub(crate) body: String,
    pub(crate) mergeable: Mergeable,
    pub(crate) ended: Option<SystemTime>,
    pub(crate) merged_by: String,
    pub(crate) can_update: bool,
    pub(crate) can_update_branch: bool,
    pub(crate) auto_merge: Option<Method>,
    pub(crate) queued: bool,
    pub(crate) files: usize,
    pub(crate) reviewers: Vec<(String, Verdict)>,
    pub(crate) entries: Vec<Entry>,
    /// Comments on GitHub that were not loaded.
    pub(crate) older: usize,
    pub(crate) checks: Vec<Check>,
    pub(crate) commits: Vec<Commit>,
    pub(crate) commit_total: usize,
}

impl Pull {
    pub(crate) fn ends(&self) -> Ends {
        Ends {
            number: self.number,
            base: self.base.clone(),
            base_id: self.base_id.clone(),
            head: self.head.clone(),
            head_id: self.head_id.clone(),
            fork: self.fork.then(|| {
                if self.head_owner.is_empty() {
                    "fork".to_owned()
                } else {
                    self.head_owner.clone()
                }
            }),
            open: self.status.live(),
        }
    }

    /// Whether every word of a lowercase `query` is somewhere in it.
    pub(crate) fn matches(&self, query: &str) -> bool {
        let number = format!("#{}", self.number);
        let mut texts = vec![
            self.title.to_lowercase(),
            self.author.to_lowercase(),
            self.head.to_lowercase(),
            number,
        ];
        texts.extend(self.labels.iter().map(|label| label.name.to_lowercase()));
        query
            .split_whitespace()
            .all(|word| texts.iter().any(|text| text.contains(word)))
    }
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn count(value: &Value) -> usize {
    value.as_u64().unwrap_or_default() as usize
}

fn yes(value: &Value) -> bool {
    value.as_bool().unwrap_or_default()
}

fn nodes(value: &Value) -> &[Value] {
    value["nodes"].as_array().map_or(&[], Vec::as_slice)
}

/// A deleted account has no author.
fn login(value: &Value) -> String {
    value["login"].as_str().unwrap_or("ghost").to_owned()
}

/// GitHub's times, always `2026-01-31T12:30:00Z`.
fn time(value: &Value) -> Option<SystemTime> {
    let mut parts = value
        .as_str()?
        .split(['-', 'T', ':', 'Z', '.', '+'])
        .map(str::parse::<u64>);
    let mut next = || parts.next()?.ok();
    let (year, month, day) = (next()?, next()?, next()?);
    let (hour, minute, second) = (next()?, next()?, next()?);
    if !(1970..10_000).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Years counted from March, so a leap day comes last.
    let year = if month <= 2 { year - 1 } else { year };
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = year * 365 + year / 4 - year / 100 + year / 400 + of_year;
    let days = days.checked_sub(719_468)?;
    let seconds = days * 86_400 + hour * 3_600 + minute * 60 + second;
    Some(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
}

fn when(value: &Value) -> SystemTime {
    time(value).unwrap_or(SystemTime::UNIX_EPOCH)
}

/// Only a web address is ever opened.
fn web(value: &Value) -> String {
    let url = text(value);
    if url.starts_with("https://") {
        url
    } else {
        String::new()
    }
}

fn decision(value: &Value) -> Option<Decision> {
    match value.as_str()? {
        "APPROVED" => Some(Decision::Approved),
        "CHANGES_REQUESTED" => Some(Decision::Changes),
        "REVIEW_REQUIRED" => Some(Decision::Needed),
        _ => None,
    }
}

fn verdict(value: &Value) -> Verdict {
    match value.as_str().unwrap_or_default() {
        "APPROVED" => Verdict::Approved,
        "CHANGES_REQUESTED" => Verdict::Changes,
        "DISMISSED" => Verdict::Dismissed,
        "PENDING" => Verdict::Waiting,
        _ => Verdict::Commented,
    }
}

fn pull(node: &Value) -> Option<Pull> {
    let status = match (node["state"].as_str()?, yes(&node["isDraft"])) {
        ("OPEN", true) => Status::Draft,
        ("OPEN", false) => Status::Open,
        ("MERGED", _) => Status::Merged,
        _ => Status::Closed,
    };
    let contexts = &node["statusCheckRollup"]["contexts"];
    let mut checks = Checks::default();
    for kind in ["checkRunCountsByState", "statusContextCountsByState"] {
        for part in contexts[kind].as_array().map_or(&[][..], Vec::as_slice) {
            let state = part["state"].as_str().unwrap_or_default();
            checks.add(Outcome::read(state), count(&part["count"]));
        }
    }
    let labels = nodes(&node["labels"]).iter().map(|label| Label {
        name: text(&label["name"]),
        color: u32::from_str_radix(label["color"].as_str().unwrap_or_default(), 16)
            .unwrap_or(0x80_8080)
            & 0xff_ffff,
    });
    Some(Pull {
        id: text(&node["id"]),
        number: node["number"].as_u64()?,
        title: text(&node["title"]),
        status,
        url: web(&node["url"]),
        created: when(&node["createdAt"]),
        updated: when(&node["updatedAt"]),
        base: text(&node["baseRefName"]),
        base_id: text(&node["baseRefOid"]),
        head: text(&node["headRefName"]),
        head_id: text(&node["headRefOid"]),
        head_owner: text(&node["headRepositoryOwner"]["login"]),
        head_ref: node["headRef"]["id"].as_str().map(str::to_owned),
        fork: yes(&node["isCrossRepository"]),
        mine: yes(&node["viewerDidAuthor"]),
        author: login(&node["author"]),
        added: count(&node["additions"]),
        removed: count(&node["deletions"]),
        conflicts: status.live() && node["mergeable"] == "CONFLICTING",
        comments: count(&node["comments"]["totalCount"]),
        labels: labels.collect(),
        checks,
        decision: decision(&node["reviewDecision"]),
        asked: !node["viewerLatestReviewRequest"].is_null(),
    })
}

fn repo(node: &Value) -> Repo {
    let usual = Method::read(
        node["viewerDefaultMergeMethod"]
            .as_str()
            .unwrap_or_default(),
    );
    let mut methods: Vec<Method> = [
        (Method::Squash, "squashMergeAllowed"),
        (Method::Merge, "mergeCommitAllowed"),
        (Method::Rebase, "rebaseMergeAllowed"),
    ]
    .into_iter()
    .filter(|(_, allowed)| yes(&node[*allowed]))
    .map(|(method, _)| method)
    .collect();
    methods.sort_by_key(|method| Some(*method) != usual);
    Repo {
        id: text(&node["id"]),
        url: web(&node["url"]),
        can_write: matches!(
            node["viewerPermission"].as_str(),
            Some("ADMIN" | "MAINTAIN" | "WRITE")
        ),
        methods,
        auto_merge: yes(&node["autoMergeAllowed"]),
        deletes_branch: yes(&node["deleteBranchOnMerge"]),
        queue: !node["mergeQueue"].is_null(),
        default_branch: text(&node["defaultBranchRef"]["name"]),
        template: text(&node["pullRequestTemplates"][0]["body"]),
    }
}

/// Which list to load.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Ask {
    pub(crate) slug: Slug,
    pub(crate) filter: Filter,
    pub(crate) first: usize,
    /// The checked-out branch, whose own pull request is wanted too.
    pub(crate) branch: Option<String>,
}

impl Ask {
    fn variables(&self) -> Value {
        json!({
            "owner": self.slug.owner,
            "name": self.slug.name,
            "first": self.first,
            "states": [self.filter.state()],
            "head": self.branch.as_deref().unwrap_or_default(),
            "ask": self.branch.is_some(),
        })
    }
}

pub(crate) fn list(client: &Client, ask: &Ask) -> Result<Listing, Error> {
    client
        .query(&format!("{LIST} {RULES} {ROW}"), ask.variables())
        .map(|data| listing(&data))
}

fn listing(data: &Value) -> Listing {
    let node = &data["repository"];
    let pulls = |key: &str| nodes(&node[key]).iter().filter_map(pull).collect();
    Listing {
        viewer: text(&data["viewer"]["login"]),
        repo: repo(node),
        open: count(&node["open"]["totalCount"]),
        total: count(&node["list"]["totalCount"]),
        pulls: pulls("list"),
        heads: pulls("head"),
    }
}

pub(crate) fn reviews(client: &Client, ask: &Ask) -> Result<Reviews, Error> {
    let data = client.query(REVIEWS, ask.variables())?;
    let node = &data["repository"];
    Ok(["list", "head"]
        .iter()
        .flat_map(|key| nodes(&node[*key]))
        .filter_map(|node| {
            let asked = !node["viewerLatestReviewRequest"].is_null();
            Some((
                node["number"].as_u64()?,
                decision(&node["reviewDecision"]),
                asked,
            ))
        })
        .collect())
}

pub(crate) fn detail(client: &Client, slug: &Slug, number: u64) -> Result<Detail, Error> {
    let variables = json!({ "owner": slug.owner, "name": slug.name, "number": number });
    let data = client.query(&format!("{DETAIL} {RULES} {ROW}"), variables)?;
    read_detail(&data["repository"])
        .ok_or_else(|| Error::Failed(format!("There is no pull request #{number}")))
}

fn note(node: &Value, at: &str) -> Note {
    Note {
        author: login(&node["author"]),
        body: text(&node["body"]),
        at: when(&node[at]),
    }
}

fn thread(node: &Value) -> Thread {
    let resolved = yes(&node["isResolved"]);
    let right = if resolved {
        "viewerCanUnresolve"
    } else {
        "viewerCanResolve"
    };
    Thread {
        id: text(&node["id"]),
        path: text(&node["path"]),
        line: node["line"].as_u64(),
        resolved,
        outdated: yes(&node["isOutdated"]),
        can_reply: yes(&node["viewerCanReply"]),
        can_resolve: yes(&node[right]),
        notes: nodes(&node["comments"])
            .iter()
            .map(|node| note(node, "createdAt"))
            .collect(),
    }
}

fn check(node: &Value) -> Check {
    let required = yes(&node["isRequired"]);
    if node["__typename"] == "StatusContext" {
        return Check {
            name: text(&node["context"]),
            group: text(&node["description"]),
            outcome: Outcome::read(node["state"].as_str().unwrap_or_default()),
            required,
            url: web(&node["targetUrl"]),
            took: None,
            run: None,
        };
    }
    let run = &node["checkSuite"]["workflowRun"];
    let ends = time(&node["startedAt"]).zip(time(&node["completedAt"]));
    Check {
        name: text(&node["name"]),
        group: text(&run["workflow"]["name"]),
        outcome: Outcome::read(node["conclusion"].as_str().unwrap_or_default()),
        required,
        url: web(&node["detailsUrl"]),
        // A skipped check can end before it starts.
        took: ends.map(|(start, end)| end.duration_since(start).unwrap_or_default()),
        run: run["databaseId"].as_u64(),
    }
}

/// Who was asked to review or did, with where each stands. Someone asked
/// again after a review is waiting, whatever they said.
fn reviewers(node: &Value, author: &str) -> Vec<(String, Verdict)> {
    let mut reviewers: Vec<(String, Verdict)> = nodes(&node["reviewRequests"])
        .iter()
        .map(|node| &node["requestedReviewer"])
        .filter_map(|who| who["login"].as_str().or_else(|| who["name"].as_str()))
        .map(|name| (name.to_owned(), Verdict::Waiting))
        .collect();
    for review in nodes(&node["latestReviews"]) {
        let name = login(&review["author"]);
        if name != author && reviewers.iter().all(|(known, _)| *known != name) {
            reviewers.push((name, verdict(&review["state"])));
        }
    }
    reviewers
}

/// Everything said on the pull request, oldest first.
fn entries(node: &Value) -> Vec<Entry> {
    let mut entries: Vec<Entry> = nodes(&node["timeline"])
        .iter()
        .map(|node| Entry::Comment(note(node, "createdAt")))
        .collect();
    entries.extend(nodes(&node["reviews"]).iter().filter_map(|node| {
        let verdict = verdict(&node["state"]);
        let note = note(node, "submittedAt");
        // A review with nothing to say only carries its threads.
        let says = !note.body.trim().is_empty()
            || !matches!(verdict, Verdict::Commented | Verdict::Waiting);
        says.then_some(Entry::Review(verdict, note))
    }));
    entries.extend(
        nodes(&node["reviewThreads"])
            .iter()
            .map(thread)
            .filter(|thread| !thread.notes.is_empty())
            .map(Entry::Thread),
    );
    entries.sort_by_key(Entry::at);
    entries
}

fn commit(node: &Value) -> Commit {
    let commit = &node["commit"];
    let author = &commit["author"];
    Commit {
        id: text(&commit["oid"]),
        title: text(&commit["messageHeadline"]),
        author: author["user"]["login"]
            .as_str()
            .or_else(|| author["name"].as_str())
            .unwrap_or("ghost")
            .to_owned(),
        at: when(&commit["committedDate"]),
        outcome: commit["statusCheckRollup"]["state"]
            .as_str()
            .map(Outcome::read),
    }
}

fn read_detail(repository: &Value) -> Option<Detail> {
    let node = &repository["pullRequest"];
    let pull = pull(node)?;
    let mergeable = match node["mergeStateStatus"].as_str().unwrap_or_default() {
        _ if pull.conflicts => Mergeable::Conflicts,
        "DIRTY" => Mergeable::Conflicts,
        "CLEAN" | "HAS_HOOKS" => Mergeable::Clean,
        "UNSTABLE" => Mergeable::Unstable,
        "BEHIND" => Mergeable::Behind,
        "BLOCKED" => Mergeable::Blocked,
        _ => Mergeable::Unknown,
    };
    let mut checks: Vec<Check> = nodes(&node["rollup"]["contexts"])
        .iter()
        .map(check)
        .collect();
    checks.sort_by(|a, b| {
        (a.outcome, !a.required, &a.group, &a.name).cmp(&(
            b.outcome,
            !b.required,
            &b.group,
            &b.name,
        ))
    });
    let timeline = &node["timeline"];
    Some(Detail {
        repo: repo(repository),
        body: text(&node["body"]),
        mergeable,
        ended: time(&node["mergedAt"]).or_else(|| time(&node["closedAt"])),
        merged_by: text(&node["mergedBy"]["login"]),
        can_update: yes(&node["viewerCanUpdate"]),
        can_update_branch: yes(&node["viewerCanUpdateBranch"]),
        auto_merge: Method::read(
            node["autoMergeRequest"]["mergeMethod"]
                .as_str()
                .unwrap_or_default(),
        ),
        queued: yes(&node["isInMergeQueue"]),
        files: count(&node["changedFiles"]),
        reviewers: reviewers(node, &pull.author),
        entries: entries(node),
        older: count(&timeline["totalCount"]).saturating_sub(nodes(timeline).len()),
        checks,
        commits: nodes(&node["commits"]).iter().rev().map(commit).collect(),
        commit_total: count(&node["commits"]["totalCount"]),
        pull,
    })
}

/// Something done to a pull request on GitHub.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Op {
    Merge {
        method: Method,
        /// The branch to delete once merged.
        delete: Option<String>,
    },
    AutoMerge(Option<Method>),
    Enqueue,
    Draft(bool),
    Open(bool),
    UpdateBranch,
    Comment(String),
    Review(Verdict, String),
    Reply {
        thread: String,
        body: String,
    },
    Resolve {
        thread: String,
        on: bool,
    },
    /// Run the failed jobs of these Actions runs again.
    Rerun(Vec<u64>),
}

fn mutate(client: &Client, name: &str, input: Value) -> Result<(), Error> {
    let kind = format!("{}{}", name[..1].to_uppercase(), &name[1..]);
    let query = format!("mutation($input:{kind}Input!){{{name}(input:$input){{__typename}}}}");
    client.query(&query, json!({ "input": input })).map(|_| ())
}

pub(crate) fn run(client: &Client, slug: &Slug, pull: &Pull, op: &Op) -> Result<(), Error> {
    let id = &pull.id;
    let send = |name: &str, input: Value| mutate(client, name, input);
    let of = json!({ "pullRequestId": id });
    // The head seen here is the only one merged: a newer push is refused.
    let seen = json!({ "pullRequestId": id, "expectedHeadOid": pull.head_id });
    match op {
        Op::Merge { method, delete } => {
            let mut input = seen;
            input["mergeMethod"] = method.name().into();
            send("mergePullRequest", input)?;
            match delete {
                Some(branch) => send("deleteRef", json!({ "refId": branch })).map_err(|error| {
                    Error::Failed(format!("Merged, but the branch was not deleted: {error}"))
                }),
                None => Ok(()),
            }
        }
        Op::AutoMerge(Some(method)) => {
            let mut input = seen;
            input["mergeMethod"] = method.name().into();
            send("enablePullRequestAutoMerge", input)
        }
        Op::AutoMerge(None) => send("disablePullRequestAutoMerge", of),
        Op::Enqueue => send("enqueuePullRequest", seen),
        Op::Draft(true) => send("convertPullRequestToDraft", of),
        Op::Draft(false) => send("markPullRequestReadyForReview", of),
        Op::Open(true) => send("reopenPullRequest", of),
        Op::Open(false) => send("closePullRequest", of),
        Op::UpdateBranch => send("updatePullRequestBranch", seen),
        Op::Comment(body) => send("addComment", json!({ "subjectId": id, "body": body })),
        Op::Review(verdict, body) => {
            let event = match verdict {
                Verdict::Approved => "APPROVE",
                Verdict::Changes => "REQUEST_CHANGES",
                _ => "COMMENT",
            };
            send(
                "addPullRequestReview",
                json!({ "pullRequestId": id, "commitOID": pull.head_id, "body": body, "event": event }),
            )
        }
        Op::Reply { thread, body } => send(
            "addPullRequestReviewThreadReply",
            json!({ "pullRequestReviewThreadId": thread, "body": body }),
        ),
        Op::Resolve { thread, on } => {
            let name = if *on {
                "resolveReviewThread"
            } else {
                "unresolveReviewThread"
            };
            send(name, json!({ "threadId": thread }))
        }
        Op::Rerun(runs) => runs.iter().try_for_each(|run| {
            client.post(&format!(
                "/repos/{}/{}/actions/runs/{run}/rerun-failed-jobs",
                slug.owner, slug.name
            ))
        }),
    }
}

/// A pull request about to be opened.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Draft {
    pub(crate) repo_id: String,
    pub(crate) base: String,
    /// `owner:branch` when it comes from a fork.
    pub(crate) head: String,
    pub(crate) title: String,
    pub(crate) body: String,
    pub(crate) draft: bool,
}

/// Open it; its number.
pub(crate) fn create(client: &Client, new: &Draft) -> Result<u64, Error> {
    let query = "mutation($input:CreatePullRequestInput!){createPullRequest(input:$input)\
{pullRequest{number}}}";
    let input = json!({
        "repositoryId": new.repo_id,
        "baseRefName": new.base,
        "headRefName": new.head,
        "title": new.title,
        "body": new.body,
        "draft": new.draft,
    });
    let data = client.query(query, json!({ "input": input }))?;
    data["createPullRequest"]["pullRequest"]["number"]
        .as_u64()
        .ok_or_else(|| Error::Failed("GitHub did not say which pull request it opened".into()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn row(number: u64, title: &str) -> Value {
        json!({
            "id": format!("PR_{number}"), "number": number, "title": title, "state": "OPEN",
            "isDraft": false, "url": format!("https://github.com/ada/proj/pull/{number}"),
            "createdAt": "2026-12-01T00:00:00Z", "updatedAt": "2026-12-02T00:00:00Z",
            "baseRefName": "main", "headRefName": "fix", "mergeable": "MERGEABLE",
            "author": { "login": "ada" }, "additions": 3, "deletions": 1,
            "labels": { "nodes": [{ "name": "Bug", "color": "ee2329" }] },
            "statusCheckRollup": { "contexts": {
                "checkRunCountsByState": [
                    { "count": 2, "state": "SUCCESS" }, { "count": 1, "state": "SKIPPED" },
                    { "count": 1, "state": "IN_PROGRESS" }, { "count": 0, "state": "FAILURE" }],
                "statusContextCountsByState": [{ "count": 1, "state": "ERROR" }] } },
        })
    }

    #[test]
    fn times_count_from_the_epoch() {
        let seconds = |text: &str| {
            let at = time(&json!(text))?;
            Some(at.duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs())
        };
        assert_eq!(seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(seconds("2000-02-29T12:00:00Z"), Some(951_825_600));
        assert_eq!(seconds("2026-12-21T22:09:24Z"), Some(1_797_890_964));
        for bad in ["", "soon", "2026-13-01T00:00:00Z", "2026-12-21"] {
            assert_eq!(seconds(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_row_counts_its_checks_and_is_found_by_any_of_its_words() {
        let pull = pull(&row(7, "Fix the Panel")).unwrap();
        let checks = Checks {
            passed: 2,
            failed: 1,
            running: 1,
            skipped: 1,
        };
        assert_eq!((pull.checks, pull.checks.total()), (checks, 5));
        assert_eq!(pull.labels[0].color, 0xee_2329);
        for query in ["", "panel", "#7", "ada fix", "bug"] {
            assert!(pull.matches(query), "{query:?}");
        }
        assert!(!pull.matches("panel bob"));
    }

    #[test]
    fn missing_and_odd_fields_read_as_empty() {
        let odd = json!({ "number": 1, "state": "OPEN", "url": "file:///etc/passwd" });
        let pull = pull(&odd).unwrap();
        assert_eq!((pull.author.as_str(), pull.url.as_str()), ("ghost", ""));
        assert_eq!(pull.checks.total(), 0);
        assert!(read_detail(&Value::Null).is_none());
        let none = listing(&json!({}));
        assert!(none.pulls.is_empty() && !none.repo.can_write && none.repo.methods.is_empty());
    }

    #[test]
    fn a_detail_sorts_what_was_said_and_what_failed_first() {
        let mut node = row(7, "Fix");
        let note = |who: &str, day: u32| {
            json!({ "author": { "login": who }, "body": "hi",
                "createdAt": format!("2026-12-{day:02}T00:00:00Z") })
        };
        node["mergeStateStatus"] = "BLOCKED".into();
        node["timeline"] = json!({ "totalCount": 3, "nodes": [note("bob", 5)] });
        node["reviews"] = json!({ "nodes": [
            { "author": { "login": "eve" }, "state": "COMMENTED", "body": "", "submittedAt": "2026-12-04T00:00:00Z" },
            { "author": { "login": "eve" }, "state": "APPROVED", "body": "", "submittedAt": "2026-12-06T00:00:00Z" }] });
        node["reviewThreads"] = json!({ "nodes": [
            { "id": "T", "path": "a.rs", "line": 3, "comments": { "nodes": [note("eve", 4)] } }] });
        node["reviewRequests"] = json!({ "nodes": [{ "requestedReviewer": { "login": "eve" } }, { "requestedReviewer": null }] });
        node["latestReviews"] =
            json!({ "nodes": [{ "author": { "login": "eve" }, "state": "APPROVED" }] });
        node["rollup"] = json!({ "contexts": { "nodes": [
            { "__typename": "CheckRun", "name": "ok", "status": "COMPLETED", "conclusion": "SUCCESS",
              "startedAt": "2026-12-01T00:00:00Z", "completedAt": "2026-12-01T00:01:30Z" },
            { "__typename": "CheckRun", "name": "busy", "status": "IN_PROGRESS", "conclusion": null },
            { "__typename": "StatusContext", "context": "deploy", "state": "FAILURE" }] } });
        let detail = read_detail(&json!({ "pullRequest": node })).unwrap();
        let kinds: Vec<&str> = detail
            .entries
            .iter()
            .map(|entry| match entry {
                Entry::Comment(_) => "comment",
                Entry::Review(..) => "review",
                Entry::Thread(_) => "thread",
            })
            .collect();
        assert_eq!(kinds, ["thread", "comment", "review"]);
        assert_eq!(detail.older, 2);
        assert_eq!(detail.reviewers, [("eve".to_owned(), Verdict::Waiting)]);
        let names: Vec<&str> = detail.checks.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["deploy", "busy", "ok"]);
        assert_eq!(detail.checks[2].took, Some(Duration::from_secs(90)));
        assert_eq!(detail.mergeable, Mergeable::Blocked);
    }
}
