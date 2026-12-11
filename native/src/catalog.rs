use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

/// How far one catalog scan may look before it gives up with an error rather than spinning on (a project
/// folder named wrongly, such as a whole drive)
#[derive(Clone, Copy, Debug)]
pub struct Budget {
    pub folders: usize,
    pub time: Duration,
}

impl Default for Budget {
    fn default() -> Self {
        Self { folders: 100_000, time: Duration::from_secs(30) }
    }
}

/// The folders a scan has read so far, for the storybook's progress line
pub type Progress = Arc<AtomicUsize>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoryEntry {
    pub file: PathBuf,
    pub place: String,
    pub key: String,
    pub category: String,
    pub name: String,
}

pub struct Catalog {
    pub entries: Vec<StoryEntry>,
    /// The stories by storybook ([`group`]): None while they are being sorted, with no storybook file in the project and
    /// with `R_INTERFACE_STORYBOOK_GROUPS=0`, when the list is by folder alone
    pub groups: Option<Groups>,
    pub loading: bool,
    /// The stories are listed and being sorted into their storybooks
    pub grouping: bool,
    pub error: Option<String>,
    pub revision: u64,
    /// Folders read by the scan in flight
    pub folders: Progress,
    receiver: mpsc::Receiver<Found>,
}

/// What a catalog's scan sends, in this order
enum Found {
    /// The stories, and whether their storybooks follow
    Stories(Vec<StoryEntry>, bool),
    Groups(Groups),
    Failed(String),
}

/// How long the list waits for the stories' storybooks before it lists them by folder, and sorts them once they come
const GROUPING_GRACE: Duration = Duration::from_secs(2);

/// How long the storybooks of one place may run their scripts before they are stopped
const GROUPING_LIMIT: Duration = Duration::from_secs(20);

/// Whether the story list sorts stories into storybooks: on unless `R_INTERFACE_STORYBOOK_GROUPS=0`, which lists them by folder
/// alone, as before
pub fn grouping_enabled() -> bool {
    std::env::var("R_INTERFACE_STORYBOOK_GROUPS").as_deref() != Ok("0")
}

impl Catalog {
    /// Scans the project for stories on a thread of its own. With `storybooks` (the options a story of the project opens
    /// with) and a storybook file in the project, the stories are then sorted into their storybooks, a place at a time,
    /// by the rule a story's mount follows (runtime.rs storybook_index).
    pub fn load(project: PathBuf, roots: Option<String>, storybooks: Option<crate::runtime::RuntimeOptions>) -> Self {
        let (sender, receiver) = mpsc::channel();
        let folders = Progress::default();
        let progress = folders.clone();
        thread::spawn(move || {
            let started = Instant::now();
            let scanned = match scan_project(&project, roots.as_deref(), Budget::default(), &progress) {
                Ok(scanned) => scanned,
                Err(error) => {
                    eprintln!("r-interface: storybook: {error}");
                    let _ = sender.send(Found::Failed(error));
                    return;
                }
            };
            eprintln!(
                "r-interface: storybook: {} stories in {} ({} folders, {:.1} s)",
                scanned.entries.len(),
                project.display(),
                progress.load(Ordering::Relaxed),
                started.elapsed().as_secs_f64()
            );
            let options = storybooks.filter(|_| grouping_enabled() && scanned.storybooks > 0 && !scanned.entries.is_empty());
            let Some(options) = options else {
                let _ = sender.send(Found::Stories(scanned.entries, false));
                return;
            };
            // (a thread of its own, with an engine thread's stack, so the stories are listed by folder once the grace is
            // over)
            let (sorted_sender, sorted) = mpsc::channel();
            let entries = scanned.entries.clone();
            // (the storybooks' files are the paths the project mounts, canonical)
            let base = crate::paths::canonical_path(&project).unwrap_or_else(|_| project.clone());
            let sorting = thread::Builder::new().name("r-interface-storybooks".into()).stack_size(64 * 1024 * 1024).spawn(move || {
                let started = Instant::now();
                let groups = group(&base, &entries, |stories| {
                    let mut options = options.clone();
                    options.story = stories[0].clone();
                    // (the same storybooks on any device: edit mode)
                    options.device = crate::StoryDevice::default();
                    crate::runtime::storybook_index(&options, stories, GROUPING_LIMIT)
                });
                eprintln!(
                    "r-interface: storybook: {} storybooks hold {} of {} stories ({:.1} s)",
                    groups.storybooks.len(),
                    groups.owner.iter().filter(|owner| owner.is_some()).count(),
                    entries.len(),
                    started.elapsed().as_secs_f64()
                );
                for problem in &groups.problems {
                    eprintln!("r-interface: storybook: {problem}");
                }
                let _ = sorted_sender.send(groups);
            });
            if sorting.is_err() {
                let _ = sender.send(Found::Stories(scanned.entries, false));
                return;
            }
            let count = scanned.entries.len();
            let groups = sorted.recv_timeout(GROUPING_GRACE).ok();
            let _ = sender.send(Found::Stories(scanned.entries, true));
            let groups = groups.or_else(|| sorted.recv().ok());
            let groups = groups.unwrap_or_else(|| Groups {
                owner: vec![None; count],
                problems: vec!["Sorting the stories into storybooks stopped unexpectedly".into()],
                ..Groups::default()
            });
            let _ = sender.send(Found::Groups(groups));
        });
        Self {
            entries: Vec::new(),
            groups: None,
            loading: true,
            grouping: false,
            error: None,
            revision: 0,
            folders,
            receiver,
        }
    }

    /// No stories and no scan (the storybook in app mode lists none)
    pub fn none() -> Self {
        let (_, receiver) = mpsc::channel();
        Self { entries: Vec::new(), groups: None, loading: false, grouping: false, error: None, revision: 0, folders: Progress::default(), receiver }
    }

    pub fn poll(&mut self) {
        loop {
            match self.receiver.try_recv() {
                Ok(Found::Stories(entries, grouping)) => {
                    self.entries = entries;
                    self.grouping = grouping;
                    self.loading = false;
                    self.revision = self.revision.wrapping_add(1);
                }
                Ok(Found::Groups(groups)) => {
                    // (for the entries they were sorted from)
                    if groups.owner.len() == self.entries.len() {
                        self.groups = Some(groups);
                    }
                    self.grouping = false;
                    self.revision = self.revision.wrapping_add(1);
                }
                Ok(Found::Failed(error)) => {
                    self.error = Some(error);
                    self.loading = false;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    if self.loading {
                        self.error = Some("Story discovery stopped unexpectedly".into());
                    }
                    self.loading = false;
                    self.grouping = false;
                    return;
                }
                Err(mpsc::TryRecvError::Empty) => return,
            }
        }
    }
}

/// A storybook of the project, in the story list ([`Groups`])
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Storybook {
    pub file: PathBuf,
    /// Its file's path from the project, `/`-separated
    pub key: String,
    /// Its `name`, else its module's name without `.storybook` (an `init.storybook.luau` is its folder's module)
    pub name: String,
    /// The places it was found in
    pub places: Vec<String>,
    /// Why it holds no story, when it failed to load
    pub problem: Option<String>,
}

/// The project's storybooks and the stories each holds ([`group`])
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Groups {
    /// Every storybook once (a storybook found in two places is one), by name
    pub storybooks: Vec<Storybook>,
    /// For each entry, the storybook that holds it (an index in `storybooks`), None for a story without one
    pub owner: Vec<Option<usize>>,
    /// A place whose storybooks could not be read, and why (its stories are listed without a storybook)
    pub problems: Vec<String>,
}

/// The name the list gives a storybook without a `name`: its module's name without `.storybook`, as UI Labs and Flipbook
/// show it, but an `init.storybook.luau` (a module "init.storybook" beside the stories it holds) by its folder's name
pub fn storybook_name(file: &Path) -> String {
    let stem = file.file_name().unwrap_or_default().to_string_lossy();
    let stem = stem.trim_end_matches(".luau").trim_end_matches(".lua").trim_end_matches(".storybook");
    if stem.eq_ignore_ascii_case("init")
        && let Some(folder) = file.parent().and_then(Path::file_name)
    {
        return folder.to_string_lossy().into_owned();
    }
    stem.to_string()
}

/// The entries sorted into their storybooks: `index` finds, for the stories of one place, the place's storybooks and
/// the one that holds each story (runtime.rs storybook_index). Places are asked in the order their first story comes;
/// a storybook found in several places is one storybook, and a story keeps the storybook its own place gave it.
pub fn group(project: &Path, entries: &[StoryEntry], mut index: impl FnMut(&[PathBuf]) -> Result<crate::engine::story::StorybookIndex, String>) -> Groups {
    let mut places: Vec<(&str, Vec<usize>)> = Vec::new();
    for (at, entry) in entries.iter().enumerate() {
        match places.iter_mut().find(|(place, _)| *place == entry.place) {
            Some((_, stories)) => stories.push(at),
            None => places.push((&entry.place, vec![at])),
        }
    }
    let file_key = |file: &Path| file.to_string_lossy().replace('\\', "/").to_lowercase();
    let mut storybooks: Vec<Storybook> = Vec::new();
    let mut by_file: HashMap<String, usize> = HashMap::new();
    let mut owner = vec![None; entries.len()];
    let mut problems = Vec::new();
    for (place, stories) in places {
        let files: Vec<PathBuf> = stories.iter().map(|&at| entries[at].file.clone()).collect();
        let found = match index(&files) {
            Ok(found) => found,
            Err(error) => {
                problems.push(format!("The storybooks of {place} could not be read: {error}"));
                continue;
            }
        };
        // (the place's storybooks in this list)
        let mut ours = Vec::with_capacity(found.storybooks.len());
        for storybook in found.storybooks {
            let at = *by_file.entry(file_key(&storybook.file)).or_insert_with(|| {
                let file = storybook.file.clone();
                let key = file.strip_prefix(project).unwrap_or(&file).to_string_lossy().replace('\\', "/");
                let name = storybook.name.clone().filter(|name| !name.trim().is_empty()).unwrap_or_else(|| storybook_name(&file));
                storybooks.push(Storybook { file, key, name, places: Vec::new(), problem: None });
                storybooks.len() - 1
            });
            let listed = &mut storybooks[at];
            if !listed.places.iter().any(|known| known == place) {
                listed.places.push(place.to_string());
            }
            // (a storybook that loads in one place holds that place's stories; the first problem is the one shown)
            if listed.problem.is_none() {
                listed.problem = storybook.problem;
            }
            ours.push(at);
        }
        for (story, holder) in stories.iter().zip(found.owners) {
            owner[*story] = holder.and_then(|holder| ours.get(holder).copied());
        }
    }
    // By name, then path
    let mut order: Vec<usize> = (0..storybooks.len()).collect();
    order.sort_by(|&a, &b| {
        let (a, b) = (&storybooks[a], &storybooks[b]);
        a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.key.to_lowercase().cmp(&b.key.to_lowercase()))
    });
    let mut moved = vec![0; storybooks.len()];
    for (new, &old) in order.iter().enumerate() {
        moved[old] = new;
    }
    let mut slots: Vec<Option<Storybook>> = storybooks.into_iter().map(Some).collect();
    let storybooks = order.iter().map(|&old| slots[old].take().expect("each storybook once")).collect();
    let owner = owner.into_iter().map(|holder| holder.map(|old: usize| moved[old])).collect();
    Groups { storybooks, owner, problems }
}

// The desktop viewer's story list (app.rs)
#[cfg(feature = "desktop")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CatalogRow {
    /// A storybook's heading, or the heading of the stories without one: an index in [`CatalogView::groups`]
    Group(usize),
    Category(usize),
    Story(usize),
}

/// What the stories that belong to no storybook are listed under
pub const LOOSE_GROUP: &str = "Without a storybook";

/// A heading of the list by storybook ([`CatalogRow::Group`])
#[cfg(feature = "desktop")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GroupRow {
    /// The storybook (an index in [`Groups::storybooks`]); None for the stories without one
    pub storybook: Option<usize>,
    /// What its open state is kept by: the storybook's path from the project, empty for the stories without one
    pub key: String,
    /// The stories it shows (the matches while searching)
    pub stories: usize,
    pub open: bool,
}

#[cfg(feature = "desktop")]
#[derive(Default)]
pub(crate) struct CatalogView {
    revision: Option<u64>,
    search: String,
    place: String,
    searchable: Vec<String>,
    /// The entries folder by folder: a folder's own stories, then its subfolders' (sorted by path alone, a subfolder's
    /// stories would come between a folder's and head it a second time)
    order: Vec<usize>,
    /// The groups closed (by [`GroupRow::key`]), kept while the app runs, over a new look for stories too
    collapsed: HashSet<String>,
    /// The groups closed during the search in progress: a search opens every group with a match, so it finds stories
    /// in closed groups
    collapsed_in_search: HashSet<String>,
    /// A group opened or closed since the rows were built
    stale: bool,
    pub rows: Vec<CatalogRow>,
    pub groups: Vec<GroupRow>,
    pub story_count: usize,
}

#[cfg(feature = "desktop")]
impl CatalogView {
    /// A view for a new look for stories: the groups stay open or closed as they were
    pub fn reload(&mut self) {
        *self = Self { collapsed: std::mem::take(&mut self.collapsed), ..Self::default() };
    }

    /// Opens or closes the group of `group` (an index in [`Self::groups`]); during a search, for that search alone
    pub fn toggle(&mut self, group: usize) {
        let Some(group) = self.groups.get(group) else { return };
        let closed = if self.search.is_empty() { &mut self.collapsed } else { &mut self.collapsed_in_search };
        if !closed.remove(&group.key) {
            closed.insert(group.key.clone());
        }
        self.stale = true;
    }

    /// Opens the group that holds `entry` (an index in the entries), so the story just opened can be shown
    pub fn reveal(&mut self, groups: Option<&Groups>, entry: usize) {
        let Some(groups) = groups.filter(|groups| grouped(groups, groups.owner.len())) else { return };
        let Some(holder) = groups.owner.get(entry) else { return };
        let key = group_key(groups, *holder);
        let opened = self.collapsed.remove(key) | self.collapsed_in_search.remove(key);
        self.stale |= opened;
    }

    /// An unchanged catalog/filter takes no scan or string allocation on a display frame.
    pub fn update(&mut self, entries: &[StoryEntry], groups: Option<&Groups>, revision: u64, search: &str, place: &str) -> bool {
        if !self.stale && self.revision == Some(revision) && self.search == search && self.place == place {
            return false;
        }
        if self.revision != Some(revision) {
            self.searchable = entries.iter().map(|entry| entry.key.to_lowercase()).collect();
            let folders: Vec<String> = entries.iter().map(|entry| entry.category.to_lowercase()).collect();
            self.order = (0..entries.len()).collect();
            self.order.sort_by(|&a, &b| folders[a].cmp(&folders[b]).then_with(|| self.searchable[a].cmp(&self.searchable[b])));
        }
        if self.search != search {
            self.collapsed_in_search.clear();
        }
        self.stale = false;
        self.rows.clear();
        self.groups.clear();
        self.story_count = 0;
        let query = search.to_lowercase();
        let shown = |index: usize| (place == "all" || place == entries[index].place) && self.searchable[index].contains(&query);
        match groups.filter(|groups| grouped(groups, entries.len())) {
            // By folder alone: no storybook in the project, or not sorted into them (yet)
            None => {
                let stories: Vec<usize> = self.order.iter().copied().filter(|&index| shown(index)).collect();
                self.story_count = stories.len();
                push_folders(&mut self.rows, entries, &stories);
            }
            Some(groups) => {
                // Each storybook's stories, then the stories without one, folder by folder in each
                let loose = groups.storybooks.len();
                let mut held: Vec<Vec<usize>> = vec![Vec::new(); loose + 1];
                for &index in &self.order {
                    if shown(index) {
                        held[groups.owner[index].unwrap_or(loose)].push(index);
                    }
                }
                for (at, stories) in held.iter().enumerate() {
                    let storybook = (at < loose).then_some(at);
                    // A storybook that holds no story is listed (without a search, in a place it was found in); a group
                    // without a match, or no story without a storybook, is not
                    if stories.is_empty() {
                        let Some(storybook) = storybook else { continue };
                        if !query.is_empty() || (place != "all" && !groups.storybooks[storybook].places.iter().any(|known| known == place)) {
                            continue;
                        }
                    }
                    let key = group_key(groups, storybook).to_string();
                    let closed = if query.is_empty() { &self.collapsed } else { &self.collapsed_in_search };
                    let open = !closed.contains(&key);
                    self.groups.push(GroupRow { storybook, key, stories: stories.len(), open });
                    self.rows.push(CatalogRow::Group(self.groups.len() - 1));
                    self.story_count += stories.len();
                    if open {
                        push_folders(&mut self.rows, entries, stories);
                    }
                }
            }
        }
        self.revision = Some(revision);
        self.search.clear();
        self.search.push_str(search);
        self.place.clear();
        self.place.push_str(place);
        true
    }
}

/// Whether the list is by storybook: the project has one, and they were sorted for these entries
#[cfg(feature = "desktop")]
fn grouped(groups: &Groups, entries: usize) -> bool {
    !groups.storybooks.is_empty() && groups.owner.len() == entries
}

/// [`GroupRow::key`]
#[cfg(feature = "desktop")]
fn group_key(groups: &Groups, storybook: Option<usize>) -> &str {
    storybook.and_then(|storybook| groups.storybooks.get(storybook)).map_or("", |storybook| storybook.key.as_str())
}

/// `stories` (in folder order) as rows: each folder's heading, then its stories
#[cfg(feature = "desktop")]
fn push_folders(rows: &mut Vec<CatalogRow>, entries: &[StoryEntry], stories: &[usize]) {
    let mut category = None;
    for &index in stories {
        let entry = &entries[index];
        if category != Some(&entry.category) {
            rows.push(CatalogRow::Category(index));
            category = Some(&entry.category);
        }
        rows.push(CatalogRow::Story(index));
    }
}

pub fn scan(project: &Path, roots: Option<&str>) -> Result<Vec<StoryEntry>, String> {
    scan_within(project, roots, Budget::default(), &Progress::default())
}

/// [`scan`], giving up with an error once it has read `budget.folders` folders or spent `budget.time`
pub fn scan_within(project: &Path, roots: Option<&str>, budget: Budget, progress: &Progress) -> Result<Vec<StoryEntry>, String> {
    scan_project(project, roots, budget, progress).map(|scanned| scanned.entries)
}

/// What [`scan_project`] found
pub struct Scanned {
    pub entries: Vec<StoryEntry>,
    /// The `*.storybook.luau` / `.lua` files among them (the stories are sorted into storybooks only when there are any)
    pub storybooks: usize,
}

/// [`scan_within`], counting the storybook files too
pub fn scan_project(project: &Path, roots: Option<&str>, budget: Budget, progress: &Progress) -> Result<Scanned, String> {
    // Explicit roots belong to the project's default place; else every root of every place (src/places.rs)
    let roots: Vec<(PathBuf, String)> = match roots {
        Some(roots) => {
            let place = crate::places::places(project).swap_remove(0).name;
            roots.split(';').filter(|root| !root.is_empty()).map(|root| (PathBuf::from(root), place.clone())).collect()
        }
        None => crate::places::roots(project),
    };
    let mut files = BTreeMap::new();
    let mut walk = Walk { budget, progress, started: Instant::now(), files: &mut files, storybooks: HashSet::new(), stopped: None };
    for (root, place) in roots {
        if root.exists() {
            walk.directory(&root, &root, &place)?;
        }
    }
    let storybooks = walk.storybooks.len();
    let mut entries: Vec<_> = files
        .into_iter()
        .map(|(file, place)| {
            let key = file
                .strip_prefix(project)
                .unwrap_or(&file)
                .to_string_lossy()
                .replace('\\', "/");
            let name = file
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .trim_end_matches(".luau")
                .trim_end_matches(".lua")
                .trim_end_matches(".story")
                .to_string();
            let category = key
                .rsplit_once('/')
                .map(|(dir, _)| dir.to_owned())
                .unwrap_or_else(|| place.clone());
            StoryEntry {
                file,
                place,
                key,
                name,
                category,
            }
        })
        .collect();
    entries.sort_by(|left, right| left.key.to_lowercase().cmp(&right.key.to_lowercase()));
    Ok(Scanned { entries, storybooks })
}

struct Walk<'a> {
    budget: Budget,
    progress: &'a Progress,
    started: Instant,
    files: &'a mut BTreeMap<PathBuf, String>,
    storybooks: HashSet<PathBuf>,
    /// Set once the budget runs out: the whole scan stops with this error
    stopped: Option<String>,
}

impl Walk<'_> {
    fn directory(&mut self, root: &Path, directory: &Path, place: &str) -> Result<(), String> {
        let read = self.progress.fetch_add(1, Ordering::Relaxed) + 1;
        if read > self.budget.folders || self.started.elapsed() > self.budget.time {
            let error = format!(
                "Stopped looking for stories after {read} folders and {:.0} s under {}. Is that the project folder? Open the folder that holds your stories or its default.project.json (r-interface <project folder>)",
                self.started.elapsed().as_secs_f64(),
                root.display()
            );
            self.stopped = Some(error.clone());
            return Err(error);
        }
        for entry in fs::read_dir(directory).map_err(|error| format!("{}: {error}", directory.display()))? {
            let entry = entry.map_err(|error| error.to_string())?;
            let kind = entry.file_type().map_err(|error| error.to_string())?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if kind.is_dir() {
                // Dot folders (.git, editor and tool state) and node_modules hold no stories, as `r-interface stories` skips them
                // in a Rojo project
                if name.starts_with('.') || name == "node_modules" {
                    continue;
                }
                // An unreadable subdirectory holds no story we could load anyway; skipping it keeps the rest
                // of the catalog (Windows cannot open synced folders whose names end in "." by path). Running out of
                // budget stops the whole scan.
                let _ = self.directory(root, &entry.path(), place);
                if let Some(error) = &self.stopped {
                    return Err(error.clone());
                }
            } else if kind.is_file() && (name.ends_with(".story.luau") || name.ends_with(".story.lua")) {
                self.files.entry(entry.path()).or_insert_with(|| place.to_string());
            } else if kind.is_file() && (name.ends_with(".storybook.luau") || name.ends_with(".storybook.lua")) {
                self.storybooks.insert(entry.path());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn story(place: &str, category: &str, name: &str) -> StoryEntry {
        let key = format!("{category}/{name}.story.luau");
        StoryEntry {
            file: PathBuf::from(&key),
            place: place.into(),
            key,
            category: category.into(),
            name: name.into(),
        }
    }

    /// A folder's own stories come before its subfolders', so it is headed once
    #[cfg(feature = "desktop")]
    #[test]
    fn a_folder_is_listed_whole_before_its_subfolders() {
        let entries = vec![
            story("game", "ui/Debug", "Combat"),
            story("game", "ui/Debug/Sandbox", "Units"),
            story("game", "ui/Debug", "Viewer"),
        ];
        let mut view = CatalogView::default();
        view.update(&entries, None, 1, "", "all");
        assert_eq!(
            view.rows,
            [CatalogRow::Category(0), CatalogRow::Story(0), CatalogRow::Story(2), CatalogRow::Category(1), CatalogRow::Story(1)]
        );
    }

    #[cfg(feature = "desktop")]
    #[test]
    fn filtered_catalog_keeps_matching_categories_and_original_story_indices() {
        let entries = vec![
            story("game", "game/Combat", "Damage"),
            story("lobby", "lobby/Inventory", "Cards"),
            story("lobby", "lobby/Inventory", "Voyage"),
            story("lobby", "shared/Widgets", "VOYAGE Button"),
        ];
        let mut view = CatalogView::default();
        assert!(view.update(&entries, None, 1, "voyage", "lobby"));
        assert_eq!(view.story_count, 2);
        assert_eq!(
            view.rows,
            [
                CatalogRow::Category(2),
                CatalogRow::Story(2),
                CatalogRow::Category(3),
                CatalogRow::Story(3)
            ]
        );
        assert!(!view.update(&entries, None, 1, "voyage", "lobby"));
        assert!(view.update(&entries, None, 1, "", "game"));
        assert_eq!(view.rows, [CatalogRow::Category(0), CatalogRow::Story(0)]);
        assert!(view.update(&entries, None, 1, "inventory", "all"));
        assert_eq!(
            view.rows,
            [
                CatalogRow::Category(1),
                CatalogRow::Story(1),
                CatalogRow::Story(2)
            ]
        );
    }

    #[cfg(feature = "desktop")]
    #[test]
    fn catalog_revision_invalidates_cached_search_even_when_entry_count_is_unchanged() {
        let mut entries = vec![story("lobby", "UI", "Voyage")];
        let mut view = CatalogView::default();
        view.update(&entries, None, 1, "voyage", "all");
        entries[0] = story("lobby", "UI", "Inventory");
        assert!(view.update(&entries, None, 2, "voyage", "all"));
        assert!(view.rows.is_empty());
        assert_eq!(view.story_count, 0);
        assert!(view.update(&entries, None, 2, "inventory", "all"));
        assert_eq!(view.story_count, 1);
    }

    fn found(storybooks: &[(&str, Option<&str>, Option<&str>)], owners: &[Option<usize>]) -> crate::engine::story::StorybookIndex {
        crate::engine::story::StorybookIndex {
            storybooks: storybooks
                .iter()
                .map(|(file, name, problem)| crate::engine::story::FoundStorybook { file: PathBuf::from(file), name: name.map(str::to_string), problem: problem.map(str::to_string) })
                .collect(),
            owners: owners.to_vec(),
        }
    }

    /// Each place is asked once for its own stories; a storybook found in two places is one, listed by name; a story keeps
    /// the storybook its place gave it; a place whose storybooks can't be read lists its stories without one
    #[test]
    fn stories_are_sorted_into_the_storybooks_their_places_find() {
        let project = Path::new("/project");
        let entries = vec![
            story("lobby", "src/Alpha", "Button"),
            story("lobby", "src/Alpha/Deep/Nested", "Card"),
            story("game", "game/Combat", "Damage"),
            story("lobby", "src/Loose", "Lonely"),
            story("game", "game/Other", "Unheld"),
            story("menu", "menu/Main", "Title"),
        ]
        .into_iter()
        .map(|mut entry| {
            entry.file = project.join(&entry.key);
            entry
        })
        .collect::<Vec<_>>();
        let mut asked = Vec::new();
        let groups = group(project, &entries, |stories| {
            asked.push(stories.to_vec());
            match stories.len() {
                // lobby: Zeta (named), the shared Alpha (by its file's name), an Empty one holding nothing
                3 => Ok(found(
                    &[("/project/src/Zeta.storybook.luau", Some("Zeta"), None), ("/project/src/Alpha.storybook.luau", None, None), ("/project/src/Empty.storybook.luau", Some("Empty"), None)],
                    &[Some(1), Some(1), None],
                )),
                // game: the same Alpha (written otherwise), a storybook that fails to load
                2 => Ok(found(
                    &[("\\project\\src\\ALPHA.storybook.luau", None, None), ("/project/game/Gamma.storybook.luau", None, Some("Gamma failed"))],
                    &[Some(0), None],
                )),
                _ => Err("no engine".to_string()),
            }
        });
        assert_eq!(asked.iter().map(Vec::len).collect::<Vec<_>>(), [3, 2, 1], "lobby, game, menu: in order of their first story");
        assert_eq!(asked[1], [project.join("game/Combat/Damage.story.luau"), project.join("game/Other/Unheld.story.luau")]);
        let listed: Vec<(&str, &str, Vec<&str>, Option<&str>)> =
            groups.storybooks.iter().map(|storybook| (storybook.name.as_str(), storybook.key.as_str(), storybook.places.iter().map(String::as_str).collect(), storybook.problem.as_deref())).collect();
        assert_eq!(
            listed,
            [
                ("Alpha", "src/Alpha.storybook.luau", vec!["lobby", "game"], None),
                ("Empty", "src/Empty.storybook.luau", vec!["lobby"], None),
                ("Gamma", "game/Gamma.storybook.luau", vec!["game"], Some("Gamma failed")),
                ("Zeta", "src/Zeta.storybook.luau", vec!["lobby"], None),
            ]
        );
        assert_eq!(groups.owner, [Some(0), Some(0), Some(0), None, None, None]);
        assert_eq!(groups.problems, ["The storybooks of menu could not be read: no engine"]);
    }

    #[test]
    fn a_storybook_without_a_name_is_called_after_its_module_or_an_init_storybooks_folder() {
        assert_eq!(storybook_name(Path::new("src/Widgets.storybook.luau")), "Widgets");
        assert_eq!(storybook_name(Path::new("src/Old.storybook.lua")), "Old");
        assert_eq!(storybook_name(Path::new("src/Widgets/stories/init.storybook.luau")), "stories");
    }

    /// Alpha holds two stories in nested folders, Beta one in each place, Empty none (found in lobby), and one story has
    /// no storybook
    #[cfg(feature = "desktop")]
    fn grouped_entries() -> (Vec<StoryEntry>, Groups) {
        let entries = vec![
            story("lobby", "src/Alpha", "Button"),
            story("lobby", "src/Alpha/Deep/Nested", "Card"),
            story("lobby", "src/Loose", "Lonely"),
            story("lobby", "src/Beta", "Thing"),
            story("game", "game/Beta", "Other"),
        ];
        let storybook = |name: &str, places: &[&str]| Storybook {
            file: PathBuf::from(format!("src/{name}.storybook.luau")),
            key: format!("src/{name}.storybook.luau"),
            name: name.into(),
            places: places.iter().map(|place| place.to_string()).collect(),
            problem: None,
        };
        let groups = Groups {
            storybooks: vec![storybook("Alpha", &["lobby"]), storybook("Beta", &["lobby", "game"]), storybook("Empty", &["lobby"])],
            owner: vec![Some(0), Some(0), None, Some(1), Some(1)],
            problems: Vec::new(),
        };
        (entries, groups)
    }

    /// By storybook: each storybook's heading, then its stories folder by folder; a storybook that holds none is listed;
    /// the stories without one come last under their own heading
    #[cfg(feature = "desktop")]
    #[test]
    fn the_list_heads_each_storybooks_stories_and_lists_the_rest_last() {
        use CatalogRow::{Category as C, Group as G, Story as S};
        let (entries, groups) = grouped_entries();
        let mut view = CatalogView::default();
        assert!(view.update(&entries, Some(&groups), 1, "", "all"));
        assert_eq!(view.rows, [G(0), C(0), S(0), C(1), S(1), G(1), C(4), S(4), C(3), S(3), G(2), G(3), C(2), S(2)]);
        let headings: Vec<(Option<usize>, &str, usize, bool)> = view.groups.iter().map(|group| (group.storybook, group.key.as_str(), group.stories, group.open)).collect();
        assert_eq!(
            headings,
            [
                (Some(0), "src/Alpha.storybook.luau", 2, true),
                (Some(1), "src/Beta.storybook.luau", 2, true),
                (Some(2), "src/Empty.storybook.luau", 0, true),
                (None, "", 1, true)
            ]
        );
        assert_eq!(view.story_count, 5);
        // A place shows the storybooks it has stories in, or that it found (Empty is lobby's)
        assert!(view.update(&entries, Some(&groups), 1, "", "game"));
        assert_eq!(view.rows, [G(0), C(4), S(4)]);
        assert_eq!(view.groups[0].storybook, Some(1));
        assert!(view.update(&entries, Some(&groups), 1, "", "lobby"));
        assert_eq!(view.rows, [G(0), C(0), S(0), C(1), S(1), G(1), C(3), S(3), G(2), G(3), C(2), S(2)]);
        // Without storybooks, or sorted for other entries, the list is by folder alone
        let flat = [C(4), S(4), C(0), S(0), C(1), S(1), C(3), S(3), C(2), S(2)];
        assert!(view.update(&entries, Some(&Groups { owner: vec![None; 5], ..Groups::default() }), 2, "", "all"));
        assert_eq!(view.rows, flat);
        assert!(view.update(&entries, Some(&Groups { owner: vec![Some(0)], ..groups.clone() }), 3, "", "all"));
        assert_eq!(view.rows, flat);
        assert!(view.groups.is_empty());
    }

    /// A closed group hides its stories and stays closed over a new look for stories; a search finds stories in closed
    /// groups (closing one then holds for that search alone); opening a story opens its group
    #[cfg(feature = "desktop")]
    #[test]
    fn a_closed_group_hides_its_stories_but_a_search_still_finds_them() {
        use CatalogRow::{Category as C, Group as G, Story as S};
        let (entries, groups) = grouped_entries();
        let mut view = CatalogView::default();
        view.update(&entries, Some(&groups), 1, "", "all");
        view.toggle(0);
        assert!(view.update(&entries, Some(&groups), 1, "", "all"), "a group closed is a change");
        assert_eq!(view.rows, [G(0), G(1), C(4), S(4), C(3), S(3), G(2), G(3), C(2), S(2)]);
        assert!(!view.groups[0].open);
        assert_eq!((view.groups[0].stories, view.story_count), (2, 5), "a closed group counts its stories");
        assert!(view.update(&entries, Some(&groups), 1, "card", "all"));
        assert_eq!(view.rows, [G(0), C(1), S(1)], "the match in the closed group, and no group without one");
        view.toggle(0);
        view.update(&entries, Some(&groups), 1, "card", "all");
        assert_eq!(view.rows, [G(0)]);
        view.update(&entries, Some(&groups), 1, "", "all");
        assert_eq!(view.rows[..2], [G(0), G(1)], "closed as before the search");
        view.reload();
        view.update(&entries, Some(&groups), 1, "", "all");
        assert_eq!(view.rows[..2], [G(0), G(1)], "closed over a new look for stories");
        view.reveal(Some(&groups), 1);
        assert!(view.update(&entries, Some(&groups), 1, "", "all"));
        assert_eq!(view.rows[..5], [G(0), C(0), S(0), C(1), S(1)]);
        // The stories without a storybook close as a group too
        view.toggle(3);
        view.update(&entries, Some(&groups), 1, "", "all");
        assert_eq!(view.rows.last(), Some(&G(3)));
    }

    fn project() -> PathBuf {
        let directory = crate::test_dirs::unique("r-interface-catalog");
        for dir in ["src/Stories", ".git/hooks", "node_modules/pkg", "Packages/Lib"] {
            fs::create_dir_all(directory.join(dir)).unwrap();
        }
        for file in ["src/Stories/Button.story.luau", ".git/hooks/Hook.story.luau", "node_modules/pkg/Dep.story.luau", "Packages/Lib/Lib.story.lua"] {
            fs::write(directory.join(file), "return {}").unwrap();
        }
        directory
    }

    #[test]
    fn a_project_lists_its_stories_without_dot_folders_or_node_modules() {
        let directory = project();
        let entries = scan(&directory, None).unwrap();
        let keys: Vec<&str> = entries.iter().map(|entry| entry.key.as_str()).collect();
        assert_eq!(keys, ["Packages/Lib/Lib.story.lua", "src/Stories/Button.story.luau"]);
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn a_scan_that_runs_out_of_folders_stops_with_an_error_instead_of_spinning_on() {
        let directory = project();
        let progress = Progress::default();
        let budget = Budget { folders: 3, time: Duration::from_secs(60) };
        let error = scan_within(&directory, None, budget, &progress).unwrap_err();
        assert!(error.starts_with("Stopped looking for stories after 4 folders"), "{error}");
        assert!(error.contains("r-interface <project folder>"), "{error}");
        assert_eq!(progress.load(Ordering::Relaxed), 4);
        let error = scan_within(&directory, None, Budget { folders: 1000, time: Duration::ZERO }, &Progress::default()).unwrap_err();
        assert!(error.starts_with("Stopped looking for stories"), "{error}");
        fs::remove_dir_all(&directory).unwrap();
    }
}
