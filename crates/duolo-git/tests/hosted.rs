//! Optional, read-only contract test against an authenticated checkout on either service.
use duolo_git::{hosting, review_bases};
use std::path::PathBuf;

#[test]
#[ignore = "set DUOLO_REVIEW_REPO and DUOLO_REVIEW_NUMBER for a signed-in gh or glab"]
fn reads_a_real_review() -> anyhow::Result<()> {
    let dir = PathBuf::from(std::env::var_os("DUOLO_REVIEW_REPO").unwrap());
    let number: u64 = std::env::var("DUOLO_REVIEW_NUMBER")?.parse()?;
    let host = hosting(&dir, "HEAD")?;
    let review = host.review(number)?;
    assert_eq!(review.number, number);
    assert!(!review.head.is_empty());
    assert_eq!(review.forge, host.forge());
    let latest = host.review_for_branch(&review.branch)?.unwrap();
    assert_eq!(latest.branch, review.branch);
    let checks = host.checks(&review)?;
    let threads = match host.threads(&review) {
        Ok(threads) => threads.len().to_string(),
        Err(err)
            if std::env::var_os("DUOLO_REVIEW_ANONYMOUS").is_some()
                && duolo_core::gitlab::http_status(&err) == Some(401) =>
        {
            "requires login".into()
        }
        Err(err) => return Err(err),
    };
    host.body(number)?;
    let files = host.files(&review)?;
    assert!(!files.files.is_empty(), "a review changes at least one file");
    assert!(files.files.iter().all(|f| !f.change.path.is_empty()));
    // GitHub keeps a "viewed" mark per file, GitLab none.
    assert!(files.files.iter().all(|f| f.viewed.is_some() == (review.forge == duolo_git::Forge::GitHub)));
    let people = if std::env::var_os("DUOLO_REVIEW_ANONYMOUS").is_some() {
        "requires login".into()
    } else {
        host.people(&review)?.len().to_string()
    };
    // What the background watch compares: comments and reviews.
    let activity = host.activity(&review)?;
    let bases = review_bases(&dir)?;
    println!(
        "{:?}: {} checks, {} discussions, {} files, {} people, {activity} comments and reviews, {} start points",
        review.forge,
        checks.len(),
        threads,
        files.files.len(),
        people,
        bases.len()
    );
    Ok(())
}

#[test]
#[ignore = "set DUOLO_REVIEW_REPO for a signed-in gh or glab"]
fn diagnoses_a_real_remote() {
    let dir = PathBuf::from(std::env::var_os("DUOLO_REVIEW_REPO").unwrap());
    let d = duolo_git::diagnose(&dir, "HEAD");
    assert!(d.forge.is_some() && d.cli.is_some() && d.account.is_some(), "{d:?}");
    assert_eq!(d.problem, None, "{d:?}");
    assert!(!d.remote.contains('@') || d.remote.starts_with("git@") || d.remote.starts_with("ssh://"), "{d:?}");
    println!("{d:?}");
}
