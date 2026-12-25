//! Shows received files and folders in the file manager of the system. Nothing here
//! opens a received file, because it could be a program.
use std::{
    io,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use serde::Serialize;
use tauri::State;

use crate::backend::{Backend, api::ApiError};

#[derive(Debug, PartialEq)]
enum Target {
    /// Selected in the directory that contains it.
    Item(PathBuf),
    /// Opened because the item is no longer in it.
    Directory(PathBuf),
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Shown {
    Item,
    Directory,
}

/// The interface names only the transfer. The path comes from the history.
#[tauri::command]
pub async fn open_location(
    backend: State<'_, Arc<Backend>>,
    id: String,
) -> Result<Shown, ApiError> {
    let received = backend.api()?.received_location(&id).await?;
    tauri::async_runtime::spawn_blocking(move || {
        let target = find(Path::new(&received.location), &received.filename)?;
        show(&target).map_err(|error| ApiError {
            detail: Some(error.to_string()),
            ..ApiError::new("file_manager", "Could not open the file manager.")
        })?;
        Ok(match target {
            Target::Item(_) => Shown::Item,
            Target::Directory(_) => Shown::Directory,
        })
    })
    .await
    .map_err(|_| ApiError::new("file_manager", "Could not open the file manager."))?
}

fn find(directory: &Path, name: &str) -> Result<Target, ApiError> {
    let mut components = Path::new(name).components();
    if !directory.is_absolute()
        || !matches!(components.next(), Some(Component::Normal(only)) if only == name)
        || components.next().is_some()
    {
        return Err(ApiError::INVALID_RESPONSE);
    }
    let item = directory.join(name);
    // A link counts as the item, even if its target is missing.
    if item.symlink_metadata().is_ok() {
        Ok(Target::Item(item))
    } else if directory.is_dir() {
        Ok(Target::Directory(directory.to_owned()))
    } else {
        Err(ApiError::new(
            "location_missing",
            "The folder of this transfer was moved or deleted.",
        ))
    }
}

#[cfg(windows)]
fn show(target: &Target) -> io::Result<()> {
    use windows::{
        Win32::{
            System::Com::{
                COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree,
                CoUninitialize,
            },
            UI::{
                Shell::{
                    Common::ITEMIDLIST, SHOpenFolderAndSelectItems, SHParseDisplayName,
                    ShellExecuteW,
                },
                WindowsAndMessaging::SW_SHOWNORMAL,
            },
        },
        core::{HSTRING, w},
    };

    struct Com(bool);
    impl Drop for Com {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: It balances the successful initialization on this thread.
                unsafe { CoUninitialize() };
            }
        }
    }

    struct ItemId(*mut ITEMIDLIST);
    impl Drop for ItemId {
        fn drop(&mut self) {
            // SAFETY: The shell allocated the list, and nothing uses it any more.
            unsafe { CoTaskMemFree(Some(self.0.cast())) };
        }
    }

    // SAFETY: The thread belongs to this call. The shell also works in another
    // kind of apartment, which this call must not leave.
    let _com = Com(unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok()
    });
    match target {
        Target::Item(path) => {
            let mut item = ItemId(std::ptr::null_mut());
            // SAFETY: The name and the list outlive both calls. Without children,
            // the shell opens the parent directory and selects the item in it.
            unsafe {
                SHParseDisplayName(&HSTRING::from(path.as_path()), None, &mut item.0, 0, None)?;
                SHOpenFolderAndSelectItems(item.0, None, 0)?;
            }
            Ok(())
        }
        Target::Directory(path) => {
            // SAFETY: Both strings outlive the call. Only a directory has this verb.
            let result = unsafe {
                ShellExecuteW(
                    None,
                    w!("explore"),
                    &HSTRING::from(path.as_path()),
                    None,
                    None,
                    SW_SHOWNORMAL,
                )
            };
            // Greater values stand for success.
            if result.0 as usize > 32 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn show(target: &Target) -> io::Result<()> {
    let mut command = std::process::Command::new("/usr/bin/open");
    match target {
        Target::Item(path) => command.arg("-R").arg(path),
        Target::Directory(path) => command.args(["-a", "Finder"]).arg(path),
    };
    let status = command.status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("Finder did not start: {status}")))
    }
}

#[cfg(target_os = "linux")]
fn show(target: &Target) -> io::Result<()> {
    use gio::{
        AppInfo, AppLaunchContext, BusType, Cancellable, DBusCallFlags, File, glib::Error,
        glib::prelude::ToVariant, prelude::FileExt,
    };

    const SERVICE: &str = "org.freedesktop.FileManager1";
    const REPLY_TIMEOUT: i32 = 5000;

    let (method, path) = match target {
        Target::Item(path) => ("ShowItems", path),
        Target::Directory(path) => ("ShowFolders", path),
    };
    let shown = gio::bus_get_sync(BusType::Session, Cancellable::NONE).and_then(|bus| {
        let uris = vec![File::for_path(path).uri().to_string()];
        bus.call_sync(
            Some(SERVICE),
            "/org/freedesktop/FileManager1",
            SERVICE,
            method,
            Some(&(uris, "").to_variant()),
            None,
            DBusCallFlags::NONE,
            REPLY_TIMEOUT,
            Cancellable::NONE,
        )
    });
    // Not every file manager has this service. The others can open the directory.
    let directory = match target {
        Target::Item(path) => path.parent().unwrap_or(path),
        Target::Directory(path) => path,
    };
    shown
        .map(drop)
        .or_else(|_: Error| {
            AppInfo::launch_default_for_uri(
                &File::for_path(directory).uri(),
                None::<&AppLaunchContext>,
            )
        })
        .map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_moved_item_leads_to_its_directory_and_other_names_are_refused() {
        let directory =
            std::env::temp_dir().join(format!("onyx-location-test-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let name = "Zażółć (1) & co.exe";
        let item = directory.join(name);
        fs::write(&item, b"").unwrap();
        assert_eq!(find(&directory, name), Ok(Target::Item(item.clone())));
        fs::remove_file(&item).unwrap();
        assert_eq!(
            find(&directory, name),
            Ok(Target::Directory(directory.clone()))
        );
        for invalid in ["", ".", "..", "../a", "a/b", "a/", "/a"] {
            assert_eq!(find(&directory, invalid), Err(ApiError::INVALID_RESPONSE));
        }
        assert_eq!(
            find(Path::new("relative"), name),
            Err(ApiError::INVALID_RESPONSE)
        );
        fs::remove_dir(&directory).unwrap();
        assert_eq!(
            find(&directory, name).unwrap_err().code,
            "location_missing"
        );
    }
}
