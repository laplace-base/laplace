//! What a window asks the webview for: the microphone, the camera, the screen, the place, the
//! notifications. Only the microphone and the camera are ever given, each by a permission of its
//! own — `microphone`, `camera` — and only to the window of a lapp whose frontend has it. The
//! permission is read on every request, so a change of the decisions needs neither a stop nor a
//! reload. The launcher window gets nothing. A refusal is a warning of the log; the user is not told
//! of it.

use laplace_settings::lapp::access::FrontPermission;
use tauri::webview::{PermissionKind, PermissionResponse};

use crate::State;
use crate::lapps::{LappError, LappsManager};

/// Why a window is not given what it asks for.
#[derive(Debug, thiserror::Error)]
pub enum Refusal {
    #[error("only the microphone and the camera are given to a window")]
    Kind,

    #[error("it is not the window of a lapp")]
    NotLapp,

    #[error(transparent)]
    Lapp(#[from] LappError),
}

/// The permission of a frontend that gives its window `kind`, if any does.
pub fn permission_of(kind: PermissionKind) -> Option<FrontPermission> {
    match kind {
        PermissionKind::Microphone => Some(FrontPermission::Microphone),
        PermissionKind::Camera => Some(FrontPermission::Camera),
        _ => None,
    }
}

/// Whether the window `window_label` is given `kind`: the permission it is given by.
pub fn decide(lapps: &LappsManager, window_label: &str, kind: PermissionKind) -> Result<FrontPermission, Refusal> {
    let permission = permission_of(kind).ok_or(Refusal::Kind)?;
    let entry = lapps.get_entry(window_label).ok_or(Refusal::NotLapp)?;
    entry.lapp().check_device(permission)?;
    Ok(permission)
}

/// The answer to the webview of the window `window_label` that asks for `kind`.
pub fn respond(state: &State, window_label: &str, kind: PermissionKind) -> PermissionResponse {
    // Locking the pointer gives a page nothing of the user: it is left to the webview.
    if kind == PermissionKind::PointerLock {
        return PermissionResponse::Default;
    }

    match decide(&state.lapps, window_label, kind) {
        Ok(permission) => {
            log::debug!("Lapp '{window_label}' is given the {}", permission.as_str());
            PermissionResponse::Allow
        },
        Err(refusal) => {
            log::warn!("Window '{window_label}' is denied {kind:?}: {refusal}");
            PermissionResponse::Deny
        },
    }
}

#[cfg(test)]
mod tests {
    use FrontPermission::{Camera, Microphone};

    use super::*;

    #[test]
    fn only_the_microphone_and_the_camera_have_permissions() {
        assert_eq!(permission_of(PermissionKind::Microphone), Some(Microphone));
        assert_eq!(permission_of(PermissionKind::Camera), Some(Camera));
        for kind in [
            PermissionKind::DisplayCapture,
            PermissionKind::Geolocation,
            PermissionKind::Notifications,
            PermissionKind::ClipboardRead,
            PermissionKind::PointerLock,
            PermissionKind::Other,
        ] {
            assert_eq!(permission_of(kind), None, "{kind:?}");
        }
    }
}
