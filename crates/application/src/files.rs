//! Use cases for browsing and managing generated outputs and model files.

use crate::acquisition::PortFuture;
use domain::{
    acquisition::Category,
    shared::{RelativePath, SafeName},
};

/// An output or model file in a managed directory.
pub struct FileInfo {
    /// Path relative to the managed directory.
    pub path: RelativePath,
    /// Size in bytes.
    pub size: u64,
    /// Last modification time in Unix milliseconds.
    pub mtime_ms: u64,
}

/// The directory whose files are being managed.
#[derive(Clone, Copy)]
pub enum FileScope<'a> {
    /// Generated outputs.
    Outputs,
    /// One model category.
    Library(&'a Category),
}

/// Failure to access a managed file.
#[derive(Debug)]
pub enum FileError {
    /// File missing, outside its root, or an unsupported file type.
    Missing,
    /// A different file already has the destination name.
    Conflict,
    /// A filesystem operation failed.
    Io,
}

/// Managed file metadata and mutation operations.
pub trait ManagedFiles: Send + Sync {
    /// Lists regular files beneath the requested directory in file-name order.
    fn list<'a>(
        &'a self,
        scope: FileScope<'a>,
        directory: Option<&'a RelativePath>,
    ) -> PortFuture<'a, Result<Vec<FileInfo>, FileError>>;

    /// Removes one file.
    fn delete<'a>(
        &'a self,
        scope: FileScope<'a>,
        path: &'a RelativePath,
    ) -> PortFuture<'a, Result<(), FileError>>;

    /// Renames a model file within its directory, without replacing another entry.
    fn rename<'a>(
        &'a self,
        category: &'a Category,
        path: &'a RelativePath,
        new_name: &'a SafeName,
    ) -> PortFuture<'a, Result<FileInfo, FileError>>;
}

/// Browses generated outputs or a category of installed models.
pub struct BrowseFiles<'a>(pub &'a dyn ManagedFiles);

impl BrowseFiles<'_> {
    /// Retrieves the files visible under the given directory.
    pub async fn execute(
        &self,
        scope: FileScope<'_>,
        directory: Option<&RelativePath>,
    ) -> Result<Vec<FileInfo>, FileError> {
        self.0.list(scope, directory).await
    }
}

/// Removes a single generated output or installed model.
pub struct DeleteFile<'a>(pub &'a dyn ManagedFiles);

impl DeleteFile<'_> {
    /// Deletes the file in the given scope.
    pub async fn execute(
        &self,
        scope: FileScope<'_>,
        path: &RelativePath,
    ) -> Result<(), FileError> {
        self.0.delete(scope, path).await
    }
}

/// Changes the basename of a model file.
pub struct RenameModel<'a>(pub &'a dyn ManagedFiles);

impl RenameModel<'_> {
    /// Returns the new file metadata if the rename succeeds.
    pub async fn execute(
        &self,
        category: &Category,
        path: &RelativePath,
        new_name: &SafeName,
    ) -> Result<FileInfo, FileError> {
        self.0.rename(category, path, new_name).await
    }
}
