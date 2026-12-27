//! xTool's full material library, kept on this computer. A background task loads
//! the stored copy, then checks xTool's list. A failed update keeps the copy.
use super::*;
use crate::material_catalogue::Catalogue;
use crate::material_download::{DownloadPhase, fetch_library};
use crate::material_provider::MaterialCancellation;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MaterialLibraryStatus {
    pub running: bool,
    /// Materials fetched so far and in all, once the list is read.
    pub progress: Option<(usize, usize)>,
    /// Materials in the library; 0 until it is on this computer.
    pub materials: usize,
    pub error: Option<String>,
}

/// Whether both hold the same materials with the same settings.
fn same_materials(a: &Catalogue, b: &Catalogue) -> bool {
    a.materials.len() == b.materials.len()
        && a.materials.iter().zip(&b.materials).all(|(a, b)| {
            a.id == b.id
                && a.source_detail_sha256 == b.source_detail_sha256
                && a.raw_list == b.raw_list
        })
}

impl SessionHandle {
    /// Update the library in the background: every material when `full`,
    /// otherwise new materials and those whose listing changed. False when an
    /// update is running or this session has no material service.
    pub fn update_material_library(&self, full: bool) -> bool {
        let mut state = self.state.lock();
        let Some(provider) = state.library.material_provider.clone() else {
            return false;
        };
        let Ok(claim) = self.work.library.claim() else {
            return false;
        };
        claim.held_here(false);
        let status = &mut state.library.material_library;
        status.running = true;
        status.progress = None;
        status.error = None;
        drop(state);
        let handle = self.clone();
        self.work.library.spawn(move || {
            claim.held_here(true);
            let result = handle.run_library_update(provider.as_ref(), &claim, full);
            let mut state = handle.state.lock();
            let status = &mut state.library.material_library;
            status.running = false;
            status.progress = None;
            status.error = result.err();
        })
    }

    fn run_library_update(
        &self,
        provider: &dyn crate::material_provider::MaterialProvider,
        claim: &work::Claim,
        full: bool,
    ) -> Result<(), String> {
        let (path, mut current) = {
            let state = self.state.lock();
            let controller = &state.document.controller;
            (
                controller.application_storage().map(Path::to_owned),
                controller.material_library(),
            )
        };
        if current.is_none()
            && let Some(path) = &path
        {
            // An unreadable copy is replaced by a new download.
            current = crate::application_storage::load_catalogue(path)
                .unwrap_or_default()
                .filter(|library| library.provenance.complete_for_query)
                .map(Arc::new);
            if let Some(library) = &current {
                self.install_library(library.clone(), claim)?;
            }
        }
        let cancel = MaterialCancellation(claim.cancel.clone());
        let library = fetch_library(
            provider,
            &cancel,
            current.as_deref().filter(|_| !full),
            |update| {
                let progress = update
                    .total
                    .filter(|_| update.phase == DownloadPhase::Details)
                    .map(|total| (update.completed, total));
                let mut state = self.state.lock();
                let status = &mut state.library.material_library;
                // Each change publishes a snapshot to the window.
                if progress.is_some_and(|(completed, _)| completed % 20 == 0) {
                    status.progress = progress;
                }
                true
            },
        )?;
        if current.is_some_and(|current| same_materials(&current, &library)) {
            return Ok(());
        }
        if let Some(path) = &path {
            crate::application_storage::save_catalogue(path, &library)
                .map_err(|error| error.to_string())?;
        }
        self.install_library(Arc::new(library), claim)
    }

    fn install_library(&self, library: Arc<Catalogue>, claim: &work::Claim) -> Result<(), String> {
        let digest = library.snapshot_sha256().map_err(|e| e.to_string())?;
        let mut state = self.state.lock();
        claim
            .check()
            .map_err(|_| "Material library update cancelled".to_owned())?;
        state.library.material_library.materials = library.materials.len();
        state
            .document
            .controller
            .install_material_library(library, digest);
        Ok(())
    }
}
