//! Logging: a daily rolling file in the app's log folder, plus stderr in debug builds.
//!
//! The filter is `RUST_LOG` when it is set and valid, otherwise [`DEFAULT_FILTER`]. Timestamps
//! are local time with the UTC offset, so "it failed at 3 pm" can be found in the file. Files
//! are named `openptp.log.<UTC date>` and the newest [`KEEP_FILES`] are kept.
//!
//! The file is written from a background thread: [`flush`] must run before the process exits
//! or the last lines can be lost.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use tracing::{error, warn};
use tracing_appender::non_blocking::{NonBlocking, NonBlockingBuilder, WorkerGuard};
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::fmt::time::ChronoLocal;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{fmt, EnvFilter};

/// OpenPTP's own crates at debug level, everything else (Tauri, wry, USB) at info. `nusb` logs
/// every USB device it opens while listing at info, so only its warnings are kept.
pub const DEFAULT_FILTER: &str =
    "info,openptp=debug,openptp_lib=debug,openptp_core=debug,mtp_rs=info,nusb=warn";
/// Log files are `openptp.log.YYYY-MM-DD`.
pub const FILE_PREFIX: &str = "openptp.log";
/// Days of logs kept on disk.
const KEEP_FILES: usize = 14;
/// How much of the end of a log file [`recent_lines`] reads; far more than the lines it keeps.
const TAIL_BYTES: u64 = 256 * 1024;
/// Local time to the millisecond with the offset: "2026-11-04T15:02:11.348+11:00".
const TIME_FORMAT: &str = "%Y-%m-%dT%H:%M:%S%.3f%:z";

/// Keeps the file writer's background thread alive until [`flush`].
static FILE_WRITER: Mutex<Option<WorkerGuard>> = Mutex::new(None);

/// Install the global subscriber and the panic hook. Never fails: without a usable log folder
/// it logs to stderr only. Does nothing (apart from the file setup) when a subscriber is
/// already installed.
pub fn init(log_dir: &Path) {
    let (filter, filter_problem) = filter_from(std::env::var("RUST_LOG").ok().as_deref());
    let (file_layer, file_problem) = match file_writer(log_dir) {
        Ok(writer) => (
            Some(
                fmt::layer()
                    .with_writer(writer)
                    .with_ansi(false)
                    .with_timer(timer()),
            ),
            None,
        ),
        Err(problem) => (None, Some(problem)),
    };
    let stderr_layer = (cfg!(debug_assertions) || file_layer.is_none()).then(|| {
        fmt::layer()
            .with_writer(std::io::stderr)
            .with_timer(timer())
    });
    let installed = tracing_subscriber::registry()
        .with(filter)
        .with(file_layer)
        .with(stderr_layer)
        .try_init()
        .is_ok();
    if !installed {
        return;
    }
    install_panic_hook();
    if let Some(problem) = filter_problem {
        warn!("{problem}");
    }
    if let Some(problem) = file_problem {
        warn!(
            dir = %log_dir.display(),
            %problem,
            "couldn't open the log file; logging to stderr only"
        );
    }
}

/// Write out everything logged so far and stop the file writer. Call once, when quitting.
pub fn flush() {
    let guard = FILE_WRITER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    drop(guard);
}

/// Log files in `dir`, newest first.
pub fn log_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let dated_prefix = format!("{FILE_PREFIX}.");
    let mut files: Vec<(String, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            name.starts_with(&dated_prefix)
                .then(|| (name, entry.path()))
        })
        .collect();
    // The date in the name sorts chronologically.
    files.sort_by(|a, b| b.0.cmp(&a.0));
    files.into_iter().map(|(_, path)| path).collect()
}

/// The file being written now (the newest one).
pub fn current_log_file(dir: &Path) -> Option<PathBuf> {
    log_files(dir).into_iter().next()
}

/// The last `max_lines` log lines, oldest first, reaching into older files when the newest one
/// is short (just after midnight UTC).
pub fn recent_lines(dir: &Path, max_lines: usize) -> Vec<String> {
    let mut lines: VecDeque<String> = VecDeque::with_capacity(max_lines);
    for file in log_files(dir) {
        let wanted = max_lines - lines.len();
        if wanted == 0 {
            break;
        }
        match tail_of_file(&file, wanted) {
            Ok(tail) => {
                for line in tail.into_iter().rev() {
                    lines.push_front(line);
                }
            }
            Err(err) => warn!(file = %file.display(), error = %err, "couldn't read a log file"),
        }
    }
    lines.into()
}

fn timer() -> ChronoLocal {
    ChronoLocal::new(TIME_FORMAT.to_string())
}

/// The filter to use and, when `RUST_LOG` had to be ignored, why.
fn filter_from(value: Option<&str>) -> (EnvFilter, Option<String>) {
    match value.map(str::trim).filter(|value| !value.is_empty()) {
        None => (EnvFilter::new(DEFAULT_FILTER), None),
        Some(value) => match EnvFilter::try_new(value) {
            Ok(filter) => (filter, None),
            Err(err) => (
                EnvFilter::new(DEFAULT_FILTER),
                Some(format!(
                    "RUST_LOG={value:?} isn't a valid log filter ({err}); using the default"
                )),
            ),
        },
    }
}

fn file_writer(dir: &Path) -> Result<NonBlocking, String> {
    std::fs::create_dir_all(dir).map_err(|err| err.to_string())?;
    let appender = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(FILE_PREFIX)
        .max_log_files(KEEP_FILES)
        .build(dir)
        .map_err(|err| err.to_string())?;
    let (writer, guard) = NonBlockingBuilder::default()
        .thread_name("openptp-log")
        .finish(appender);
    *FILE_WRITER.lock().unwrap_or_else(PoisonError::into_inner) = Some(guard);
    Ok(writer)
}

/// Log every panic, with a backtrace, before the default hook prints it.
fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let backtrace = std::backtrace::Backtrace::force_capture();
        error!(target: "openptp_lib::panic", "{info}\n{backtrace}");
        previous(info);
    }));
}

/// Up to `max_lines` complete lines from the end of `path`, oldest first.
fn tail_of_file(path: &Path, max_lines: usize) -> std::io::Result<Vec<String>> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let start = len.saturating_sub(TAIL_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(TAIL_BYTES).read_to_end(&mut bytes)?;
    Ok(last_lines(&bytes, start > 0, max_lines))
}

/// The last `max_lines` non-empty lines of `bytes`. `starts_mid_line` drops the first line,
/// which is cut off when reading starts part-way into a file.
fn last_lines(bytes: &[u8], starts_mid_line: bool, max_lines: usize) -> Vec<String> {
    let text = String::from_utf8_lossy(bytes);
    let mut lines: Vec<&str> = text.split('\n').collect();
    if starts_mid_line && !lines.is_empty() {
        lines.remove(0);
    }
    let lines: Vec<&str> = lines
        .into_iter()
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .filter(|line| !line.trim().is_empty())
        .collect();
    let skip = lines.len().saturating_sub(max_lines);
    lines[skip..].iter().map(|line| line.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn default_filter_unless_rust_log_is_valid() {
        let (filter, problem) = filter_from(None);
        assert_eq!(
            filter.to_string(),
            EnvFilter::new(DEFAULT_FILTER).to_string()
        );
        assert!(problem.is_none());

        let (_, problem) = filter_from(Some("   "));
        assert!(problem.is_none(), "blank is the same as unset");

        let (filter, problem) = filter_from(Some("warn,openptp_core=trace"));
        assert!(problem.is_none());
        assert!(filter.to_string().contains("openptp_core=trace"));

        let (filter, problem) = filter_from(Some("openptp_core=loud"));
        assert_eq!(
            filter.to_string(),
            EnvFilter::new(DEFAULT_FILTER).to_string()
        );
        assert!(problem.unwrap().contains("openptp_core=loud"));
    }

    #[test]
    fn default_filter_parses() {
        assert!(EnvFilter::try_new(DEFAULT_FILTER).is_ok());
    }

    #[test]
    fn last_lines_of_a_buffer() {
        let text = b"one\ntwo\r\n\nthree\nfour\n";
        assert_eq!(last_lines(text, false, 10), ["one", "two", "three", "four"]);
        assert_eq!(last_lines(text, false, 2), ["three", "four"]);
        assert_eq!(last_lines(text, true, 10), ["two", "three", "four"]);
        assert_eq!(last_lines(b"", false, 5), Vec::<String>::new());
        assert_eq!(last_lines(b"no newline", false, 5), ["no newline"]);
    }

    #[test]
    fn tail_skips_the_partial_first_line_of_a_big_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("openptp.log.2026-11-04");
        let line = "x".repeat(99);
        let mut text = String::new();
        for n in 0..4000 {
            text.push_str(&format!("{n:05} {line}\n"));
        }
        fs::write(&path, &text).unwrap();
        let tail = tail_of_file(&path, 3).unwrap();
        assert_eq!(tail.len(), 3);
        assert!(tail[0].starts_with("03997 "));
        assert!(tail[2].starts_with("03999 "));
        let all = tail_of_file(&path, usize::MAX).unwrap();
        assert!(all.len() < 4000, "only the end of the file is read");
        assert!(all.iter().all(|l| l.len() == 105), "no cut-off lines");
    }

    #[test]
    fn recent_lines_span_rotated_files() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("openptp.log.2026-11-02"), "a1\na2\n").unwrap();
        fs::write(dir.path().join("openptp.log.2026-11-03"), "b1\nb2\nb3\n").unwrap();
        fs::write(dir.path().join("openptp.log.2026-11-04"), "c1\n").unwrap();
        fs::write(dir.path().join("other.txt"), "ignored\n").unwrap();
        fs::write(dir.path().join("openptp.log"), "not a dated file\n").unwrap();
        fs::create_dir(dir.path().join("openptp.log.2026-11-05")).unwrap();

        assert_eq!(
            current_log_file(dir.path()),
            Some(dir.path().join("openptp.log.2026-11-04"))
        );
        assert_eq!(recent_lines(dir.path(), 3), ["b2", "b3", "c1"]);
        assert_eq!(
            recent_lines(dir.path(), 100),
            ["a1", "a2", "b1", "b2", "b3", "c1"]
        );
        assert_eq!(recent_lines(dir.path(), 0), Vec::<String>::new());
    }

    #[test]
    fn no_log_folder() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing");
        assert!(log_files(&missing).is_empty());
        assert_eq!(current_log_file(&missing), None);
        assert!(recent_lines(&missing, 200).is_empty());
    }
}
