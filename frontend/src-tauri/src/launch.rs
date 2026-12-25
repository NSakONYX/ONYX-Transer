//! Files and folders that a file manager passes with “Send with ONYX”.
//!
//! The command line is `onyx-transfer-desktop --send PATH...`. Everything after the
//! option is a path, also if it looks like another option. Paths are only shown in the
//! send view, where the user chooses a device and confirms. They never reach a shell.
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use tauri::{AppHandle, Emitter, Manager, State};

use crate::tray;

const OPTION: &str = "--send";
const SHARED_EVENT: &str = "paths-shared";
/// More than one selection can hold, so that the interface can explain its limits.
const MAX_PATHS: usize = 1024;

/// Paths that the interface has not taken yet.
#[derive(Default)]
pub struct SharedPaths(Mutex<Vec<String>>);

impl SharedPaths {
    fn add(&self, paths: Vec<String>) -> bool {
        let mut waiting = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let free = MAX_PATHS - waiting.len();
        waiting.extend(paths.into_iter().take(free));
        !waiting.is_empty()
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// Return the paths in the arguments of a process that was started in a directory.
fn paths(arguments: impl IntoIterator<Item = String>, directory: &Path) -> Vec<String> {
    let mut arguments = arguments.into_iter().skip(1);
    if arguments.next().as_deref() != Some(OPTION) {
        return Vec::new();
    }
    arguments
        .filter(|path| !path.is_empty() && !path.contains('\0'))
        // An absolute path replaces the directory.
        .map(|path| directory.join(path).to_string_lossy().into_owned())
        .collect()
}

/// Remember the paths from the command line of this process.
pub fn initialize(app: &AppHandle) {
    // A name that is not valid Unicode cannot be sent. It is shown as a missing file.
    let arguments = std::env::args_os().map(|argument| argument.to_string_lossy().into_owned());
    let directory = std::env::current_dir().unwrap_or_default();
    app.state::<SharedPaths>().add(paths(arguments, &directory));
}

/// The app was started again. This process stays the only one and shows its window.
pub fn started_again(app: &AppHandle, arguments: Vec<String>, directory: String) {
    tray::show_window(app);
    let shared = paths(arguments, Path::new(&directory));
    if !shared.is_empty() && app.state::<SharedPaths>().add(shared) {
        let _ = app.emit_to("main", SHARED_EVENT, ());
    }
}

#[tauri::command]
pub fn take_shared_paths(shared: State<'_, SharedPaths>) -> Vec<String> {
    shared.take()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(arguments: &[&str]) -> Vec<String> {
        let directory = if cfg!(windows) { r"C:\work" } else { "/work" };
        paths(arguments.iter().map(ToString::to_string), Path::new(directory))
    }

    #[test]
    fn everything_after_the_option_is_a_path() {
        let absolute = if cfg!(windows) {
            [r"C:\My files\Zażółć 東京 & (1) %PATH%.txt", r"C:\--help", r"\\server\share\a;b"]
        } else {
            ["/My files/Zażółć 東京 & (1) $HOME.txt", "/--help", "/a;b|`id`"]
        };
        let mut arguments = vec!["onyx", "--send"];
        arguments.extend(absolute);
        assert_eq!(parse(&arguments), absolute);
        let separator = std::path::MAIN_SEPARATOR;
        let directory = if cfg!(windows) { r"C:\work" } else { "/work" };
        assert_eq!(
            parse(&["onyx", "--send", "--send", "", "-rf", "a\0b"]),
            [
                format!("{directory}{separator}--send"),
                format!("{directory}{separator}-rf")
            ]
        );
    }

    #[test]
    fn other_arguments_add_nothing() {
        for arguments in [
            &["onyx"][..],
            &["onyx", "/etc/passwd"],
            &["onyx", "--other", "--send", "/etc/passwd"],
            &["onyx", "--send"],
            &[],
        ] {
            assert!(parse(arguments).is_empty(), "{arguments:?}");
        }
    }

    #[test]
    fn paths_accumulate_up_to_a_limit_until_they_are_taken() {
        let shared = SharedPaths::default();
        assert!(!shared.add(Vec::new()));
        assert!(shared.add(vec!["a".into()]));
        assert!(shared.add(vec!["b".into(); 2 * MAX_PATHS]));
        let taken = shared.take();
        assert_eq!((taken.len(), taken[0].as_str()), (MAX_PATHS, "a"));
        assert!(shared.take().is_empty());
    }
}
