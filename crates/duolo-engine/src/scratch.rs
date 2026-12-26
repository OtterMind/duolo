//! Quick tasks: started without choosing a project, without git (docs/design/quick-tasks.md). They live in one
//! project, `~/DuoloProjects/Scratch`, and each runs in a folder of its own inside it, so two of them never write
//! over each other and their agents' sessions (kept by folder) stay apart. After the storage folder is changed
//! (`duolo_core::storage`) new ones get theirs in the `Scratch` folder there, still in the same project.

use std::path::{Path, PathBuf};

use anyhow::Result;
use duolo_core::paths::same_folder;
use duolo_core::{ProjectId, Task, UserError};

use crate::Engine;

/// The scratch project's folder under `~/DuoloProjects`.
pub const SCRATCH_FOLDER: &str = "Scratch";

/// The project phones name for a quick task before the scratch project exists (no folder name makes this id: it
/// starts with `@`). A task created in it goes to the scratch project, made then.
pub const QUICK_PROJECT: &str = "@quick";

impl Engine {
    /// The project of quick tasks, made on first use. Unlike the automations' project it is never made a git
    /// repository: quick tasks work without git installed.
    pub fn scratch_project(&mut self) -> Result<ProjectId> {
        self.scratch_project_in(&duolo_core::process::projects_dir())
    }

    pub(crate) fn scratch_project_in(&mut self, parent: &Path) -> Result<ProjectId> {
        if let Some(id) = self.state.scratch_project.clone().filter(|id| self.state.project(id).is_some()) {
            return Ok(id);
        }
        let dir = parent.join(SCRATCH_FOLDER);
        // A folder left from before (the project was removed) is used again, files and all.
        duolo_core::storage::make_dir(&dir)?;
        // The folder itself, even inside a repository (dotfiles kept in the home folder): never that repository.
        let (id, _) = self.add_project_as(&dir, false)?;
        self.update(|state| {
            state.scratch_project = Some(id.clone());
            Ok(())
        })?;
        Ok(id)
    }

    /// Whether `project` is the project of quick tasks.
    pub fn is_scratch(&self, project: &ProjectId) -> bool {
        self.state.scratch_project.as_ref() == Some(project)
    }

    /// Keeps a quick task's work as a project of its own: its folder becomes the project (named `name`, or after the
    /// task) and the task moves into it. The folder stays where it is, so the agents keep running there and their
    /// sessions, kept by folder, carry on; the folder is no longer removed when the task closes.
    pub fn keep_as_project(&mut self, id: duolo_core::TaskId, name: Option<&str>) -> Result<ProjectId> {
        let task = self.state.task(id).ok_or(UserError::TaskNotFound)?;
        if !task.in_place || !self.is_scratch(&task.project) {
            return Err(UserError::TaskNotFound.into());
        }
        let folder = task.worktree.clone();
        let title = task.title.trim().to_string();
        // A folder Duolo made is the project itself, even inside a repository (dotfiles kept in the home folder). A
        // folder the user chose may be (in) a project already: the task joins its repository, named as it was, unless
        // that repository is the home folder or a drive's top (too much to hand an agent).
        let repo_top =
            !self.owns_folder(task) && duolo_git::repo_root(&folder).is_ok_and(|root| check_chosen_dir(&root).is_ok());
        let (project, new) = self.add_project_as(&folder, repo_top)?;
        let name = name.map(str::trim).filter(|n| !n.is_empty()).map(String::from).unwrap_or(title);
        self.update(|state| {
            if let Some(found) = state.project_mut(&project).filter(|_| new && !name.is_empty()) {
                found.name = name.clone();
            }
            state.task_mut(id).ok_or(UserError::TaskNotFound)?.project = project.clone();
            Ok(())
        })?;
        Ok(project)
    }

    /// The folder new quick tasks get theirs in: the scratch project's `root`, unless the storage folder was changed
    /// after that was made.
    pub(crate) fn new_quick_folders(&self, root: &Path) -> PathBuf {
        let settings = duolo_core::Settings::load(&self.paths().settings_file()).unwrap_or_default();
        if let Some(dir) = settings.storage_dir() {
            return dir.join(SCRATCH_FOLDER);
        }
        if root.parent().is_some_and(|dir| settings.was_storage_dir(dir)) {
            return duolo_core::process::default_projects_dir().join(SCRATCH_FOLDER);
        }
        root.to_path_buf()
    }

    /// Whether the task runs in a folder Duolo made for it in the scratch project (rather than one the user chose):
    /// such a folder is removed when the task closes and the folder is empty.
    pub(crate) fn owns_folder(&self, task: &Task) -> bool {
        task.in_place
            && self.is_scratch(&task.project)
            && self.state.project(&task.project).zip(task.worktree.parent()).is_some_and(|(project, parent)| {
                // In another storage folder it is told by its name, `Scratch/<id>-<request>`.
                let named = |dir: &Path| dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                same_folder(&project.root, parent)
                    || (named(parent) == SCRATCH_FOLDER && named(&task.worktree).starts_with(&format!("{}-", task.id)))
            })
    }
}

/// The folder chosen for a quick task to run in: an existing folder that is not the home folder or a drive's top
/// (too much to hand an agent, and the rule for projects too).
pub(crate) fn check_chosen_dir(dir: &Path) -> Result<PathBuf> {
    if !dir.is_dir() {
        return Err(UserError::NotAFolder { path: dir.display().to_string() }.into());
    }
    // Written plainly: a verbatim Windows path (`\\?\C:\…`) would never be the home folder.
    let dir = duolo_core::paths::real(dir).unwrap_or_else(|| dir.to_path_buf());
    let home = duolo_core::process::home_dir();
    if dir.parent().is_none() || same_folder(&home, &dir) {
        return Err(UserError::ProjectTooBroad { path: dir.display().to_string() }.into());
    }
    Ok(dir)
}

/// Removes a quick task's own folder when nothing was written in it. Anything there is the user's: kept.
pub(crate) fn remove_if_empty(dir: &Path) {
    if std::fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_none()) {
        let _ = std::fs::remove_dir(dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::engine_with_repo;
    use crate::TaskOptions;

    #[test]
    fn a_changed_storage_folder_takes_new_tasks_and_leaves_the_others() {
        let (dir, mut engine, project) = engine_with_repo();
        let scratch = engine.scratch_project_in(&dir.path().join("DuoloProjects")).unwrap();
        let before = engine.create_task(&project, "Fix the export").unwrap();
        let big = dir.path().join("big");
        duolo_core::storage::choose(engine.paths(), Some(&big)).unwrap();
        let storage = engine.paths().storage_dir().unwrap();

        let after = engine.create_task(&project, "Fix the import").unwrap();
        let quick = engine.create_task(&scratch, "Sum the invoices").unwrap();
        let folder = |id| engine.state().task(id).unwrap().worktree.clone();
        let (before_dir, after_dir, quick_dir) = (folder(before), folder(after), folder(quick));
        assert!(before_dir.starts_with(engine.paths().worktrees()) && before_dir.is_dir());
        assert!(after_dir.starts_with(storage.join(".wt")) && after_dir.join(".git").exists());
        assert_eq!(quick_dir.parent(), Some(storage.join(SCRATCH_FOLDER).as_path()));

        // Closed as any other: their folders go.
        engine.close_task(quick).unwrap();
        engine.close_task(after).unwrap();
        assert!(!quick_dir.exists() && !after_dir.exists());

        // The drive is gone: said so, and no task is left behind.
        std::fs::remove_dir_all(&big).unwrap();
        std::fs::write(&big, "").unwrap();
        for project in [&project, &scratch] {
            let err = engine.create_task(project, "Fix the import").unwrap_err();
            assert!(matches!(err.downcast_ref(), Some(UserError::StorageUnavailable { .. })), "{err:#}");
        }
        assert_eq!(engine.state().tasks.len(), 1);
    }

    /// The first use of each makes its folder there: said the same way, not as the system's error.
    #[test]
    fn the_projects_duolo_makes_say_when_the_storage_folder_is_gone() {
        let (dir, mut engine, _) = engine_with_repo();
        let gone = dir.path().join("gone");
        std::fs::write(&gone, "").unwrap();
        let parent = gone.join("DuoloProjects");
        for err in [
            engine.scratch_project_in(&parent).unwrap_err(),
            engine.automations_project_in(&parent).unwrap_err(),
            engine.open_bot_in(&parent).unwrap_err(),
        ] {
            assert!(matches!(err.downcast_ref(), Some(UserError::StorageUnavailable { .. })), "{err:#}");
        }
    }

    #[test]
    fn quick_tasks_get_folders_of_their_own_without_git() {
        let (dir, mut engine, _) = engine_with_repo();
        let parent = dir.path().join("DuoloProjects");
        let project = engine.scratch_project_in(&parent).unwrap();
        assert_eq!(engine.scratch_project_in(&parent).unwrap(), project, "made once");
        let root = parent.join(SCRATCH_FOLDER);
        assert!(!root.join(".git").exists(), "never a git repository");

        let a = engine.create_task(&project, "Rename the photos by date").unwrap();
        let b = engine.create_task(&project, "Sum the invoices").unwrap();
        let (ta, tb) = (engine.state().task(a).unwrap().clone(), engine.state().task(b).unwrap().clone());
        assert!(ta.in_place && tb.in_place);
        assert_ne!(ta.worktree, tb.worktree);
        assert_eq!(ta.worktree.parent(), Some(root.as_path()));
        assert!(ta.worktree.file_name().unwrap().to_string_lossy().starts_with(&format!("{a}-rename-the-photos")));
        assert!(ta.worktree.is_dir() && tb.worktree.is_dir());

        // Closing: an empty folder goes, one with the user's files stays.
        std::fs::write(tb.worktree.join("total.csv"), "42").unwrap();
        engine.close_task(a).unwrap();
        engine.close_task(b).unwrap();
        assert!(!ta.worktree.exists());
        assert!(tb.worktree.join("total.csv").exists());

        // A folder of the user's: used as it is (its real path, written plainly), kept when the task closes.
        let mine = dir.path().join("reports");
        std::fs::create_dir(&mine).unwrap();
        let opts = TaskOptions { dir: Some(mine.clone()), ..TaskOptions::default() };
        let c = engine.create_task_with(&project, "Tidy up", &opts).unwrap();
        assert_eq!(engine.state().task(c).unwrap().worktree, duolo_core::paths::real(&mine).unwrap());
        engine.close_task(c).unwrap();
        assert!(mine.is_dir());
    }

    #[test]
    fn empty_folders_go_and_others_stay() {
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("empty");
        let full = dir.path().join("full");
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::create_dir_all(&full).unwrap();
        std::fs::write(full.join("notes.md"), "keep").unwrap();
        remove_if_empty(&empty);
        remove_if_empty(&full);
        assert!(!empty.exists());
        assert!(full.join("notes.md").exists());
    }

    #[test]
    fn the_home_folder_is_too_broad() {
        let home = duolo_core::process::home_dir();
        if home.is_dir() {
            assert!(check_chosen_dir(&home).is_err());
        }
        assert!(check_chosen_dir(Path::new("/definitely/not/here")).is_err());
    }

    #[test]
    fn a_quick_task_is_kept_as_a_project_where_it_is() {
        let (dir, mut engine, project) = engine_with_repo();
        let scratch = engine.scratch_project_in(dir.path()).unwrap();
        let id = engine.create_task_with(&scratch, "Draft a plan", &Default::default()).unwrap();
        let folder = engine.state().task(id).unwrap().worktree.clone();
        std::fs::write(folder.join("plan.md"), "plan\n").unwrap();
        // Only a quick task can be.
        let other = engine.create_task_with(&project, "Fix it", &Default::default()).unwrap();
        assert!(engine.keep_as_project(other, None).is_err());

        let kept = engine.keep_as_project(id, Some("Plans")).unwrap();
        let found = engine.state().project(&kept).unwrap().clone();
        assert_eq!(found.name, "Plans");
        assert!(same_folder(&found.root, &folder));
        let task = engine.state().task(id).unwrap().clone();
        assert_eq!(task.project, kept);
        assert_eq!(task.worktree, folder, "it runs where it did");
        assert!(!engine.owns_folder(&task));
        engine.close_task(id).unwrap();
        assert!(folder.join("plan.md").exists());
    }

    #[test]
    fn quick_tasks_stay_in_their_folder_inside_a_repository() {
        // Projects kept in a repository (dotfiles in the home folder): the scratch project is its own folder still.
        let (_dir, mut engine, project) = engine_with_repo();
        let repo = engine.state().project(&project).unwrap().root.clone();
        let scratch = engine.scratch_project_in(&repo).unwrap();
        assert_ne!(scratch, project);
        assert!(same_folder(&engine.state().project(&scratch).unwrap().root, &repo.join(SCRATCH_FOLDER)));
    }

    #[test]
    fn keeping_a_quick_task_inside_a_repository_keeps_only_its_folder() {
        // Scratch inside a repository (dotfiles in the home folder): the kept project is the task's folder, not it.
        let (_dir, mut engine, project) = engine_with_repo();
        let repo = engine.state().project(&project).unwrap().root.clone();
        let scratch = engine.scratch_project_in(&repo).unwrap();
        let id = engine.create_task_with(&scratch, "Draft a plan", &TaskOptions::default()).unwrap();
        let folder = engine.state().task(id).unwrap().worktree.clone();
        let kept = engine.keep_as_project(id, None).unwrap();
        assert_ne!(kept, project);
        assert!(same_folder(&engine.state().project(&kept).unwrap().root, &folder));
    }

    #[test]
    fn keeping_a_task_run_in_a_project_leaves_that_project_as_it_was() {
        let (dir, mut engine, project) = engine_with_repo();
        let repo = engine.state().project(&project).unwrap().clone();
        let scratch = engine.scratch_project_in(dir.path()).unwrap();
        let opts = TaskOptions { dir: Some(repo.root.clone()), ..TaskOptions::default() };
        let id = engine.create_task_with(&scratch, "Fix the export", &opts).unwrap();
        assert_eq!(engine.keep_as_project(id, None).unwrap(), project, "the task joins it");
        assert_eq!(engine.state().project(&project).unwrap().name, repo.name, "not renamed");
    }
}
