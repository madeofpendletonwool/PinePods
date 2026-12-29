//! Where server downloads are on disk: giving a new one its name, and renaming those already there
//! when the naming changed.
//!
//! Files and the rows pointing at them only change together under [`lock`]. A rename gives the
//! file its new name before the row changes and takes the old one away after it, so the row always
//! points at a file. `DownloadRenames` remembers it until then, and [`finish_interrupted`] cleans
//! up after a server that stopped halfway.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use tokio::sync::{Mutex, MutexGuard};
use tracing::{debug, info, warn};
use unicode_normalization::UnicodeNormalization;

use crate::database::{DatabasePool, NamingRow, NamingScope};
use crate::error::{AppError, AppResult};
use crate::services::audio_processing::{audio_fingerprint, EpisodeDownloadLock};
use crate::services::download_metadata::{self, DownloadSettings};
use crate::services::download_naming::{EpisodePath, EpisodeValues, Template, Var};

static FILES: LazyLock<Mutex<()>> = LazyLock::new(Default::default);
static RENAMING: LazyLock<Mutex<()>> = LazyLock::new(Default::default);

/// Held while download files and their rows change. Take it before starting a transaction.
pub async fn lock() -> MutexGuard<'static, ()> {
    FILES.lock().await
}

fn root() -> PathBuf {
    PathBuf::from(crate::paths::downloads_dir())
}

fn failed(what: &str, path: &Path, e: std::io::Error) -> AppError {
    AppError::internal(format!("Failed to {what} {}: {e}", path.display()))
}

// ---------------------------------------------------------------------------------------------
// New downloads
// ---------------------------------------------------------------------------------------------

/// Where a new download goes, by the naming that applies to its podcast.
pub struct Destination {
    template: Template,
    values: EpisodeValues,
}

/// A download's file while it is being made, beside where it will end up. Removed unless it's stored.
pub struct Partial(PathBuf);

impl std::ops::Deref for Partial {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Partial {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub struct Finished {
    pub path: PathBuf,
    pub fingerprint: Option<String>,
}

impl Destination {
    pub async fn find(db: &DatabasePool, user_id: i32, episode_id: i32) -> AppResult<Self> {
        let row = db
            .naming_rows(NamingScope::Episode { user_id, episode_id })
            .await?
            .pop()
            .ok_or_else(|| AppError::not_found("Episode not found"))?;
        let template = Template::stored(row.template.or(db.download_template().await?).as_deref());
        let mut values = row.values;
        if template.uses(Var::Track) {
            values.track = db.track_numbers(row.feed_id).await?.get(&episode_id).copied();
        }
        Ok(Self { template, values })
    }

    /// The file to download into. An empty one is there already.
    pub async fn partial(&self) -> AppResult<Partial> {
        let _files = lock().await;
        let path = self.template.render(&self.values).under(&root());
        let folder = path.parent().unwrap_or(&path);
        fs::create_dir_all(folder).map_err(|e| failed("create the folder", folder, e))?;
        let partial = Partial(folder.join(format!(".{}-{}.part", self.values.episode_id, self.values.user_id)));
        // One left by an earlier try may be a link to a file others play from, so it's replaced.
        let _ = fs::remove_file(&*partial);
        fs::File::create(&*partial).map_err(|e| failed("create", &partial, e))?;
        Ok(partial)
    }

    /// Tag the downloaded file, give it its name, record it and write the files that go with it.
    /// `reused` is another user's copy, tagged already, with its fingerprint if that's known.
    pub async fn finish(&self, db: &DatabasePool, partial: Partial, size: i64, reused: Option<Option<String>>, auto: bool) -> AppResult<Finished> {
        let EpisodeValues { user_id, episode_id, .. } = self.values;
        let meta = db.episode_metadata(user_id, episode_id).await?;
        let fingerprint = match reused {
            Some(fingerprint) => fingerprint,
            None => {
                if let Err(e) = download_metadata::add_podcast_metadata(&partial, &meta).await {
                    warn!("Failed to add metadata to episode {}: {}", episode_id, e);
                }
                fingerprint(&partial).await
            }
        };
        let (path, podcast_folder) = self.store(db, partial, size, auto).await?;

        let settings = db.get_download_settings().await.unwrap_or_else(|e| {
            warn!("Failed to read download settings, skipping sidecars: {}", e);
            DownloadSettings::disabled()
        });
        if settings.any_enabled() {
            download_metadata::write_sidecars(podcast_folder.as_deref(), &path, &meta, &settings).await;
        }
        Ok(Finished { path, fingerprint })
    }

    /// Returns the file and its podcast's folder, if it's in one.
    async fn store(&self, db: &DatabasePool, partial: Partial, size: i64, auto: bool) -> AppResult<(PathBuf, Option<PathBuf>)> {
        let _files = lock().await;
        let root = root();
        let rendered = self.template.render(&self.values);
        let podcast_folder = podcast_folder(&rendered, &root);
        let episode_id = self.values.episode_id;
        let place = free_place(db, &rendered, &root, episode_id, &partial, self.template.owns_its_names()).await?;
        match &place {
            // Another user has this very file, and one file does for both.
            Place::Shared(path) => debug!("Episode {} is already at {}", episode_id, path.display()),
            Place::Free(path) => {
                let folder = path.parent().unwrap_or(path);
                fs::create_dir_all(folder).map_err(|e| failed("create the folder", folder, e))?;
                if self.template.owns_its_names() {
                    let _ = fs::remove_file(path);
                }
                // It can have the name already, when it was just renamed from there for another user.
                if !same_file(&partial, path) {
                    give_name(&partial, path, true).map_err(|e| failed("name the download", path, e))?;
                }
            }
        }
        let (path, placed) = match place {
            Place::Free(path) => (path, true),
            Place::Shared(path) => (path, false),
        };
        if let Err(e) = db.record_download(self.values.user_id, episode_id, size, &path, auto).await {
            if placed {
                let _ = fs::remove_file(&path);
            }
            return Err(e);
        }
        Ok((path, podcast_folder))
    }
}

fn podcast_folder(rendered: &EpisodePath, root: &Path) -> Option<PathBuf> {
    let depth = rendered.podcast_folder?;
    let mut folder = root.to_path_buf();
    folder.extend(&rendered.folders[..depth]);
    Some(folder)
}

enum Place {
    Free(PathBuf),
    /// Another user's download of the episode, with the same audio.
    Shared(PathBuf),
}

/// The first of an episode's possible names that nothing else has. `file` is its audio now.
async fn free_place(db: &DatabasePool, rendered: &EpisodePath, root: &Path, episode_id: i32, file: &Path, own_names: bool) -> AppResult<Place> {
    for attempt in 0..100 {
        let path = rendered.numbered(episode_id, attempt).under(root);
        if path == file {
            return Ok(Place::Free(path));
        }
        let downloads = db.downloads_at(&path).await?;
        if downloads.is_empty() {
            if own_names || same_file(&path, file) || !name_taken(&path, file) {
                return Ok(Place::Free(path));
            }
        } else if downloads.iter().all(|(_, episode)| *episode == episode_id) {
            if !path.is_file() {
                // That download's file is missing, and this is the same episode.
                return Ok(Place::Free(path));
            }
            if same_audio(&path, file).await {
                return Ok(Place::Shared(path));
            }
        }
    }
    Err(AppError::internal(format!("No free name for episode {episode_id}")))
}

/// How a name compares on systems that ignore case or store accents their own way.
fn folded(name: &str) -> String {
    name.nfc().flat_map(char::to_lowercase).collect()
}

fn folded_path(path: &Path) -> String {
    folded(&path.to_string_lossy())
}

/// Whether a file other than `own` has this name, or one some systems think is the same.
fn name_taken(path: &Path, own: &Path) -> bool {
    if path.symlink_metadata().is_ok() {
        return true;
    }
    let own = own.file_name().filter(|_| path.parent() == own.parent());
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else { return false };
    let name = folded(&name.to_string_lossy());
    fs::read_dir(folder).is_ok_and(|entries| entries.flatten().any(|e| Some(e.file_name().as_os_str()) != own && folded(&e.file_name().to_string_lossy()) == name))
}

/// Two names of one file.
fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (fs::metadata(a), fs::metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

/// One entry reached two ways, through a link to its folder or a system that ignores case.
/// Removing either would remove the file.
fn same_entry(a: &Path, b: &Path) -> bool {
    matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
        // Not every system says which of two spellings is the real one.
        || (folded_path(a) == folded_path(b) && same_file(a, b))
}

/// One file, or copies of it made where a file can't have two names.
async fn same_audio(a: &Path, b: &Path) -> bool {
    if same_file(a, b) {
        return true;
    }
    let length = |p: &Path| fs::metadata(p).map(|m| m.len()).ok();
    if length(a).is_none() || length(a) != length(b) {
        return false;
    }
    let (a, b) = tokio::join!(fingerprint(a), fingerprint(b));
    a.is_some() && a == b
}

async fn fingerprint(path: &Path) -> Option<String> {
    audio_fingerprint(&path.to_string_lossy()).await.ok()
}

/// Give `from` the name `to` as well, without replacing anything. Where a file can't have two
/// names it moves (`sole`) or is copied, and `from` stays only when `Ok(true)` is returned.
fn give_name(from: &Path, to: &Path, sole: bool) -> std::io::Result<bool> {
    // On systems that ignore case, a name that differs only in that is the file's own.
    let respelled = folded_path(from) == folded_path(to);
    if !respelled {
        match fs::hard_link(from, to) {
            Ok(()) => return Ok(true),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => return Err(e),
            Err(e) => debug!("Can't link {} to {} ({}), moving it", from.display(), to.display(), e),
        }
    }
    if to.symlink_metadata().is_ok() && !same_entry(from, to) {
        return Err(ErrorKind::AlreadyExists.into());
    }
    if sole {
        match fs::rename(from, to) {
            Ok(()) => return Ok(false),
            Err(e) if e.kind() == ErrorKind::CrossesDevices => {}
            Err(e) => return Err(e),
        }
    }
    let part = to.with_file_name(format!(".{}.part", uuid::Uuid::new_v4().simple()));
    let copied = fs::copy(from, &part).and_then(|_| fs::rename(&part, to));
    if copied.is_err() {
        let _ = fs::remove_file(&part);
    }
    copied.map(|_| true)
}

// ---------------------------------------------------------------------------------------------
// Renaming what's there
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RenameOutcome {
    Rename,
    /// It has its name already.
    Unchanged,
    /// The file isn't there.
    Missing,
    /// The file isn't in the downloads folder.
    Outside,
}

#[derive(Debug, Clone)]
pub struct PlannedRename {
    pub row: NamingRow,
    pub outcome: RenameOutcome,
    pub from: PathBuf,
    /// Where it goes; `from` when it stays.
    pub to: PathBuf,
    /// Its name was taken, so it gets the episode's ID.
    pub numbered: bool,
    /// It becomes one file with another user's download of the episode.
    pub shared: bool,
}

pub struct RenamePlan {
    pub items: Vec<PlannedRename>,
    /// Stands for the naming the plan was made with.
    pub token: String,
}

/// What renaming every download by the naming in force would do. Changes nothing.
pub async fn plan(db: &DatabasePool) -> AppResult<RenamePlan> {
    let server = db.download_template().await?;
    let mut rows = db.naming_rows(NamingScope::Downloads).await?;
    // Someone may follow a podcast twice; the download is still one.
    let mut seen = HashSet::new();
    rows.retain(|r| seen.insert(r.download_id));

    let mut templates: HashMap<Option<String>, Template> = HashMap::new();
    for row in &rows {
        templates.entry(row.template.clone()).or_insert_with(|| Template::stored(row.template.as_deref().or(server.as_deref())));
    }
    let mut tracks: HashMap<i32, HashMap<i32, i32>> = HashMap::new();
    for row in &mut rows {
        if !templates[&row.template].uses(Var::Track) {
            continue;
        }
        if !tracks.contains_key(&row.feed_id) {
            tracks.insert(row.feed_id, db.track_numbers(row.feed_id).await?);
        }
        row.values.track = tracks[&row.feed_id].get(&row.values.episode_id).copied();
    }
    let token = naming_token(db).await?;
    let items = tokio::task::spawn_blocking(move || plan_rows(rows, &templates, &root()))
        .await
        .map_err(|e| AppError::internal(format!("Planning the renames failed: {e}")))?;
    Ok(RenamePlan { items, token })
}

/// Changes whenever a template does.
pub async fn naming_token(db: &DatabasePool) -> AppResult<String> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(db.download_template().await?.unwrap_or_default());
    for t in db.podcast_download_templates(0).await? {
        hash.update(format!("\0{}\0{}", t.feed_id, t.template));
    }
    Ok(hex::encode(hash.finalize()))
}

/// Goes through the downloads as the job will, keeping track of which names are free by then.
fn plan_rows(rows: Vec<NamingRow>, templates: &HashMap<Option<String>, Template>, root: &Path) -> Vec<PlannedRename> {
    struct Holder {
        episode_id: i32,
        fingerprint: Option<String>,
        /// The file as it is on disk now.
        file: PathBuf,
        downloads: usize,
    }
    let mut holders: HashMap<String, Holder> = HashMap::new();
    for row in &rows {
        let file = PathBuf::from(&row.location);
        holders
            .entry(folded(&row.location))
            .or_insert_with(|| Holder { episode_id: row.values.episode_id, fingerprint: row.fingerprint.clone(), file, downloads: 0 })
            .downloads += 1;
    }
    // Names in each folder, and those given up along the way.
    let mut folders: HashMap<PathBuf, HashSet<String>> = HashMap::new();
    let mut vacated: HashSet<String> = HashSet::new();

    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let from = PathBuf::from(&row.location);
        let mut item = PlannedRename { outcome: RenameOutcome::Unchanged, to: from.clone(), from, numbered: false, shared: false, row };
        let from = &item.from;
        if !from.starts_with(root) || from.components().any(|c| c == Component::ParentDir) {
            item.outcome = RenameOutcome::Outside;
            items.push(item);
            continue;
        }
        if !from.is_file() {
            item.outcome = RenameOutcome::Missing;
            items.push(item);
            continue;
        }
        let episode_id = item.row.values.episode_id;
        let rendered = templates[&item.row.template].render(&item.row.values);
        let from_key = folded_path(from);
        for attempt in 0..100 {
            let to = rendered.numbered(episode_id, attempt).under(root);
            let key = folded_path(&to);
            let shared = match holders.get(&key) {
                _ if key == from_key => false,
                Some(h) => {
                    let same = h.fingerprint.is_some() && h.fingerprint == item.row.fingerprint || same_file(&h.file, from);
                    if h.episode_id != episode_id || !same {
                        continue;
                    }
                    true
                }
                None => {
                    let folder = to.parent().unwrap_or(root);
                    let names = folders.entry(folder.to_path_buf()).or_insert_with(|| {
                        let entries = fs::read_dir(folder).into_iter().flatten().flatten();
                        entries.map(|e| folded(&e.file_name().to_string_lossy())).collect()
                    });
                    let name = to.file_name().map(|n| folded(&n.to_string_lossy())).unwrap_or_default();
                    if names.contains(&name) && !vacated.contains(&key) {
                        continue;
                    }
                    false
                }
            };
            if to != *from {
                item.outcome = RenameOutcome::Rename;
                item.numbered = attempt > 0;
                item.shared = shared;
                if key != from_key {
                    if let Some(h) = holders.get_mut(&from_key) {
                        h.downloads -= 1;
                        if h.downloads == 0 {
                            holders.remove(&from_key);
                            vacated.insert(from_key);
                        }
                    }
                    holders
                        .entry(key)
                        .or_insert_with(|| Holder { episode_id, fingerprint: item.row.fingerprint.clone(), file: from.clone(), downloads: 0 })
                        .downloads += 1;
                }
                item.to = to;
            }
            break;
        }
        items.push(item);
    }
    items
}

pub const NAMING_CHANGED: &str = "The naming has changed since the preview. Look at the preview again.";

/// Keeps a second rename from starting while it's held.
pub struct RenameJob(#[allow(dead_code)] MutexGuard<'static, ()>);

impl RenameJob {
    pub fn is_running() -> bool {
        RENAMING.try_lock().is_err()
    }

    pub fn claim() -> AppResult<Self> {
        RENAMING
            .try_lock()
            .map(Self)
            .map_err(|_| AppError::conflict("Downloads are being renamed already"))
    }
}

/// What became of the downloads.
#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct RenameReport {
    pub renamed: usize,
    pub unchanged: usize,
    /// Renamed, with the episode's ID because the name was taken.
    pub numbered: usize,
    pub missing: usize,
    /// Changed, deleted or in use by an AI job in the meantime.
    pub skipped: usize,
    pub failed: usize,
    /// The first files that weren't renamed, and why.
    pub problems: Vec<String>,
}

const PROBLEMS_KEPT: usize = 50;

/// How long an old name stays after a rename, for a player that looked it up just before.
const OLD_NAME_STAYS: Duration = Duration::from_secs(3);

/// Rename every download to what [`plan`] says. `on_progress` gets how many are done of how many.
pub async fn rename_all<F, Fut>(db: &DatabasePool, _job: RenameJob, token: &str, on_progress: F) -> AppResult<RenameReport>
where
    F: Fn(usize, usize) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    finish_interrupted(db).await?;
    let plan = plan(db).await?;
    if plan.token != token {
        return Err(AppError::conflict(NAMING_CHANGED));
    }
    let root = root();
    let mut report = RenameReport::default();
    let mut leftovers: VecDeque<(Instant, Leftover)> = VecDeque::new();
    let total = plan.items.iter().filter(|i| i.outcome == RenameOutcome::Rename).count();
    let problem = |report: &mut RenameReport, path: &Path, why: &str| {
        warn!("Download not renamed: {} ({})", path.display(), why);
        if report.problems.len() < PROBLEMS_KEPT {
            let shown = path.strip_prefix(&root).unwrap_or(path).display().to_string();
            report.problems.push(format!("{shown}: {why}"));
        }
    };
    let mut server = None;
    let mut done = 0;
    for item in plan.items {
        match item.outcome {
            RenameOutcome::Unchanged => {
                report.unchanged += 1;
                continue;
            }
            RenameOutcome::Missing => {
                report.missing += 1;
                problem(&mut report, &item.from, "the file is missing");
                continue;
            }
            RenameOutcome::Outside => {
                report.skipped += 1;
                problem(&mut report, &item.from, "it isn't in the downloads folder");
                continue;
            }
            RenameOutcome::Rename => {}
        }
        while leftovers.front().is_some_and(|(at, _)| at.elapsed() >= OLD_NAME_STAYS) {
            let (_, leftover) = leftovers.pop_front().unwrap();
            leftover.remove(db, &root).await;
        }
        let server = match &server {
            Some(server) => server,
            None => server.insert(db.download_template().await?),
        };
        let template = Template::stored(item.row.template.as_deref().or(server.as_deref()));
        match rename_one(db, &item, &template, &root).await {
            Ok(Renamed::Done { leftover, numbered }) => {
                report.renamed += 1;
                report.numbered += usize::from(numbered);
                leftovers.push_back((Instant::now(), leftover));
            }
            Ok(Renamed::Skipped(why)) => {
                report.skipped += 1;
                problem(&mut report, &item.from, why);
            }
            Err(e) => {
                report.failed += 1;
                problem(&mut report, &item.from, &e.to_string());
            }
        }
        done += 1;
        on_progress(done, total).await;
    }
    if let Some((last, _)) = leftovers.back() {
        tokio::time::sleep(OLD_NAME_STAYS.saturating_sub(last.elapsed())).await;
    }
    for (_, leftover) in leftovers {
        leftover.remove(db, &root).await;
    }
    info!(
        "Renamed {} downloads ({} unchanged, {} missing, {} skipped, {} failed)",
        report.renamed, report.unchanged, report.missing, report.skipped, report.failed
    );
    Ok(report)
}

enum Renamed {
    Done { leftover: Leftover, numbered: bool },
    Skipped(&'static str),
}

async fn rename_one(db: &DatabasePool, item: &PlannedRename, template: &Template, root: &Path) -> AppResult<Renamed> {
    let NamingRow { values, download_id, .. } = &item.row;
    let from = &item.from;
    // Another user may be linking this file for a download of their own.
    let _episode = EpisodeDownloadLock::acquire(values.episode_id).await;
    let _files = lock().await;
    if db.download_location(*download_id).await?.as_deref() != Some(item.row.location.as_str()) {
        return Ok(Renamed::Skipped("it was deleted or changed meanwhile"));
    }
    if !from.is_file() {
        return Ok(Renamed::Skipped("the file is missing"));
    }
    if db.episode_is_being_transcribed(values.episode_id).await? {
        return Ok(Renamed::Skipped("an AI job is using it"));
    }

    let rendered = template.render(values);
    let place = free_place(db, &rendered, root, values.episode_id, from, false).await?;
    let (Place::Free(to) | Place::Shared(to)) = &place;
    if to == from {
        return Ok(Renamed::Skipped("another file has its name now"));
    }
    let sole = db.downloads_at(from).await?.len() <= 1;
    let journal = db.start_download_rename(from, to).await?;
    let named = match &place {
        Place::Shared(_) => Ok(true),
        Place::Free(to) if same_file(from, to) && folded_path(from) != folded_path(to) => Ok(true),
        Place::Free(to) => {
            let folder = to.parent().unwrap_or(root);
            fs::create_dir_all(folder).map_err(|e| failed("create the folder", folder, e)).and_then(|_| {
                give_name(from, to, sole).map_err(|e| failed("rename to", to, e))
            })
        }
    };
    let undo = |old_stays: bool| match &place {
        Place::Free(to) if old_stays && !same_entry(from, to) => {
            let _ = fs::remove_file(to);
        }
        Place::Free(to) if !old_stays => {
            let _ = fs::rename(to, from);
        }
        _ => {}
    };
    let old_stays = match named {
        Ok(old_stays) => old_stays,
        Err(e) => {
            db.end_download_rename(journal).await?;
            return Err(e);
        }
    };
    if let Err(e) = db.set_download_location(*download_id, to).await {
        undo(old_stays);
        db.end_download_rename(journal).await?;
        return Err(e);
    }
    let podcast_folder = podcast_folder(&rendered, root);
    carry_files_beside(from, to);
    if let Some(folder) = &podcast_folder {
        carry_cover(from, folder, root);
    }
    let numbered = to.file_name() != Some(rendered.file_name().as_ref());
    Ok(Renamed::Done { leftover: Leftover { journal, from: from.clone(), to: to.clone(), podcast_folder }, numbered })
}

/// A renamed download's old name.
struct Leftover {
    journal: i32,
    from: PathBuf,
    to: PathBuf,
    podcast_folder: Option<PathBuf>,
}

impl Leftover {
    /// Take the old name away, with the files beside it and the folders left empty, unless another
    /// download still uses it.
    async fn remove(self, db: &DatabasePool, root: &Path) {
        let _files = lock().await;
        if let Err(e) = self.remove_locked(db, root).await {
            warn!("Could not clean up {}: {}", self.from.display(), e);
        }
    }

    async fn remove_locked(&self, db: &DatabasePool, root: &Path) -> AppResult<()> {
        let Self { journal, from, to, podcast_folder } = self;
        if db.downloads_at(from).await?.is_empty() && !same_entry(from, to) {
            for (old, new) in files_beside(from).zip(files_beside(to)) {
                if same_content(&old, &new) && !same_entry(&old, &new) {
                    let _ = fs::remove_file(old);
                }
            }
            match fs::remove_file(from) {
                Err(e) if e.kind() != ErrorKind::NotFound => return Err(failed("remove", from, e)),
                _ => {}
            }
            remove_empty_folders(from, podcast_folder.as_deref(), root);
        }
        db.end_download_rename(*journal).await
    }
}

/// Finish or take back renames a stopped server left behind. Run before anything uses downloads.
pub async fn finish_interrupted(db: &DatabasePool) -> AppResult<usize> {
    let _files = lock().await;
    let started = db.started_download_renames().await?;
    let root = root();
    if !started.is_empty() && fs::read_dir(&root).map_or(true, |mut entries| entries.next().is_none()) {
        warn!("The downloads folder is empty. Is it mounted? Interrupted renames wait until it is.");
        return Ok(0);
    }
    for rename in &started {
        let (old, new) = (PathBuf::from(&rename.old), PathBuf::from(&rename.new));
        // Only a file with no second name goes missing under its old one before the row changes.
        if !old.exists() && new.is_file() && !db.downloads_at(&old).await?.is_empty() {
            db.move_download_locations(&rename.old, &rename.new).await?;
        }
        let renamed = !db.downloads_at(&new).await?.is_empty();
        if !renamed && !db.downloads_at(&old).await?.is_empty() {
            // The row never changed: the old name is the one that counts.
            if same_audio(&old, &new).await && !same_entry(&old, &new) {
                let _ = fs::remove_file(&new);
                remove_empty_folders(&new, None, &root);
            }
            db.end_download_rename(rename.id).await?;
            continue;
        }
        if renamed {
            carry_files_beside(&old, &new);
        }
        Leftover { journal: rename.id, from: old, to: new, podcast_folder: None }.remove_locked(db, &root).await?;
    }
    if !started.is_empty() {
        info!("Cleaned up after {} interrupted download renames", started.len());
    }
    Ok(started.len())
}

// ---------------------------------------------------------------------------------------------
// Files beside the audio
// ---------------------------------------------------------------------------------------------

/// The endings of covers and metadata files (see `download_metadata::write_sidecars`).
const BESIDE: [&str; 5] = ["jpg", "png", "json", "xml", "txt"];
const COVERS: [&str; 2] = ["folder.jpg", "folder.png"];
const METADATA_FOLDER: &str = "metadata";

/// Where the files that belong to an audio file could be: beside it, and in `metadata/`.
fn files_beside(audio: &Path) -> impl Iterator<Item = PathBuf> {
    let folder = audio.parent().map(Path::to_path_buf).unwrap_or_default();
    let name = audio.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    [folder.clone(), folder.join(METADATA_FOLDER)]
        .into_iter()
        .flat_map(move |folder| BESIDE.map(|ending| folder.join(format!("{name}.{ending}"))))
}

fn carry_files_beside(from: &Path, to: &Path) {
    for (old, new) in files_beside(from).zip(files_beside(to)) {
        if !old.is_file() || new.exists() {
            continue;
        }
        if let Err(e) = copy_beside(&old, &new) {
            warn!("Could not take {} along to {}: {}", old.display(), new.display(), e);
        }
    }
}

fn copy_beside(old: &Path, new: &Path) -> std::io::Result<()> {
    if let Some(folder) = new.parent() {
        fs::create_dir_all(folder)?;
    }
    give_name(old, new, false).map(|_| ())
}

fn same_content(a: &Path, b: &Path) -> bool {
    same_file(a, b) || matches!((fs::read(a), fs::read(b)), (Ok(a), Ok(b)) if a == b)
}

fn covers_in(folder: &Path) -> impl Iterator<Item = PathBuf> {
    COVERS.map(|name| folder.join(name)).into_iter().filter(|p| p.is_file())
}

/// Give the podcast's new folder the cover of the old one, unless it has one.
fn carry_cover(from: &Path, podcast_folder: &Path, root: &Path) {
    let above = from.ancestors().skip(1).take_while(|f| *f != root && f.starts_with(root));
    let Some(cover) = above.flat_map(covers_in).next() else { return };
    if cover.parent() == Some(podcast_folder) || covers_in(podcast_folder).next().is_some() {
        return;
    }
    let Some(name) = cover.file_name() else { return };
    if let Err(e) = copy_beside(&cover, &podcast_folder.join(name)) {
        warn!("Could not take {} along: {}", cover.display(), e);
    }
}

/// Remove the folders `file` was in that have nothing left but a cover the podcast's folder has too.
fn remove_empty_folders(file: &Path, podcast_folder: Option<&Path>, root: &Path) {
    for folder in file.ancestors().skip(1).take_while(|f| *f != root && f.starts_with(root)) {
        let _ = fs::remove_dir(folder.join(METADATA_FOLDER));
        let covers: Vec<PathBuf> = covers_in(folder).collect();
        let Ok(entries) = fs::read_dir(folder) else { return };
        let carried = podcast_folder.filter(|new| !same_entry(new, folder)).is_some_and(|new| {
            covers.iter().all(|cover| cover.file_name().is_some_and(|name| same_content(cover, &new.join(name))))
        });
        if !covers.is_empty() && carried && entries.count() == covers.len() {
            for cover in &covers {
                let _ = fs::remove_file(cover);
            }
        }
        // Refuses unless it's empty.
        if fs::remove_dir(folder).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("pp-files-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn file(&self, name: &str, content: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, content).unwrap();
            path
        }
        fn names(&self) -> Vec<String> {
            fn walk(folder: &Path, root: &Path, out: &mut Vec<String>) {
                for entry in fs::read_dir(folder).unwrap().flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        out.push(format!("{}/", path.strip_prefix(root).unwrap().display()));
                        walk(&path, root, out);
                    } else {
                        out.push(path.strip_prefix(root).unwrap().display().to_string());
                    }
                }
            }
            let mut names = Vec::new();
            walk(&self.0, &self.0, &mut names);
            names.sort();
            names
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_name_is_never_given_over_another_file() {
        let dir = Folder::new();
        let (a, b) = (dir.file("a.mp3", "a"), dir.file("b.mp3", "b"));
        assert_eq!(give_name(&a, &b, true).unwrap_err().kind(), ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&b).unwrap(), "b");
        assert!(give_name(&a, &dir.0.join("c.mp3"), true).unwrap());
        assert!(same_file(&a, &dir.0.join("c.mp3")) && !same_entry(&a, &dir.0.join("c.mp3")));
    }

    #[test]
    fn a_name_can_change_in_case_only() {
        let dir = Folder::new();
        let old = dir.file("title.mp3", "a");
        let new = dir.0.join("Title.mp3");
        assert!(!give_name(&old, &new, true).unwrap());
        assert_eq!(dir.names(), ["Title.mp3"]);
    }

    #[test]
    fn names_are_compared_the_way_any_system_would() {
        let dir = Folder::new();
        dir.file("Café.mp3", "");
        let new = dir.0.join(".1-1.part");
        assert!(name_taken(&dir.0.join("cafe\u{301}.mp3"), &new));
        assert!(!name_taken(&dir.0.join("cafe.mp3"), &new));
        assert!(!name_taken(&dir.0.join("no/such/folder.mp3"), &new));
    }

    #[test]
    fn a_file_reached_through_a_linked_folder_is_the_same_entry() {
        let dir = Folder::new();
        let file = dir.file("real/a.mp3", "a");
        std::os::unix::fs::symlink(dir.0.join("real"), dir.0.join("alias")).unwrap();
        assert!(same_entry(&file, &dir.0.join("alias/a.mp3")));
    }

    #[test]
    fn files_beside_the_audio_go_along() {
        let dir = Folder::new();
        let old = dir.file("Old/a.mp3", "audio");
        for name in ["Old/a.jpg", "Old/metadata/a.json", "Old/metadata/a.xml", "Old/metadata/other.json", "New/b.jpg"] {
            dir.file(name, name);
        }
        carry_files_beside(&old, &dir.0.join("New/b.mp3"));
        assert_eq!(fs::read_to_string(dir.0.join("New/metadata/b.json")).unwrap(), "Old/metadata/a.json");
        assert_eq!(fs::read_to_string(dir.0.join("New/metadata/b.xml")).unwrap(), "Old/metadata/a.xml");
        // One that is there already is kept.
        assert_eq!(fs::read_to_string(dir.0.join("New/b.jpg")).unwrap(), "New/b.jpg");
        assert!(!dir.0.join("New/metadata/other.json").exists());
    }

    #[test]
    fn covers_move_with_the_last_episode() {
        let dir = Folder::new();
        let old = dir.file("Old/2024/a.mp3", "audio");
        dir.file("Old/folder.jpg", "cover");
        dir.file("Old/2025/b.mp3", "audio");
        let new = dir.0.join("New");
        carry_cover(&old, &new, &dir.0);
        fs::remove_file(&old).unwrap();
        remove_empty_folders(&old, Some(&new), &dir.0);
        assert_eq!(dir.names(), ["New/", "New/folder.jpg", "Old/", "Old/2025/", "Old/2025/b.mp3", "Old/folder.jpg"]);
        let last = dir.0.join("Old/2025/b.mp3");
        fs::remove_file(&last).unwrap();
        remove_empty_folders(&last, Some(&new), &dir.0);
        assert_eq!(dir.names(), ["New/", "New/folder.jpg"]);
        assert!(dir.0.exists());
    }

    #[test]
    fn folders_with_anything_else_in_them_stay() {
        let dir = Folder::new();
        for (cover, extra) in [("my own cover", None), ("cover", Some("Old/notes.md"))] {
            let old = dir.0.join("Old/a.mp3");
            dir.file("Old/folder.jpg", cover);
            dir.file("New/folder.jpg", "cover");
            if let Some(extra) = extra {
                dir.file(extra, "mine");
            }
            remove_empty_folders(&old, Some(&dir.0.join("New")), &dir.0);
            assert!(dir.0.join("Old/folder.jpg").exists(), "{cover}");
        }
        // And without a folder for the podcast, its cover has nowhere to go.
        remove_empty_folders(&dir.0.join("New/a.mp3"), None, &dir.0);
        assert!(dir.0.join("New/folder.jpg").exists());
    }
}
