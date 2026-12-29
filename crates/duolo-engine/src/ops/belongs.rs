//! Which project a folder belongs to: the one it is in, or else the one with the repository it is in or is a worktree of,
//! wherever that is. Listing sessions, resuming one and moving over from Orca all ask here, so that they agree.
//!
//! A project's repositories are those of [`crate::project_repos`]: in its folder, and added to it from elsewhere. A
//! listing goes from them to their worktrees ([`Walks`]) and never looks at the folders the sessions name, which can
//! ask for access to protected folders or wait on a network drive; resuming goes from the one folder to its repository
//! ([`Projects::of`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, LazyLock, Mutex};
use std::time::{Duration, Instant};

use anyhow::{ensure, Result};
use duolo_core::{
    paths::{is_within, same_folder},
    UserError,
};

use crate::engine::{repos_in, repos_with};

/// How long a listing waits for a project's folder to open. One that doesn't by then (on a network drive that is away)
/// is left out: its sessions are listed all the same by agents that record their folder, only not as its worktrees'.
const OPEN_WITHIN: Duration = Duration::from_secs(2);
/// How long it waits for one that opened to be looked through (many repositories on a slow disk). After that only the
/// folder itself and the repositories added to it are known.
const WALK_WITHIN: Duration = Duration::from_secs(20);
/// The agents' listings are asked for together: they share one look at each project.
const WALK_AGAIN: Duration = Duration::from_secs(2);

/// A folder and the same folder with links followed, for telling whether a session's folder is inside it without
/// resolving each session's folder.
pub(super) fn both(folder: &Path) -> Vec<PathBuf> {
    let real = folder.canonicalize().ok().filter(|real| real != folder);
    std::iter::once(folder.to_path_buf()).chain(real).collect()
}

/// The home folder and a drive's top are too much to add as a project, also through a link to them. Follows links: not
/// under the engine's lock.
fn too_broad(root: &Path) -> bool {
    let home = both(&duolo_core::process::home_dir());
    both(root).iter().any(|root| root.parent().is_none() || home.iter().any(|home| same_folder(home, root)))
}

pub(super) fn check_not_broad(root: &Path) -> Result<()> {
    ensure!(!too_broad(root), UserError::ProjectTooBroad { path: root.display().to_string() });
    Ok(())
}

/// What to add as the project of `folder`, which is in none: its repository's own checkout, or the worktree when a bare
/// repository has none, or the folder itself in no repository. One too broad for a project (dotfiles kept in the
/// home folder) isn't what the folder is about: the folder itself then too. Runs git.
pub(super) fn project_root(folder: &Path) -> PathBuf {
    let repo = duolo_git::main_checkout(folder).or_else(|| duolo_git::repo_root(folder).ok());
    repo.filter(|repo| !too_broad(repo)).unwrap_or_else(|| folder.to_path_buf())
}

/// The repository a task in `folder` changes: the one it is a worktree of, or its own. One too broad for a project isn't
/// named, as agents are told to trust the repository named: the worktree is then on its own. Runs git.
pub(super) fn repo_changed(folder: &Path) -> Option<PathBuf> {
    repo_unless(folder, too_broad)
}

fn repo_unless(folder: &Path, too_broad: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    match duolo_git::main_checkout(folder) {
        Some(main) if !too_broad(&main) => Some(main),
        Some(_) => Some(folder.to_path_buf()),
        None => duolo_git::is_repo_root(folder).then(|| folder.to_path_buf()),
    }
}

/// A worktree of one of a project's repositories. Its folder may have been deleted.
#[derive(Clone)]
pub(super) struct Tree {
    pub path: PathBuf,
    /// As [`both`].
    pub paths: Vec<PathBuf>,
    repo: Vec<PathBuf>,
}

/// The worktrees of `repos`, by the repositories' own records.
pub(super) fn trees(repos: &[PathBuf]) -> Vec<Tree> {
    let of = |repo: &PathBuf| {
        let places = both(repo);
        duolo_git::linked_worktrees(repo).into_iter().map(move |path| Tree {
            paths: both(&path),
            path,
            repo: places.clone(),
        })
    };
    repos.iter().flat_map(of).collect()
}

/// What is in a project: its folder, when it can be read, with its repositories, and their worktrees.
#[derive(Clone, Default)]
pub(super) struct Walked {
    pub folders: Vec<PathBuf>,
    pub trees: Vec<Tree>,
}

struct Look<T> {
    /// What is known so far; None until the folder opened.
    found: Option<T>,
    /// When it was all looked through; None while it still is.
    finished: Option<Instant>,
}

struct Walk<T> {
    look: Mutex<Look<T>>,
    changed: Condvar,
}

impl<T> Default for Walk<T> {
    fn default() -> Self {
        Self { look: Mutex::new(Look { found: None, finished: None }), changed: Condvar::new() }
    }
}

impl<T: Clone + Default> Walk<T> {
    fn note(&self, found: Option<T>, finished: Option<Instant>) {
        let mut look = self.look.lock().unwrap_or_else(|p| p.into_inner());
        look.found = found.or(look.found.take());
        look.finished = finished;
        self.changed.notify_all();
    }

    /// What was found by `opened` when the folder hasn't opened by then, otherwise by `through`.
    fn wait(&self, opened: Instant, through: Instant) -> T {
        let mut look = self.look.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            let until = if look.found.is_some() { through } else { opened };
            let left = until.saturating_duration_since(Instant::now());
            if look.finished.is_some() || left.is_zero() {
                return look.found.clone().unwrap_or_default();
            }
            look = self.changed.wait_timeout(look, left).unwrap_or_else(|p| p.into_inner()).0;
        }
    }
}

/// A project's folder and the repositories added to it from elsewhere.
type Ground = (PathBuf, Vec<PathBuf>);
/// Looks at one, saying as soon as it opened what is known by then.
type Looking<T> = fn(&Ground, &dyn Fn(T)) -> T;

/// The looks at projects going on or just done, each on its own thread.
pub(super) struct Walks<T> {
    going: Mutex<HashMap<Ground, Arc<Walk<T>>>>,
    /// How long one that opened is waited for.
    within: Duration,
    /// How long one that is done is shared.
    again: Duration,
}

impl Default for Walks<Walked> {
    fn default() -> Self {
        Self { going: Mutex::default(), within: WALK_WITHIN, again: WALK_AGAIN }
    }
}

impl Walks<Walked> {
    /// What is in each of `grounds`, in their order; nothing for one that doesn't open in time. All are looked
    /// through at once, and one still being looked through isn't started again.
    pub fn look(&self, grounds: &[Ground]) -> Vec<Walked> {
        self.look_with(grounds, |(root, extra), opened| {
            // Its own folder may be gone while the repositories added to it are there.
            let root_there = std::fs::read_dir(root).is_ok().then(|| root.clone());
            let folders = |repos: &[PathBuf]| root_there.iter().chain(repos).cloned().collect();
            opened(Walked { folders: folders(extra), trees: Vec::new() });
            let repos = repos_with(root, extra);
            Walked { folders: folders(&repos), trees: trees(&repos) }
        })
    }
}

impl<T: Clone + Default + Send + 'static> Walks<T> {
    fn look_with(&self, grounds: &[Ground], walk: Looking<T>) -> Vec<T> {
        let now = Instant::now();
        let started: Vec<Arc<Walk<T>>> = grounds.iter().map(|ground| self.start(ground, walk)).collect();
        started.into_iter().map(|of| of.wait(now + OPEN_WITHIN, now + self.within)).collect()
    }

    fn start(&self, ground: &Ground, walk: Looking<T>) -> Arc<Walk<T>> {
        let mut walks = self.going.lock().unwrap_or_else(|p| p.into_inner());
        walks.retain(|_, of| {
            let look = of.look.lock().unwrap_or_else(|p| p.into_inner());
            look.finished.is_none_or(|at| at.elapsed() < self.again)
        });
        if let Some(known) = walks.get(ground) {
            return known.clone();
        }
        let new = Arc::new(Walk::default());
        walks.insert(ground.clone(), new.clone());
        let (of, ground) = (new.clone(), ground.clone());
        std::thread::spawn(move || {
            // Also when it panics: whoever waits goes on, and it is looked through again later.
            let look = || walk(&ground, &|found| of.note(Some(found), None));
            let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(look)).ok();
            of.note(found, Some(Instant::now()));
        });
        new
    }
}

/// The checkouts the worktrees `folder` is in were made from, the innermost first: a repository cloned inside a worktree
/// doesn't take what is in it out of the worktree, as a listing goes by the worktree's folder. Doesn't run git.
fn made_from(folder: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    let checkouts = folder.ancestors().filter(|dir| dir.join(".git").exists());
    checkouts.filter_map(duolo_git::main_checkout)
}

/// A project's folder and the repositories added to it, each as [`both`].
#[derive(Clone, Default)]
struct Resolved {
    /// Empty when the folder didn't answer in time.
    root: Vec<PathBuf>,
    extra: Vec<Vec<PathBuf>>,
    /// All of them answered.
    all: bool,
}

/// One on a network drive that is away can take minutes to resolve: no longer than a listing waits for a folder to
/// open, and known by its text then.
fn resolve(grounds: &[Ground]) -> Vec<Resolved> {
    static RESOLVING: LazyLock<Walks<Resolved>> =
        LazyLock::new(|| Walks { going: Mutex::default(), within: OPEN_WITHIN, again: Duration::ZERO });
    RESOLVING.look_with(grounds, |(root, extra), opened| {
        let root = both(root);
        let as_written = extra.iter().map(|repo| vec![repo.clone()]).collect();
        opened(Resolved { root: root.clone(), extra: as_written, all: false });
        Resolved { root, extra: extra.iter().map(|repo| both(repo)).collect(), all: true }
    })
}

struct Root<Id> {
    id: Id,
    root: PathBuf,
    /// As [`both`], resolved once.
    paths: Vec<PathBuf>,
    /// The repositories added from elsewhere, each as [`both`].
    extra: Vec<Vec<PathBuf>>,
    /// As [`Resolved::all`].
    reached: bool,
}

impl<Id> Root<Id> {
    /// The repositories added from elsewhere include the one at `places`, or, with `inside`, one it is in.
    fn has_extra(&self, places: &[PathBuf], inside: bool) -> bool {
        let is = |a: &PathBuf, b: &PathBuf| if inside { is_within(a, b) } else { same_folder(a, b) };
        self.extra.iter().flatten().any(|extra| places.iter().any(|place| is(place, extra)))
    }
}

/// Projects by their folders.
pub(super) struct Projects<Id>(Vec<Root<Id>>);

impl<Id: PartialEq> Projects<Id> {
    /// Projects with their folder and the repositories added from elsewhere. Resolves the folders: not under the
    /// engine's lock.
    pub fn new(projects: impl IntoIterator<Item = (Id, PathBuf, Vec<PathBuf>)>) -> Self {
        Self::resolved_by(projects, resolve)
    }

    fn resolved_by(
        projects: impl IntoIterator<Item = (Id, PathBuf, Vec<PathBuf>)>,
        resolve: impl Fn(&[Ground]) -> Vec<Resolved>,
    ) -> Self {
        let (ids, grounds): (Vec<Id>, Vec<Ground>) =
            projects.into_iter().map(|(id, root, extra)| (id, (root, extra))).unzip();
        let resolved = resolve(&grounds);
        let root = |((id, (root, extra)), found): ((Id, Ground), Resolved)| match found.root.is_empty() {
            true => Root {
                id,
                paths: vec![root.clone()],
                root,
                extra: extra.into_iter().map(|repo| vec![repo]).collect(),
                reached: false,
            },
            false => Root { id, root, paths: found.root, extra: found.extra, reached: found.all },
        };
        Self(ids.into_iter().zip(grounds).zip(resolved).map(root).collect())
    }

    /// The folder of project `id` and the repositories added to it, by their real paths too.
    pub fn grounds(&self, id: &Id) -> impl Iterator<Item = &PathBuf> {
        self.0.iter().find(|p| &p.id == id).into_iter().flat_map(|p| p.paths.iter().chain(p.extra.iter().flatten()))
    }

    /// The folders of project `id` answered: they can be looked at without waiting for a drive that is away.
    pub fn reached(&self, id: &Id) -> bool {
        self.0.iter().any(|p| &p.id == id && p.reached)
    }

    /// The project whose folder is `root`, by its real path too: one may have been added through a link.
    pub fn at(&self, root: &Path) -> Option<&Id> {
        let root = both(root);
        let found = self.0.iter().find(|p| p.paths.iter().any(|a| root.iter().any(|b| same_folder(a, b))));
        found.map(|p| &p.id)
    }

    /// Whether `folder` is the folder of project `id`, by its real path too.
    pub fn is_root(&self, id: &Id, folder: &Path) -> bool {
        self.at(folder).is_some_and(|at| at == id)
    }

    /// The deepest project one of `places` is in, and its folder as it matched (the real one of a linked folder).
    pub fn holding(&self, places: &[PathBuf]) -> Option<(&Id, &Path)> {
        let matched = |p: &'_ Root<Id>| p.paths.iter().position(|path| places.iter().any(|f| is_within(f, path)));
        let found = self.0.iter().filter_map(|p| Some((p, matched(p)?)));
        found.max_by_key(|(p, _)| p.root.components().count()).map(|(p, at)| (&p.id, p.paths[at].as_path()))
    }

    /// The project one of `places` is in, or in a repository of from elsewhere.
    pub fn containing(&self, places: &[PathBuf]) -> Option<&Id> {
        let extra = || self.0.iter().find(|p| p.has_extra(places, true)).map(|p| &p.id);
        self.holding(places).map(|(id, _)| id).or_else(extra)
    }

    /// The project a worktree belongs to: the one it is in, or else the one its repository is in.
    pub fn of_tree(&self, tree: &Tree) -> Option<&Id> {
        self.containing(&tree.paths).or_else(|| self.containing(&tree.repo))
    }

    /// The project `folder` belongs to. Looks at the folder, and at the project's for the repository of a worktree.
    pub fn of(&self, folder: &Path) -> Option<&Id> {
        let of_worktree = |main: PathBuf| {
            let main = both(&main);
            self.containing(&main).filter(|id| self.has_repo(id, &main))
        };
        self.containing(&both(folder)).or_else(|| made_from(folder).find_map(of_worktree))
    }

    /// Whether `folder` belongs to the project `id`, whichever other projects there are.
    pub fn holds(&self, id: &Id, folder: &Path) -> bool {
        let Some(project) = self.0.iter().find(|p| &p.id == id) else { return false };
        let within = |places: &[PathBuf]| {
            let root = project.paths.iter().any(|root| places.iter().any(|place| is_within(place, root)));
            root || project.has_extra(places, true)
        };
        within(&both(folder))
            || made_from(folder).any(|main| {
                let main = both(&main);
                within(&main) && self.has_repo(id, &main)
            })
    }

    fn has_repo(&self, id: &Id, repo: &[PathBuf]) -> bool {
        let inside =
            |root: &Path| repos_in(root).iter().flat_map(|r| both(r)).any(|a| repo.iter().any(|b| same_folder(&a, b)));
        self.0.iter().any(|p| &p.id == id && (p.has_extra(repo, false) || inside(&p.root)))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// A listing (from the repositories to their worktrees) and resuming (from a folder to its repository) must
    /// name the same project.
    #[test]
    fn both_ways_name_the_same_project() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| duolo_core::paths::real(dir.path()).unwrap().join(name);
        let repo = |name: &str| {
            fs::create_dir_all(at(name)).unwrap();
            duolo_git::init_repo(&at(name)).unwrap();
        };
        let tree = |of: &str, name: &str| {
            let base = duolo_git::current_branch(&at(of)).unwrap();
            duolo_git::add_worktree(&at(of), &at(name), &name.replace('/', "-"), &base).unwrap();
        };
        // `work` is no repository but has some, one a project of its own; `deep` is further down than any is looked for.
        for name in ["work/shop", "work/api", "work/a/b/c/deep", "alone"] {
            repo(name);
        }
        for (of, name) in [
            ("work/shop", "trees/shop"),
            ("work/api", "trees/api"),
            ("work/a/b/c/deep", "trees/deep"),
            ("alone", "trees/alone"),
            ("alone", "work/alone-too"),
        ] {
            tree(of, name);
        }
        // One added to `work` from elsewhere.
        repo("far");
        tree("far", "trees/far");
        let projects = Projects::new([("work", at("work"), vec![at("far")]), ("api", at("work/api"), vec![])]);
        let expected = [
            ("trees/shop", Some("work")),
            ("trees/api", Some("api")),
            ("trees/far", Some("work")),
            ("trees/deep", None),
            ("trees/alone", None),
        ];
        let grounds = [(at("work"), vec![at("far")]), (at("work/api"), vec![])];
        let listed: Vec<Tree> = Walks::default().look(&grounds).into_iter().flat_map(|walked| walked.trees).collect();
        for (name, project) in expected {
            assert_eq!(projects.of(&at(name)).copied(), project, "{name}");
            let found = listed.iter().find(|tree| same_folder(&tree.path, &at(name)));
            assert_eq!(found.and_then(|tree| projects.of_tree(tree)).copied(), project, "{name}, listed");
            let in_work = matches!(name, "trees/shop" | "trees/api" | "trees/far");
            assert_eq!(projects.holds(&"work", &at(name)), in_work, "{name}");
        }
        // Where a worktree is counts before whose it is.
        assert_eq!(projects.of(&at("work/alone-too")), Some(&"work"));
        assert_eq!(projects.of(&at("far")), Some(&"work"));
        assert!(projects.holds(&"work", &at("far")) && !projects.holds(&"api", &at("far")));
        assert_eq!(projects.at(&at("work/api")), Some(&"api"));
        assert_eq!(projects.at(&at("work/shop")), None);
        assert_eq!(project_root(&at("trees/alone")), at("alone"));

        // A repository inside a worktree: in the worktree's project, unless it is one's own.
        repo("trees/shop/vendor/lib");
        let tool = at("trees/shop/vendor/lib/src");
        fs::create_dir_all(&tool).unwrap();
        assert_eq!(projects.of(&tool), Some(&"work"));
        assert!(projects.holds(&"work", &tool) && !projects.holds(&"api", &tool));
        tree("work/api", "trees/shop/vendor/api");
        assert_eq!(projects.of(&at("trees/shop/vendor/api")), Some(&"api"), "the innermost worktree counts first");
        repo("trees/deep/vendor/lib");
        assert_eq!(projects.of(&at("trees/deep/vendor/lib")), None);
    }

    #[test]
    fn a_worktree_of_a_bare_repository_is_its_own_project() {
        let dir = tempfile::tempdir().unwrap();
        let root = duolo_core::paths::real(dir.path()).unwrap();
        fs::create_dir_all(root.join("shop")).unwrap();
        duolo_git::init_repo(&root.join("shop")).unwrap();
        let git = |at: &Path, args: &[&str]| {
            let done = std::process::Command::new("git").args(args).current_dir(at).output().unwrap();
            assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
        };
        git(&root, &["clone", "-q", "--bare", "shop", "proj/.git"]);
        git(&root.join("proj"), &["worktree", "add", "-q", "-b", "one", "main2"]);
        git(&root.join("proj"), &["worktree", "add", "-q", "-b", "two", "../away"]);
        assert_eq!(project_root(&root.join("proj/main2")), root.join("proj/main2"));
        // The folder around a bare repository holds what is in it, by the folder alone.
        let projects = Projects::new([(1, root.join("proj"), vec![])]);
        assert_eq!(projects.of(&root.join("proj/main2")), Some(&1));
        assert_eq!(projects.of(&root.join("away")), None);
        assert!(trees(&repos_in(&root.join("proj"))).is_empty());
    }

    /// A project on a network drive that is away doesn't hold up the list and isn't looked at again meanwhile; a slow
    /// one that opened is waited for.
    #[test]
    fn a_project_that_does_not_open_is_left_out() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static LOOKS: AtomicUsize = AtomicUsize::new(0);
        let walk: Looking<Walked> = |(root, _), opened| {
            LOOKS.fetch_add(1, Ordering::SeqCst);
            let found = |folders: usize| Walked { folders: vec![root.clone(); folders], trees: vec![] };
            if root.ends_with("away") {
                std::thread::sleep(OPEN_WITHIN * 4);
            }
            opened(found(1));
            if root.ends_with("slow") {
                std::thread::sleep(OPEN_WITHIN + Duration::from_millis(500));
            }
            found(2)
        };
        let walks = Walks::default();
        let grounds = ["/away", "/here", "/slow"].map(|root| (PathBuf::from(root), vec![]));
        let started = Instant::now();
        // As when each agent's sessions are asked for at once.
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    let found = walks.look_with(&grounds, walk);
                    assert_eq!(found.iter().map(|f| f.folders.len()).collect::<Vec<_>>(), [0, 2, 2]);
                });
            }
        });
        assert!(started.elapsed() < OPEN_WITHIN * 3, "{:?}", started.elapsed());
        assert_eq!(LOOKS.load(Ordering::SeqCst), 3);

        // Cut short, what was known when it opened stays.
        let half = Walk::default();
        half.note(Some(Walked { folders: vec!["/slow".into()], trees: vec![] }), None);
        assert_eq!(half.wait(Instant::now(), Instant::now() + Duration::from_millis(50)).folders.len(), 1);
    }

    /// A project whose folder doesn't answer is known as written, and the others in full.
    #[test]
    fn a_project_that_does_not_resolve_holds_up_no_other() {
        let look: Looking<Resolved> = |(root, _), _| {
            if root.ends_with("away") {
                std::thread::sleep(OPEN_WITHIN * 4);
            }
            Resolved {
                root: vec![root.clone(), Path::new("/real").join(root.file_name().unwrap())],
                extra: vec![],
                all: true,
            }
        };
        let walks = Walks { going: Mutex::default(), within: OPEN_WITHIN, again: Duration::ZERO };
        let started = Instant::now();
        let grounds =
            ["/links/away", "/links/here"].map(|root| (root, PathBuf::from(root), vec![PathBuf::from("/far")]));
        let projects = Projects::resolved_by(grounds, |grounds| walks.look_with(grounds, look));
        assert!(started.elapsed() < OPEN_WITHIN * 3, "{:?}", started.elapsed());
        let of = |folder: &str| projects.containing(&[folder.into()]).copied();
        assert_eq!(of("/real/here/src"), Some("/links/here"));
        assert_eq!((of("/links/away/src"), of("/real/away/src")), (Some("/links/away"), None));
        assert_eq!(of("/far/src"), Some("/links/away"), "the repositories added to it are known too");
        assert!(projects.reached(&"/links/here") && !projects.reached(&"/links/away"));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_folder_too_broad_is_too_broad() {
        let dir = tempfile::tempdir().unwrap();
        let link = |name: &str, to: &Path| {
            std::os::unix::fs::symlink(to, dir.path().join(name)).unwrap();
            dir.path().join(name)
        };
        assert!(too_broad(&link("drive", Path::new("/"))));
        assert!(too_broad(&link("home", &duolo_core::process::home_dir())));
        assert!(!too_broad(&link("other", dir.path())));
    }

    #[test]
    fn a_repository_too_broad_is_not_the_project() {
        let home = duolo_core::process::home_dir();
        assert!(too_broad(&home) && check_not_broad(&home).is_err());
        assert!(!too_broad(&home.join("notes")));

        // Nor is it named as what a task in a worktree of it changes: agents would be told to trust all of it.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (dotfiles, tree) = (root.join("home"), root.join("trees/dot"));
        std::fs::create_dir_all(&dotfiles).unwrap();
        duolo_git::init_repo(&dotfiles).unwrap();
        duolo_git::add_worktree(&dotfiles, &tree, "dot", &duolo_git::current_branch(&dotfiles).unwrap()).unwrap();
        assert_eq!(repo_unless(&tree, |_| false), Some(dotfiles.clone()));
        assert_eq!(repo_unless(&tree, |repo| same_folder(repo, &dotfiles)), Some(tree));
    }
}
