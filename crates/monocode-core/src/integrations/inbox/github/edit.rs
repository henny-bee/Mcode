//! Changing a GitHub issue or pull request, and its comments, through `gh`.
use super::*;
use crate::integrations::inbox::Edit;

const UPDATE_ISSUE_COMMENT: &str = "mutation($id: ID!, $body: String!) { updateIssueComment(input: {id: $id, body: $body}) { issueComment { id } } }";
const UPDATE_REVIEW_COMMENT: &str = "mutation($id: ID!, $body: String!) { updatePullRequestReviewComment(input: {pullRequestReviewCommentId: $id, body: $body}) { pullRequestReviewComment { id } } }";
const UPDATE_REVIEW: &str = "mutation($id: ID!, $body: String!) { updatePullRequestReview(input: {pullRequestReviewId: $id, body: $body}) { pullRequestReview { id } } }";

/// `gh <kind> edit` arguments for `edit`; the body goes in `body_file`.
fn edit_args(
    kind: &str,
    number: i64,
    repo: &str,
    edit: &Edit,
    body_file: Option<&str>,
) -> Result<Vec<String>, String> {
    if kind != "issue" && kind != "pr" {
        return Err("Unknown GitHub task kind".into());
    }
    if number <= 0 {
        return Err("Invalid GitHub item number".into());
    }
    let mut args = vec![
        kind.to_string(),
        "edit".into(),
        number.to_string(),
        "--repo".into(),
        repo.to_string(),
    ];
    if let Some(title) = &edit.title {
        let title = title.trim();
        if title.is_empty() {
            return Err("The title can't be empty".into());
        }
        args.extend(["--title".into(), title.to_string()]);
    }
    if let Some(path) = body_file {
        args.extend(["--body-file".into(), path.to_string()]);
    }
    for (flag, values) in [
        ("--add-label", &edit.add_labels),
        ("--remove-label", &edit.remove_labels),
        ("--add-assignee", &edit.add_assignees),
        ("--remove-assignee", &edit.remove_assignees),
    ] {
        for value in values.iter().filter(|value| !value.trim().is_empty()) {
            args.extend([flag.to_string(), value.trim().to_string()]);
        }
    }
    if args.len() == 5 {
        return Err("Nothing to change".into());
    }
    Ok(args)
}

pub(in crate::integrations::inbox) fn git_github_edit_for(
    root: &Path,
    repo: &str,
    kind: &str,
    number: i64,
    edit: &Edit,
) -> Result<(), String> {
    let (owner, name) = split_github_repo(repo)?;
    let repo = format!("{owner}/{name}");
    let kind = kind.trim();
    let run = |body_file: Option<&str>| {
        let args = edit_args(kind, number, &repo, edit, body_file)?;
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        gh_run(root, &refs, true)
    };
    match &edit.body {
        Some(body) => with_temp_markdown(body, |path| run(Some(path))),
        None => run(None),
    }
    .map(drop)
}

/// The mutation that rewrites a comment of this kind.
fn comment_mutation(kind: &str) -> &'static str {
    match kind {
        "review_comment" => UPDATE_REVIEW_COMMENT,
        "review" => UPDATE_REVIEW,
        _ => UPDATE_ISSUE_COMMENT,
    }
}

pub(in crate::integrations::inbox) fn git_github_edit_comment_for(
    root: &Path,
    id: &str,
    kind: &str,
    body: &str,
) -> Result<(), String> {
    if !valid_github_node_id(id) {
        return Err("This comment can't be edited".into());
    }
    if body.trim().is_empty() {
        return Err("Comment cannot be empty".into());
    }
    let id_field = format!("id={id}");
    let query = format!("query={}", comment_mutation(kind));
    with_temp_markdown(body, |path| {
        let body_field = format!("body=@{path}");
        let json = gh_checked(
            root,
            &[
                "api",
                "graphql",
                "-f",
                &query,
                "-F",
                &id_field,
                "-F",
                &body_field,
            ],
        )?;
        graphql_error(&json).map_or(Ok(json), Err)
    })
    .map(drop)
}

fn graphql_error(json: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    value["errors"]
        .as_array()?
        .iter()
        .filter_map(|error| error["message"].as_str())
        .find(|message| !message.trim().is_empty())
        .map(str::to_string)
}

/// The repository's labels, for the label picker.
pub(in crate::integrations::inbox) fn git_github_labels_for(
    root: &Path,
    repo: &str,
) -> Result<Vec<GitHubLabel>, String> {
    let (owner, name) = split_github_repo(repo)?;
    let repo = format!("{owner}/{name}");
    let json = gh_checked(
        root,
        &[
            "label",
            "list",
            "--repo",
            &repo,
            "--json",
            "name,color",
            "--limit",
            "300",
        ],
    )?;
    #[derive(Deserialize)]
    struct Row {
        name: String,
        #[serde(default)]
        color: String,
    }
    let rows: Vec<Row> = serde_json::from_str(&json).map_err(|error| error.to_string())?;
    Ok(rows
        .into_iter()
        .map(|row| GitHubLabel {
            name: row.name,
            color: row.color,
        })
        .collect())
}

/// People who can be assigned in the repository, for the assignee picker.
pub(in crate::integrations::inbox) fn git_github_assignable_for(
    root: &Path,
    repo: &str,
) -> Result<Vec<GitHubAssignee>, String> {
    let (owner, name) = split_github_repo(repo)?;
    let output = gh_run(
        root,
        &[
            "api",
            &format!("repos/{owner}/{name}/assignees?per_page=100"),
            "--jq",
            ".[].login",
        ],
        true,
    )?;
    Ok(output
        .lines()
        .map(str::trim)
        .filter(|login| !login.is_empty())
        .map(|login| GitHubAssignee {
            login: login.to_string(),
            avatar_url: github_avatar_url(login),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_becomes_one_gh_edit_call() {
        let edit = Edit {
            title: Some("  New title ".into()),
            body: Some("text".into()),
            add_labels: vec!["bug".into(), "needs, comma".into()],
            remove_assignees: vec!["octocat".into(), " ".into()],
            ..Default::default()
        };
        assert_eq!(
            edit_args("issue", 41, "o/r", &edit, Some("/tmp/b.md")).unwrap(),
            [
                "issue",
                "edit",
                "41",
                "--repo",
                "o/r",
                "--title",
                "New title",
                "--body-file",
                "/tmp/b.md",
                "--add-label",
                "bug",
                "--add-label",
                "needs, comma",
                "--remove-assignee",
                "octocat",
            ]
        );
    }

    #[test]
    fn empty_or_invalid_edits_are_refused() {
        let blank = Edit {
            title: Some("  ".into()),
            ..Default::default()
        };
        assert!(edit_args("issue", 1, "o/r", &blank, None).is_err());
        assert!(edit_args("issue", 1, "o/r", &Edit::default(), None).is_err());
        assert!(edit_args("epic", 1, "o/r", &Edit::default(), None).is_err());
        assert!(edit_args("pr", 0, "o/r", &Edit::default(), None).is_err());
    }

    #[test]
    fn each_comment_kind_has_its_mutation() {
        assert!(comment_mutation("comment").contains("updateIssueComment"));
        assert!(comment_mutation("review_comment").contains("updatePullRequestReviewComment"));
        assert!(comment_mutation("review").contains("updatePullRequestReview("));
        assert_eq!(
            graphql_error(r#"{"errors":[{"message":"Not allowed"}]}"#).as_deref(),
            Some("Not allowed")
        );
        assert_eq!(graphql_error(r#"{"data":{}}"#), None);
    }
}
