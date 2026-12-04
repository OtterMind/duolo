//! `duolo theme import`: turns a VS Code color theme into a theme plugin in `~/.duolo/plugins`
//! (docs/plugin-p0.md 五.5). The conversion is `duolo_plugin_api::vscode`; this writes the folder.

use std::path::{Path, PathBuf};

use anyhow::Result;
use clap::Subcommand;
use duolo_core::{t, tf, Paths};
use duolo_plugin_api::vscode::{import, ImportError};
use duolo_plugin_api::{check, Checked, MANIFEST_FILE};

use crate::plugin::line;
use crate::Plain;

#[derive(Debug, Subcommand)]
pub(crate) enum ThemeCmd {
    Import {
        file: PathBuf,
        #[arg(long)]
        name: Option<String>,
    },
}

pub(crate) fn help(cmd: clap::Command) -> clap::Command {
    cmd.about(t("cli.help.theme")).mut_subcommand("import", |c| {
        c.about(t("cli.help.themeImport"))
            .mut_arg("file", |a| a.help(t("cli.help.themeFile")))
            .mut_arg("name", |a| a.help(t("cli.help.themeName")))
    })
}

pub(crate) fn run(paths: &Paths, cwd: &Path, cmd: ThemeCmd) -> Result<()> {
    let ThemeCmd::Import { file, name } = cmd;
    let (dir, checked) = install(&paths.plugins(), &cwd.join(file), name.as_deref())?;
    for problem in &checked.problems {
        println!("{}", line(problem));
    }
    let name = checked.manifest.as_ref().map_or_else(String::new, |m| m.name.clone());
    println!("{}", tf("theme.importDone", &[("name", &name), ("dir", &dir.display())]));
    Ok(())
}

/// Stage and validate the whole theme before publishing it to the plugin registry.
fn install(plugins: &Path, file: &Path, name: Option<&str>) -> Result<(PathBuf, Checked)> {
    let text = std::fs::read_to_string(file)
        .map_err(|e| Plain(tf("theme.importUnreadable", &[("path", &file.display()), ("detail", &e)])))?;
    let source = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let imported = import(&text, name, &source).map_err(|err| match err {
        ImportError::Invalid(detail) => Plain(tf("theme.importInvalid", &[("detail", &detail)])),
        ImportError::Missing(key) => Plain(tf("theme.importMissing", &[("key", &key)])),
    })?;
    let dir = plugins.join(&imported.id);
    std::fs::create_dir_all(plugins)?;
    let staging = tempfile::tempdir_in(plugins)?;
    let staged = staging.path().join(&imported.id);
    std::fs::create_dir(&staged)?;
    std::fs::write(staged.join(MANIFEST_FILE), &imported.text)?;
    if let Some(license) = license_near(file) {
        std::fs::copy(&license, staged.join(license.file_name().unwrap_or_default()))?;
    }
    let checked = check(&staged, true);
    if !checked.ok() {
        for problem in &checked.problems {
            eprintln!("{}", line(problem));
        }
        return Err(Plain(t("plugin.checkFailed")).into());
    }
    let _lock = duolo_core::store::Store::new(plugins.join(".theme-import")).lock()?;
    match std::fs::symlink_metadata(&dir) {
        Ok(_) => return Err(Plain(tf("theme.importExists", &[("dir", &dir.display())])).into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    std::fs::rename(staged, &dir)?;
    Ok((dir, checked))
}

/// A license file next to the theme, or one folder up (extensions keep themes in `themes/`).
fn license_near(file: &Path) -> Option<PathBuf> {
    let folders = file.parent().into_iter().chain(file.parent().and_then(Path::parent));
    folders.into_iter().find_map(|dir| {
        let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .filter(|p| {
                let name = p.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
                name.starts_with("license") || name.starts_with("licence")
            })
            .collect();
        found.sort();
        found.into_iter().next()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const THEME: &str = r##"{ "name": "Harbor Night", "type": "dark", "colors": {
        "editor.background": "#14202b", "editor.foreground": "#d8e1ea", // comment
    } }"##;

    #[test]
    fn installs_a_theme_with_its_license() {
        let root = tempfile::tempdir().unwrap();
        let ext = root.path().join("ext");
        std::fs::create_dir_all(ext.join("themes")).unwrap();
        std::fs::write(ext.join("LICENSE.md"), "MIT").unwrap();
        let file = ext.join("themes").join("harbor.json");
        std::fs::write(&file, THEME).unwrap();
        let plugins = root.path().join("plugins");
        let (dir, checked) = install(&plugins, &file, None).unwrap();
        assert_eq!(dir, plugins.join("imported.harbor-night"));
        assert!(checked.ok(), "{:?}", checked.problems);
        assert_eq!(std::fs::read_to_string(dir.join("LICENSE.md")).unwrap(), "MIT");
        // Importing again does not overwrite what is there.
        let again = install(&plugins, &file, None).unwrap_err();
        assert!(again.downcast_ref::<Plain>().is_some());
        assert!(install(&plugins, &file, Some("Harbor 2")).is_ok(), "another name is another plugin");
    }

    #[test]
    fn simultaneous_imports_publish_only_one_copy() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("theme.json");
        std::fs::write(&file, THEME).unwrap();
        let plugins = root.path().join("plugins");
        let start = std::sync::Barrier::new(8);
        let successes = std::thread::scope(|scope| {
            let jobs: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        install(&plugins, &file, None).is_ok()
                    })
                })
                .collect();
            jobs.into_iter().map(|job| usize::from(job.join().unwrap())).sum::<usize>()
        });
        assert_eq!(successes, 1);
        assert!(check(&plugins.join("imported.harbor-night"), true).ok());
    }

    #[test]
    fn reports_files_that_are_not_themes() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("x.json");
        std::fs::write(&file, r#"{"colors": {}}"#).unwrap();
        let err = install(&root.path().join("plugins"), &file, None).unwrap_err();
        assert!(err.downcast_ref::<Plain>().is_some());
        assert!(!root.path().join("plugins").exists(), "nothing is written");
        let missing = install(&root.path().join("plugins"), &root.path().join("none.json"), None).unwrap_err();
        assert!(missing.downcast_ref::<Plain>().is_some());
    }
}
