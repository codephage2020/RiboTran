//! Stable GitHub releases only. The browser handles downloads so OS safeguards apply.
use semver::Version;
use serde_json::Value;
use std::time::Duration;

const REPO: &str = match option_env!("RIBOTRAN_RELEASE_REPO") {
    Some(value) => value,
    None => "codephage2020/RiboTran",
};

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Status {
    #[default]
    Idle,
    Checking,
    Current,
    Available(String),
    Unpublished,
    Failed,
}

/// Public packages open the Pages download section. A local build can still
/// visit the repository before its first public release has been published.
pub fn releases_url(status: &Status) -> String {
    release_destination(
        REPO,
        option_env!("RIBOTRAN_RELEASE_PAGE") == Some("github-pages"),
        status,
    )
}

fn release_destination(repo: &str, pages: bool, status: &Status) -> String {
    if pages && let Some((owner, project)) = repo.split_once('/') {
        let section = if matches!(status, Status::Available(_)) {
            "#download"
        } else {
            ""
        };
        return format!(
            "https://{}.github.io/{project}/{section}",
            owner.to_ascii_lowercase()
        );
    }
    match status {
        Status::Available(tag) => format!("https://github.com/{repo}/releases/tag/{tag}"),
        _ => format!("https://github.com/{repo}/releases"),
    }
}

pub fn check() -> Status {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(12)))
        .build()
        .new_agent();
    let response = agent
        .get(format!(
            "https://api.github.com/repos/{REPO}/releases/latest"
        ))
        .header(
            "User-Agent",
            concat!("RiboTran/", env!("CARGO_PKG_VERSION")),
        )
        .header("Accept", "application/vnd.github+json")
        .call();
    match response {
        Ok(mut response) => response
            .body_mut()
            .with_config()
            .limit(1024 * 1024)
            .read_to_vec()
            .ok()
            .and_then(|body| serde_json::from_slice(&body).ok())
            .map(|release| parse(&release, env!("CARGO_PKG_VERSION")))
            .unwrap_or(Status::Failed),
        Err(ureq::Error::StatusCode(404)) => Status::Unpublished,
        Err(_) => Status::Failed,
    }
}

fn parse(release: &Value, installed: &str) -> Status {
    if release["draft"] != false || release["prerelease"] != false {
        return Status::Failed;
    }
    let Some(tag) = release["tag_name"].as_str() else {
        return Status::Failed;
    };
    let Ok(version) = Version::parse(tag.strip_prefix('v').unwrap_or(tag)) else {
        return Status::Failed;
    };
    let Ok(current) = Version::parse(installed) else {
        return Status::Failed;
    };
    if !version.pre.is_empty() {
        return Status::Failed;
    }
    if version.cmp_precedence(&current).is_gt() {
        Status::Available(tag.to_owned())
    } else {
        Status::Current
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn public_downloads_use_the_pages_site_of_the_selected_repository() {
        let status = Status::Available("v2.3.0".into());
        assert_eq!(
            release_destination("Example/RiboTran", true, &Status::Idle),
            "https://example.github.io/RiboTran/"
        );
        assert_eq!(
            release_destination("Example/Downloads", true, &status),
            "https://example.github.io/Downloads/#download"
        );
        assert_eq!(
            release_destination("Example/Downloads", false, &status),
            "https://github.com/Example/Downloads/releases/tag/v2.3.0"
        );
    }

    #[test]
    fn only_newer_stable_tags_are_offered() {
        let mut release =
            serde_json::json!({"tag_name":"v0.10.0","draft":false,"prerelease":false});
        assert_eq!(
            parse(&release, "0.9.9"),
            Status::Available("v0.10.0".into())
        );
        assert_eq!(parse(&release, "0.10.0"), Status::Current);
        assert_eq!(parse(&release, "1.0.0"), Status::Current);
        for tag in ["v2.0.0-beta.1", "v3.0.0/other", "https://example.com"] {
            release["tag_name"] = tag.into();
            assert_eq!(parse(&release, "0.1.0"), Status::Failed);
        }
        release["tag_name"] = "1.0.0".into();
        release["draft"] = true.into();
        assert_eq!(parse(&release, "0.1.0"), Status::Failed);
    }
}
