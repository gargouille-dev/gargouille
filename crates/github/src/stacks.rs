//! Stacks of pull requests: `GET /repos/{owner}/{repo}/stacks/{number}`, an item whose details are
//! its pull requests, from the bottom up. GitHub numbers a stack like an issue or a pull request;
//! an Enterprise Server without stacks answers 404, as for one that is not there.

use std::collections::HashMap;
use std::fmt::Write as _;

use gargouille_model::{Item, ItemKey, ItemType, Section, Stack, StackPlace, StackedChange, StackedChecks, Timestamp};
use gargouille_source::http::{Method, Request};
use gargouille_source::{Error, Fetched, Result, Validator, hex};
use sha2::{Digest as _, Sha256};

use crate::{GitHubConnector, KIND, api};

/// How many pull requests one GraphQL query asks about at most: GitHub bounds a query's cost.
const ASKED_AT_ONCE: usize = 50;

/// The endpoint of stack `number` of `repository`.
pub(crate) fn path(repository: &str, number: u64) -> String {
    format!("/repos/{repository}/stacks/{number}")
}

/// What `stack` of `repository` holds, where the checks of its pull requests stand said by
/// `checks`.
fn held(
    connector: &GitHubConnector,
    repository: &str,
    stack: &api::Stack,
    checks: &HashMap<u64, StackedChecks>,
) -> Stack {
    Stack {
        base: stack.base.name.clone(),
        open: stack.open,
        changes: stack
            .pull_requests
            .iter()
            .map(|pull| StackedChange {
                key: ItemKey::change(KIND, &connector.host, repository, pull.number),
                title: pull.title.clone(),
                state: pull.state(),
                checks: checks.get(&pull.number).copied(),
            })
            .collect(),
    }
}

/// Stack `stack` of `repository` as an item. GitHub gives it no title: it says what it is. Nor
/// does it say when it changed: when a pull request of it was last merged, else its creation.
pub(crate) fn item(connector: &GitHubConnector, repository: &str, stack: &api::Stack) -> Item {
    let held = held(connector, repository, stack, &HashMap::new());
    let progress = held.progress();
    let noun = if progress.changes == 1 {
        "pull request"
    } else {
        "pull requests"
    };
    let created_at = stack.created_at.as_deref().and_then(Timestamp::parse);
    let merged_at = stack
        .pull_requests
        .iter()
        .filter_map(|pull| pull.merged_at.as_deref().and_then(Timestamp::parse))
        .max();
    Item {
        key: ItemKey::stack(KIND, &connector.host, repository, stack.number),
        connection: connector.connection.clone(),
        item_type: ItemType::Stack,
        title: format!("Stack of {} {noun}", progress.changes),
        state: held.state(),
        url: format!("https://{}/{repository}/stack/{}", connector.host, stack.number),
        author: None,
        author_is_bot: false,
        author_avatar: None,
        created_at,
        updated_at: merged_at.max(created_at).unwrap_or(Timestamp(0)),
        labels: Vec::new(),
        stack: Some(progress),
        ext: None,
    }
}

/// The pull requests of stack `number` of `repository`, with where the checks of those open
/// stand. [`Fetched::Unchanged`] when they say what `cached` was made from: the checks change
/// without the stack's `ETag` changing, so both are always asked.
///
/// Checks that cannot be read are an error when they were read before (`cached`): what is stored
/// stays, rather than checks said to be none. The first time, the stack reads without them, with
/// no validator: where GitHub never says them (no account), it goes on reading so.
pub(crate) async fn details(
    connector: &GitHubConnector,
    repository: &str,
    number: u64,
    cached: Option<&Validator>,
) -> Result<Fetched<Vec<Section>>> {
    let stack: api::Stack = connector
        .read
        .send(Request::get(path(repository, number)))
        .await?
        .json()?;
    let open: Vec<u64> = stack
        .pull_requests
        .iter()
        .filter(|pull| pull.state == "open")
        .map(|pull| pull.number)
        .collect();
    let checks = match checks(connector, repository, &open).await {
        Ok(checks) => Some(checks),
        Err(error) if cached.is_some() => return Err(error),
        Err(error) => {
            tracing::debug!("the checks of a stack are not read: {error}");
            None
        }
    };
    let unsaid = checks.is_none();
    let held = held(connector, repository, &stack, &checks.unwrap_or_default());
    let sections = vec![Section::Stack(held)];
    if unsaid {
        return Ok(Fetched::Fresh {
            value: sections,
            validator: None,
        });
    }
    let said = serde_json::to_vec(&sections).map_err(|error| Error::Other(error.to_string()))?;
    let validator = Validator(hex(&Sha256::digest(said)));
    if cached == Some(&validator) {
        return Ok(Fetched::Unchanged);
    }
    Ok(Fetched::Fresh {
        value: sections,
        validator: Some(validator),
    })
}

/// The place in its stack `pull` says it has, a pull request of `repository`.
pub(crate) fn place(connector: &GitHubConnector, repository: &str, pull: &api::Pull) -> Option<Section> {
    pull.stack.as_ref().map(|stack| {
        Section::InStack(StackPlace {
            stack: ItemKey::stack(KIND, &connector.host, repository, stack.number),
            position: stack.position,
            size: stack.size,
        })
    })
}

/// Where the checks of pull requests `numbers` of `repository` stand, each by its number; one
/// without checks is left out. One GraphQL request for every [`ASKED_AT_ONCE`] of them.
async fn checks(connector: &GitHubConnector, repository: &str, numbers: &[u64]) -> Result<HashMap<u64, StackedChecks>> {
    let asked = numbers
        .chunks(ASKED_AT_ONCE)
        .map(|numbers| some_checks(connector, repository, numbers));
    Ok(futures::future::try_join_all(asked)
        .await?
        .into_iter()
        .flatten()
        .collect())
}

/// [`checks`] of a few pull requests, in one request.
async fn some_checks(
    connector: &GitHubConnector,
    repository: &str,
    numbers: &[u64],
) -> Result<HashMap<u64, StackedChecks>> {
    let (owner, name) = repository.split_once('/').ok_or(Error::NotFound)?;
    let mut asked = String::new();
    for number in numbers {
        let _ = write!(
            asked,
            " p{number}: pullRequest(number: {number}) {{ number commits(last: 1) {{ nodes {{ commit {{ statusCheckRollup {{ state }} }} }} }} }}"
        );
    }
    let query =
        format!("query($owner: String!, $name: String!) {{ repository(owner: $owner, name: $name) {{{asked} }} }}");
    let answer: api::StackChecks = connector
        .read
        .send(Request::new(Method::Post, connector.graphql()).json(serde_json::json!({
            "query": query,
            "variables": { "owner": owner, "name": name },
        })))
        .await?
        .json()?;
    // An error with an answer is about one pull request; without one, nothing was said.
    let pulls = answer
        .data
        .and_then(|data| data.repository)
        .ok_or_else(|| Error::Other("GitHub did not say the checks of a stack".to_owned()))?;
    Ok(pulls
        .into_values()
        .flatten()
        .filter_map(|pull| {
            let state = pull.commits.nodes.first()?.commit.status_check_rollup.as_ref()?;
            let checks = match state.state.as_str() {
                "SUCCESS" => StackedChecks::Passed,
                "FAILURE" | "ERROR" => StackedChecks::Failed,
                "PENDING" | "EXPECTED" => StackedChecks::Running,
                _ => return None,
            };
            Some((pull.number, checks))
        })
        .collect())
}

/// Whether checks of `stack` still run.
pub(crate) fn running(stack: &Stack) -> bool {
    stack
        .changes
        .iter()
        .any(|change| change.checks == Some(StackedChecks::Running))
}
