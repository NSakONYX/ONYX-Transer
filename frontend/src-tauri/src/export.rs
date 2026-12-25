use std::sync::Arc;

use tauri::{State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

use crate::backend::{
    Backend,
    api::ApiError,
    model::{ExportFormat, HistoryFilter},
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
    let path = tauri::async_runtime::spawn_blocking(move || {
        window
            .dialog()
            .file()
            .set_parent(&window)
            .set_title("Export history")
            .set_file_name(format!("onyx-history.{extension}"))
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
    let path = path
        .to_str()
        .ok_or(ApiError::new("export", "Unsupported path encoding."))?;
    api.export_history(filter, path, format).await.map(Some)
}
