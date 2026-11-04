//! The end-to-end self-test of the real app: `OPENPTP_SELFTEST=<report.json> openptp`.
//!
//! With the variable set, OpenPTP keeps its settings, cache, demo camera and logs in a new
//! temporary folder instead of the user's: a folder with a random name that only this user can
//! open, always created for the run, never one found there. On Linux the webview's own storage
//! goes there too; macOS keeps WebKit's storage in its usual place, and the self-test stores
//! nothing in it. Only the demo camera is used: no real camera is listed or connected, and
//! OpenPTP doesn't watch USB for cameras. The updater isn't started ([`crate::updates`]).
//! Once the UI has rendered, the frontend (`src/selftest.ts`) drives the real commands,
//! channels and `openptp://` media URLs against the demo camera. It hands its report to
//! [`selftest_finish`], which writes it to the file as pretty JSON and quits: exit status 0
//! when the report says `ok`, 1 when it doesn't. A watchdog quits with status 2 after
//! [`TIME_LIMIT`], writing a report that says how far the run got. The temporary folder is
//! removed after a run that passed and kept otherwise.
//!
//! Without the variable nothing changes: `selftest_config` answers that the self-test is off
//! and the other self-test commands refuse.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use openptp_core::imaging::crop_source_size;
use openptp_core::model::FileFormat;
use openptp_core::{CoreError, CoreResult};
use serde::Serialize;
use serde_json::{json, Map, Value};
use tauri::{AppHandle, Manager, State};
use tracing::{error, info, warn};

use crate::logging;
use crate::state::{run_blocking, AppPaths};

/// Names the report file and turns the self-test on.
pub const ENV_VAR: &str = "OPENPTP_SELFTEST";
/// The whole run must finish within this; the watchdog ends it otherwise.
pub const TIME_LIMIT: Duration = Duration::from_secs(180);
pub const EXIT_PASSED: i32 = 0;
pub const EXIT_FAILED: i32 = 1;
pub const EXIT_TIMED_OUT: i32 = 2;
/// Log lines added to the report of a run that didn't pass.
const LOG_TAIL_LINES: usize = 200;
/// How much of a JPEG [`list_files`] reads to find its size.
const JPEG_HEAD: u64 = 256 * 1024;
/// The start of the temporary folder's name; random characters follow.
const ROOT_PREFIX: &str = "openptp-selftest-";
/// Removing the temporary folder is tried this often, this far apart (see [`remove_folder`]).
const REMOVE_ATTEMPTS: u32 = 20;
const REMOVE_RETRY: Duration = Duration::from_millis(100);

/// Managed by Tauri in every run. Holds the self-test only when [`ENV_VAR`] is set.
pub struct SelfTestState(Option<Arc<SelfTest>>);

/// One self-test run.
#[derive(Debug)]
pub struct SelfTest {
    report_path: PathBuf,
    /// Holds config, cache, data, logs and the destination folder.
    root: PathBuf,
    started: Instant,
    /// Set by `selftest_config`: the frontend is running.
    frontend_started: AtomicBool,
    /// The frontend's report so far, for the watchdog's report.
    progress: Mutex<Option<Value>>,
    /// Only the first report counts.
    finished: AtomicBool,
    passed: AtomicBool,
}

/// What `selftest_config` tells the frontend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SelfTestConfig {
    pub enabled: bool,
    /// An empty folder for transfers and crops, inside the temporary folder.
    pub destination_dir: Option<String>,
}

/// A file found by `selftest_files`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListedFile {
    /// Relative to the folder asked about, with `/` between folders.
    pub path: String,
    pub size: u64,
    /// Displayed size of a JPEG (after EXIF orientation), when it can be read.
    pub width: Option<u32>,
    pub height: Option<u32>,
}

impl SelfTestState {
    /// The self-test when [`ENV_VAR`] names a report file. Quits with [`EXIT_FAILED`] when the
    /// temporary folder can't be made, since a self-test must never fall back on the user's
    /// own folders. Call before any other thread starts: on Linux it sets `XDG_DATA_HOME`.
    pub fn from_env() -> SelfTestState {
        let Some(path) = std::env::var_os(ENV_VAR).filter(|value| !value.is_empty()) else {
            return SelfTestState(None);
        };
        let report_path = std::path::absolute(&path).unwrap_or_else(|_| PathBuf::from(&path));
        match SelfTest::new(report_path.clone(), &std::env::temp_dir()) {
            Ok(test) => {
                // Tauri keeps the Linux webview's storage in the app's local data folder, which
                // it finds through XDG_DATA_HOME.
                #[cfg(target_os = "linux")]
                std::env::set_var("XDG_DATA_HOME", test.root.join("xdg-data"));
                SelfTestState(Some(Arc::new(test)))
            }
            Err(err) => {
                let message = format!("Couldn't create the self-test's temporary folder: {err}");
                eprintln!("OpenPTP self-test: {message}");
                let report = json!({ "ok": false, "error": message });
                if let Err(err) = write_report(&report_path, &report) {
                    eprintln!("OpenPTP self-test: couldn't write the report: {err}");
                }
                std::process::exit(EXIT_FAILED);
            }
        }
    }

    pub fn get(&self) -> Option<&Arc<SelfTest>> {
        self.0.as_ref()
    }

    /// The folders the app uses instead of the usual ones during a self-test.
    pub fn paths(&self) -> Option<AppPaths> {
        self.get().map(|test| test.paths())
    }

    /// Log where this run keeps its files and start the watchdog. Call after logging is set up.
    pub fn begin(&self) {
        let Some(test) = self.get() else {
            return;
        };
        info!(
            report = %test.report_path.display(),
            folder = %test.root.display(),
            "running the self-test in a temporary folder"
        );
        let test = Arc::clone(test);
        let watchdog = std::thread::Builder::new()
            .name("selftest-watchdog".into())
            .spawn(move || {
                std::thread::sleep(TIME_LIMIT.saturating_sub(test.started.elapsed()));
                if let Some(code) = test.time_out() {
                    logging::flush();
                    std::process::exit(code);
                }
            });
        if let Err(err) = watchdog {
            error!(error = %err, "couldn't start the self-test watchdog");
        }
    }

    fn require(&self) -> CoreResult<&Arc<SelfTest>> {
        self.get().ok_or_else(|| {
            CoreError::invalid_input("The self-test isn't running.").with_detail(format!(
                "Start OpenPTP with {ENV_VAR}=<report file> to run it"
            ))
        })
    }
}

impl SelfTest {
    /// A run reporting to `report_path`, with a new private folder below `temp`.
    pub fn new(report_path: PathBuf, temp: &Path) -> std::io::Result<SelfTest> {
        let root = crate::private_temp_dir(ROOT_PREFIX, temp)?;
        // Canonical, so paths the app reports (logs, cache) compare equal to it.
        let root = root.canonicalize()?;
        let test = SelfTest {
            report_path,
            root,
            started: Instant::now(),
            frontend_started: AtomicBool::new(false),
            progress: Mutex::new(None),
            finished: AtomicBool::new(false),
            passed: AtomicBool::new(false),
        };
        fs::create_dir(test.destination_dir())?;
        Ok(test)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn paths(&self) -> AppPaths {
        AppPaths::under(&self.root)
    }

    pub fn destination_dir(&self) -> PathBuf {
        self.root.join("destination")
    }

    pub fn config(&self) -> SelfTestConfig {
        self.frontend_started.store(true, Ordering::SeqCst);
        SelfTestConfig {
            enabled: true,
            destination_dir: Some(self.destination_dir().display().to_string()),
        }
    }

    pub fn record_progress(&self, report: Value) {
        *self.progress.lock().unwrap_or_else(PoisonError::into_inner) = Some(report);
    }

    /// Write the frontend's final `report` and return the exit status, or `None` when a report
    /// has already been written.
    pub fn finish(&self, report: Value) -> Option<i32> {
        if self.finished.swap(true, Ordering::SeqCst) {
            return None;
        }
        let elapsed = self.started.elapsed();
        let (mut report, passed) = checked_report(report);
        let log_tail = (!passed).then(|| self.log_tail());
        add_run_details(&mut report, &self.root, elapsed, log_tail);
        let code = match write_report(&self.report_path, &report) {
            Ok(()) if passed => EXIT_PASSED,
            Ok(()) => EXIT_FAILED,
            Err(err) => {
                error!(path = %self.report_path.display(), error = %err, "couldn't write the self-test report");
                EXIT_FAILED
            }
        };
        self.passed.store(code == EXIT_PASSED, Ordering::SeqCst);
        if passed {
            info!(
                elapsed_ms = elapsed.as_millis() as u64,
                "the self-test passed"
            );
        } else {
            warn!(
                elapsed_ms = elapsed.as_millis() as u64,
                folder = %self.root.display(),
                "the self-test failed; its temporary folder is kept"
            );
        }
        Some(code)
    }

    /// Write the report of a run that ran out of time and return the exit status, or `None`
    /// when the run has already reported.
    fn time_out(&self) -> Option<i32> {
        if self.finished.swap(true, Ordering::SeqCst) {
            return None;
        }
        error!(
            limit_s = TIME_LIMIT.as_secs(),
            "the self-test didn't finish in time"
        );
        let progress = self
            .progress
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let mut report = timeout_report(
            self.frontend_started.load(Ordering::SeqCst),
            cfg!(dev),
            progress,
        );
        add_run_details(
            &mut report,
            &self.root,
            self.started.elapsed(),
            Some(self.log_tail()),
        );
        if let Err(err) = write_report(&self.report_path, &report) {
            error!(path = %self.report_path.display(), error = %err, "couldn't write the self-test report");
        }
        Some(EXIT_TIMED_OUT)
    }

    fn log_tail(&self) -> Vec<String> {
        logging::recent_lines(&self.paths().log_dir, LOG_TAIL_LINES)
    }
}

/// The frontend's report and whether it passed. Anything but an object with `"ok": true`
/// fails; a report that isn't an object is wrapped in one that says so.
fn checked_report(report: Value) -> (Value, bool) {
    match report {
        Value::Object(fields) => {
            let passed = fields.get("ok") == Some(&Value::Bool(true));
            (Value::Object(fields), passed)
        }
        other => (
            json!({
                "ok": false,
                "error": "The frontend's report isn't a JSON object.",
                "report": other,
            }),
            false,
        ),
    }
}

/// What the watchdog writes: the frontend's latest progress, if it got that far. A development
/// build (`dev_build`) loads the UI from the dev server, the usual reason for one never starting.
fn timeout_report(frontend_started: bool, dev_build: bool, progress: Option<Value>) -> Value {
    let limit = TIME_LIMIT.as_secs();
    let error = if frontend_started {
        format!("The self-test didn't finish within {limit} s.")
    } else if dev_build {
        format!(
            "The frontend never asked for the self-test settings within {limit} s. This is a development build, which loads the UI from the dev server: start it with `pnpm dev`, or build with `pnpm tauri build --debug --no-bundle`."
        )
    } else {
        format!(
            "The frontend never asked for the self-test settings within {limit} s: the window didn't load, or its script failed."
        )
    };
    let mut report = Map::new();
    report.insert("ok".into(), Value::Bool(false));
    report.insert("timedOut".into(), Value::Bool(true));
    report.insert("error".into(), Value::String(error));
    report.insert("frontendStarted".into(), Value::Bool(frontend_started));
    if let Some(progress) = progress {
        report.insert("progress".into(), progress);
    }
    Value::Object(report)
}

/// Add what only the Rust side knows to an object report.
fn add_run_details(
    report: &mut Value,
    root: &Path,
    elapsed: Duration,
    log_tail: Option<Vec<String>>,
) {
    let Value::Object(fields) = report else {
        return;
    };
    fields.insert(
        "appElapsedMs".into(),
        json!(u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)),
    );
    fields.insert("tempDir".into(), json!(root.display().to_string()));
    if let Some(lines) = log_tail {
        fields.insert("logTail".into(), json!(lines));
    }
}

fn write_report(path: &Path, report: &Value) -> std::io::Result<()> {
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        fs::create_dir_all(dir)?;
    }
    let mut text = serde_json::to_string_pretty(report).map_err(std::io::Error::other)?;
    text.push('\n');
    fs::write(path, text)
}

/// Every file below `dir` (hidden ones too, symbolic links not followed), sorted by path. A
/// folder that doesn't exist has no files. `dir` must be inside `root`.
pub fn list_files(root: &Path, dir: &Path) -> CoreResult<Vec<ListedFile>> {
    let dir = match dir.canonicalize() {
        Ok(dir) => dir,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(CoreError::io("Couldn't open the folder.", err)),
    };
    if !dir.starts_with(root) {
        return Err(
            CoreError::invalid_input("The self-test only looks inside its own folder.")
                .with_detail(format!("{} is outside {}", dir.display(), root.display())),
        );
    }
    let mut files = Vec::new();
    let mut pending = vec![dir.clone()];
    while let Some(folder) = pending.pop() {
        let entries =
            fs::read_dir(&folder).map_err(|err| CoreError::io("Couldn't list a folder.", err))?;
        for entry in entries {
            let entry = entry.map_err(|err| CoreError::io("Couldn't list a folder.", err))?;
            let path = entry.path();
            let kind = entry
                .file_type()
                .map_err(|err| CoreError::io("Couldn't read a folder entry.", err))?;
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file() {
                let size = entry
                    .metadata()
                    .map_err(|err| CoreError::io("Couldn't read a file's size.", err))?
                    .len();
                let (width, height) = jpeg_size(&path).unzip();
                let relative = path.strip_prefix(&dir).unwrap_or(&path);
                files.push(ListedFile {
                    path: relative
                        .components()
                        .map(|part| part.as_os_str().to_string_lossy())
                        .collect::<Vec<_>>()
                        .join("/"),
                    size,
                    width,
                    height,
                });
            }
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

/// The displayed size of a `.jpg`/`.jpeg` file, read from its first [`JPEG_HEAD`] bytes.
fn jpeg_size(path: &Path) -> Option<(u32, u32)> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    if extension != "jpg" && extension != "jpeg" {
        return None;
    }
    let mut head = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(JPEG_HEAD)
        .read_to_end(&mut head)
        .ok()?;
    crop_source_size(&head, FileFormat::Jpeg)
}

/// Remove the temporary folder of a run that passed. Called when the app quits, after the
/// camera is closed and the log flushed.
pub fn clean_up(app: &AppHandle) {
    let Some(state) = app.try_state::<SelfTestState>() else {
        return;
    };
    let Some(test) = state.get() else {
        return;
    };
    if !test.passed.load(Ordering::SeqCst) {
        eprintln!(
            "OpenPTP self-test: kept the temporary folder {}",
            test.root.display()
        );
        return;
    }
    if let Err(err) = remove_folder(&test.root) {
        eprintln!(
            "OpenPTP self-test: couldn't remove the temporary folder {}: {err}",
            test.root.display()
        );
    }
}

/// Remove `path` and everything in it, and make sure it stays gone. Media work the UI started
/// (a viewer preloading the next preview) can still be finishing a cache write as the app
/// quits: that makes a removal fail with "directory not empty", or puts the cache folder back
/// just after it went. Either is tried again for a moment.
fn remove_folder(path: &Path) -> std::io::Result<()> {
    let mut last_error = None;
    for _ in 0..REMOVE_ATTEMPTS {
        match fs::remove_dir_all(path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => last_error = Some(err),
        }
        std::thread::sleep(REMOVE_RETRY);
        if !path.exists() {
            return Ok(());
        }
    }
    Err(last_error.unwrap_or_else(|| std::io::Error::other("something kept writing to it")))
}

// ---------------------------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------------------------

/// Whether this run is a self-test, and where it may write.
#[tauri::command]
pub async fn selftest_config(state: State<'_, SelfTestState>) -> Result<SelfTestConfig, CoreError> {
    Ok(state.get().map_or(
        SelfTestConfig {
            enabled: false,
            destination_dir: None,
        },
        |test| test.config(),
    ))
}

/// The frontend's report so far, written by the watchdog if the run never finishes.
#[tauri::command]
pub async fn selftest_progress(
    state: State<'_, SelfTestState>,
    report: Value,
) -> Result<(), CoreError> {
    state.require()?.record_progress(report);
    Ok(())
}

/// Every file below `dir`, which must be inside the self-test's temporary folder.
#[tauri::command]
pub async fn selftest_files(
    state: State<'_, SelfTestState>,
    dir: String,
) -> Result<Vec<ListedFile>, CoreError> {
    let root = state.require()?.root.clone();
    run_blocking(move || list_files(&root, Path::new(&dir))).await?
}

/// Write the final report and quit with its exit status.
#[tauri::command]
pub async fn selftest_finish(
    app: AppHandle,
    state: State<'_, SelfTestState>,
    report: Value,
) -> Result<(), CoreError> {
    if let Some(code) = state.require()?.finish(report) {
        app.exit(code);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_test(temp: &Path) -> (SelfTest, PathBuf) {
        let report = temp.join("out").join("report.json");
        (SelfTest::new(report.clone(), temp).unwrap(), report)
    }

    fn read(path: &Path) -> Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn a_run_gets_its_own_folders() {
        let temp = tempfile::tempdir().unwrap();
        let (test, _) = new_test(temp.path());
        let root = test.root().to_path_buf();
        assert!(root.starts_with(temp.path().canonicalize().unwrap()));
        assert!(root
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("openptp-selftest-"));
        let (again, _) = new_test(temp.path());
        assert_ne!(again.root(), root, "every run makes a folder of its own");
        assert_eq!(test.paths(), AppPaths::under(&root));
        assert!(test.destination_dir().is_dir());
        assert_eq!(
            test.config(),
            SelfTestConfig {
                enabled: true,
                destination_dir: Some(root.join("destination").display().to_string()),
            }
        );
        assert!(test.frontend_started.load(Ordering::SeqCst));
    }

    #[cfg(unix)]
    #[test]
    fn only_this_user_can_open_the_folder() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let (test, _) = new_test(temp.path());
        let mode = fs::metadata(test.root()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700, "{mode:o}");
    }

    #[cfg(unix)]
    #[test]
    fn never_takes_over_a_folder_or_link_that_is_already_there() {
        // Someone else's links under every name a predictable scheme (process id and the time
        // in milliseconds) could pick in the next few seconds.
        let temp = tempfile::tempdir().unwrap();
        let planted = temp.path().join("planted");
        fs::create_dir(&planted).unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis();
        for millis in now..now + 5000 {
            let name = format!("openptp-selftest-{}-{millis}", std::process::id());
            std::os::unix::fs::symlink(&planted, temp.path().join(name)).unwrap();
        }
        let (test, _) = new_test(temp.path());
        assert!(!fs::symlink_metadata(test.root())
            .unwrap()
            .file_type()
            .is_symlink());
        assert_ne!(test.root(), planted.canonicalize().unwrap());
        assert!(
            fs::read_dir(&planted).unwrap().next().is_none(),
            "nothing was put in someone else's folder"
        );
    }

    #[test]
    fn a_passing_report_exits_with_zero_once() {
        let temp = tempfile::tempdir().unwrap();
        let (test, path) = new_test(temp.path());
        let code = test.finish(json!({ "ok": true, "steps": [{ "name": "connect", "ok": true }] }));
        assert_eq!(code, Some(EXIT_PASSED));
        assert!(test.passed.load(Ordering::SeqCst));
        let written = read(&path);
        assert_eq!(written["ok"], true);
        assert_eq!(written["steps"][0]["name"], "connect");
        assert!(written["appElapsedMs"].is_u64());
        assert_eq!(written["tempDir"], test.root().display().to_string());
        assert!(
            written.get("logTail").is_none(),
            "no log for a run that passed"
        );
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("\n  \"ok\": true"), "pretty JSON: {text}");

        assert_eq!(
            test.finish(json!({ "ok": false })),
            None,
            "only the first report counts"
        );
        assert_eq!(read(&path)["ok"], true);
        assert_eq!(test.time_out(), None);
    }

    #[test]
    fn anything_but_ok_true_fails() {
        for report in [
            json!({ "ok": false }),
            json!({ "ok": "true" }),
            json!({ "steps": [] }),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let (test, path) = new_test(temp.path());
            assert_eq!(test.finish(report.clone()), Some(EXIT_FAILED), "{report}");
            assert!(!test.passed.load(Ordering::SeqCst));
            let written = read(&path);
            assert!(
                written["logTail"].is_array(),
                "a failed run carries its log"
            );
        }

        let (wrapped, passed) = checked_report(json!([1, 2]));
        assert!(!passed);
        assert_eq!(wrapped["ok"], false);
        assert_eq!(wrapped["report"], json!([1, 2]));
        assert!(wrapped["error"]
            .as_str()
            .unwrap()
            .contains("isn't a JSON object"));
    }

    #[test]
    fn an_unwritable_report_fails_the_run() {
        let temp = tempfile::tempdir().unwrap();
        // A folder where the report file should go.
        let path = temp.path().join("report.json");
        fs::create_dir(&path).unwrap();
        let test = SelfTest::new(path, temp.path()).unwrap();
        assert_eq!(test.finish(json!({ "ok": true })), Some(EXIT_FAILED));
        assert!(!test.passed.load(Ordering::SeqCst));
    }

    #[test]
    fn a_timeout_reports_the_progress_so_far() {
        let temp = tempfile::tempdir().unwrap();
        let (test, path) = new_test(temp.path());
        test.record_progress(json!({ "running": "load-catalog", "steps": [] }));
        assert_eq!(test.time_out(), Some(EXIT_TIMED_OUT));
        let written = read(&path);
        assert_eq!(written["ok"], false);
        assert_eq!(written["timedOut"], true);
        assert_eq!(written["frontendStarted"], false);
        assert!(written["error"]
            .as_str()
            .unwrap()
            .contains("never asked for the self-test settings"));
        assert_eq!(written["progress"]["running"], "load-catalog");
        assert!(written["logTail"].is_array());
        assert_eq!(test.finish(json!({ "ok": true })), None, "too late");
    }

    #[test]
    fn a_timeout_after_the_frontend_started() {
        let report = timeout_report(true, false, None);
        assert_eq!(report["frontendStarted"], true);
        assert!(report["error"]
            .as_str()
            .unwrap()
            .starts_with("The self-test didn't finish within 180 s."));
        assert!(report.get("progress").is_none());
    }

    #[test]
    fn a_development_build_points_at_the_dev_server() {
        let report = timeout_report(false, true, None);
        let error = report["error"].as_str().unwrap();
        assert!(error.contains("development build"), "{error}");
        assert!(
            error.contains("pnpm tauri build --debug --no-bundle"),
            "{error}"
        );
        let built = timeout_report(false, false, None);
        assert!(!built["error"]
            .as_str()
            .unwrap()
            .contains("development build"));
    }

    #[test]
    fn lists_files_with_jpeg_sizes() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let dir = root.join("destination");
        fs::create_dir_all(dir.join("2026-11-04")).unwrap();
        let exif = openptp_core::imaging::fixtures::FixtureExif {
            orientation: 6,
            ..Default::default()
        };
        let jpeg = openptp_core::imaging::fixtures::synthetic_jpeg(60, 40, 1, &exif);
        fs::write(dir.join("2026-11-04").join("IMG_1001.JPG"), &jpeg).unwrap();
        fs::write(dir.join(".IMG_1002.JPG.openptp-part"), b"partial").unwrap();
        fs::write(dir.join("notes.txt"), b"hello").unwrap();

        let files = list_files(&root, &dir).unwrap();
        assert_eq!(
            files,
            [
                ListedFile {
                    path: ".IMG_1002.JPG.openptp-part".into(),
                    size: 7,
                    width: None,
                    height: None,
                },
                ListedFile {
                    path: "2026-11-04/IMG_1001.JPG".into(),
                    size: jpeg.len() as u64,
                    // Stored 60x40, displayed upright.
                    width: Some(40),
                    height: Some(60),
                },
                ListedFile {
                    path: "notes.txt".into(),
                    size: 5,
                    width: None,
                    height: None,
                },
            ]
        );
        assert!(list_files(&root, &dir.join("missing")).unwrap().is_empty());
    }

    #[test]
    fn listing_stays_inside_the_temporary_folder() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("root");
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        for outside in [temp.path().to_path_buf(), root.join("..")] {
            let err = list_files(&root, &outside).unwrap_err();
            assert_eq!(
                err.kind,
                openptp_core::ErrorKind::InvalidInput,
                "{outside:?}"
            );
        }
    }

    #[test]
    fn removes_the_temporary_folder() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("openptp-selftest-1-2");
        fs::create_dir_all(root.join("cache").join("media")).unwrap();
        fs::write(root.join("cache").join("media").join("x.jpg"), b"x").unwrap();
        remove_folder(&root).unwrap();
        assert!(!root.exists());
        remove_folder(&root).expect("a folder that's already gone is fine");
    }

    #[test]
    fn off_without_the_variable() {
        let state = SelfTestState(None);
        assert!(state.paths().is_none());
        assert!(state.require().is_err());
        state.begin();
    }
}
