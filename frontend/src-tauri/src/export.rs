use std::path::{Path, PathBuf};
use std::sync::Arc;

use tauri::{State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

use crate::backend::{
    Backend,
    api::ApiError,
    model::{ExportFormat, HistoryFilter, ReportFormat},
};

/// Ask where to save the history and let the backend write the file. Returns the number
/// of exported entries, or nothing if the user has cancelled.
#[tauri::command]
pub async fn export_history(
    backend: State<'_, Arc<Backend>>,
    window: WebviewWindow,
    filter: HistoryFilter,
    format: ExportFormat,
) -> Result<Option<u64>, ApiError> {
    let api = backend.api()?;
    let (extension, description) = match format {
        ExportFormat::Csv => ("csv", "CSV table"),
        ExportFormat::Json => ("json", "JSON document"),
    };
    let Some(path) =
        choose_target(window, "Export history", "onyx-history", extension, description).await?
    else {
        return Ok(None);
    };
    api.export_history(filter, text(&path)?, format).await.map(Some)
}

/// Save what is known about the connection to a device. Returns whether a file was written.
#[tauri::command]
pub async fn export_link_report(
    backend: State<'_, Arc<Backend>>,
    window: WebviewWindow,
    fingerprint: String,
    format: ReportFormat,
    anonymous: bool,
) -> Result<bool, ApiError> {
    let api = backend.api()?;
    let (extension, description) = match format {
        ReportFormat::Txt => ("txt", "Text document"),
        ReportFormat::Json => ("json", "JSON document"),
    };
    let title = "Save the diagnostic report";
    let Some(path) =
        choose_target(window, title, "onyx-link-report", extension, description).await?
    else {
        return Ok(false);
    };
    api.export_link_report(&fingerprint, text(&path)?, format, anonymous)
        .await
        .map(|()| true)
}

fn text(path: &Path) -> Result<&str, ApiError> {
    path.to_str()
        .ok_or(ApiError::new("export", "Unsupported path encoding."))
}

/// Ask for a file name. Returns nothing if the user has cancelled.
async fn choose_target(
    window: WebviewWindow,
    title: &'static str,
    name: &'static str,
    extension: &'static str,
    description: &'static str,
) -> Result<Option<PathBuf>, ApiError> {
    let path = tauri::async_runtime::spawn_blocking(move || {
        window
            .dialog()
            .file()
            .set_parent(&window)
            .set_title(title)
            .set_file_name(format!("{name}.{extension}"))
            .add_filter(description, &[extension])
            .blocking_save_file()
    })
    .await
    .map_err(|_| ApiError::new("export", "Could not open the save dialog."))?;
    let Some(path) = path else {
        return Ok(None);
    };
    let mut path = path
        .into_path()
        .map_err(|_| ApiError::new("export", "Choose a local file."))?;
    // Not every desktop adds the extension of the selected filter.
    if path.extension().is_none() {
        path.set_extension(extension);
        if path.exists() {
            // The dialog has asked about replacing another name.
            return Err(ApiError::new(
                "export",
                "A file with this name already exists. Choose another name.",
            ));
        }
    }
    Ok(Some(path))
}
