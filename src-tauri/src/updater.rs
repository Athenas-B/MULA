//! Self-updates from GitHub Releases. tauri-plugin-updater reads the endpoint (the latest
//! release's `latest.json`) and the public signing key from tauri.conf.json;
//! .github/workflows/release.yml publishes the signed installers and `latest.json`.
//!
//! Release builds check shortly after start and then twice a day. Nothing is installed until
//! the user picks "Install update" in the tray menu or on the System tab.

use crate::error::CmdResult;
use crate::{events, util};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime};
use tauri::menu::MenuItem;
use tauri::{AppHandle, Manager, Wry};
use tauri_plugin_updater::{Update, UpdaterExt};

/// The tray menu item's id.
pub const TRAY_ITEM_ID: &str = "update";

const FIRST_CHECK_DELAY: Duration = Duration::from_secs(60);
const CHECK_INTERVAL: Duration = Duration::from_secs(12 * 60 * 60);
/// How often the background thread looks at the clock to see whether a check is due.
const CLOCK_POLL: Duration = Duration::from_secs(10 * 60);

/// Set by the Windows `on_before_exit` hook: MULA's tray and services are shut down for the
/// installer, so if the installer then fails to start MULA has to restart to get them back.
static SHUT_DOWN_FOR_INSTALL: AtomicBool = AtomicBool::new(false);

/// Where updating stands; sent to the UI as the `update-status` event.
#[derive(Clone, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Status {
    NotChecked,
    Checking,
    UpToDate,
    Available {
        version: String,
        notes: Option<String>,
        #[serde(skip)]
        update: Box<Update>,
    },
    Installing { version: String },
    Failed { message: String },
}

impl Status {
    fn busy(&self) -> bool {
        matches!(self, Status::Checking | Status::Installing { .. })
    }

    fn tray_text(&self) -> String {
        match self {
            Status::NotChecked => "Check for updates".into(),
            Status::Checking => "Checking for updates…".into(),
            Status::UpToDate => "MULA is up to date".into(),
            Status::Available { version, .. } => format!("Install update {version}"),
            Status::Installing { version } => format!("Installing update {version}…"),
            Status::Failed { .. } => "Update failed, try again".into(),
        }
    }
}

struct UpdaterState {
    status: Mutex<Status>,
    tray_item: MenuItem<Wry>,
}

fn lock(app: &AppHandle) -> MutexGuard<'_, Status> {
    util::lock(&app.state::<UpdaterState>().inner().status)
}

/// Stores `status` and shows it in the tray item and the UI. The lock is released before
/// publishing: the tray item waits on the main thread, which also serves `update_status`.
fn set(app: &AppHandle, status: Status) {
    *lock(app) = status.clone();
    publish(app, &status);
}

/// Moves on from a status that isn't busy: `next` gets the current status and returns the new
/// one, or an error that leaves it unchanged.
fn begin(app: &AppHandle, next: impl FnOnce(Status) -> Result<Status, String>) -> Result<Status, String> {
    let status = {
        let mut current = lock(app);
        if current.busy() {
            return Err("An update check or install is already running".into());
        }
        let status = next(current.clone())?;
        *current = status.clone();
        status
    };
    publish(app, &status);
    Ok(status)
}

fn publish(app: &AppHandle, status: &Status) {
    let state = app.state::<UpdaterState>();
    let _ = state.tray_item.set_text(status.tray_text());
    let _ = state.tray_item.set_enabled(!status.busy());
    events::emit(events::UPDATE_STATUS, status.clone());
}

/// Registers the updater state with the tray item it drives and, in release builds, starts the
/// background checks.
pub fn init(app: &AppHandle, tray_item: MenuItem<Wry>) {
    app.manage(UpdaterState { status: Mutex::new(Status::NotChecked), tray_item });
    if cfg!(debug_assertions) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(FIRST_CHECK_DELAY);
        let mut last_check = SystemTime::now();
        tauri::async_runtime::block_on(check(&app));
        loop {
            std::thread::sleep(CLOCK_POLL);
            if check_due(last_check, SystemTime::now()) {
                last_check = SystemTime::now();
                tauri::async_runtime::block_on(check(&app));
            }
        }
    });
}

/// Measured on the wall clock, so the hours the PC spends asleep count (a sleeping thread's
/// timer doesn't advance during suspend). A clock set back makes a check due.
fn check_due(last_check: SystemTime, now: SystemTime) -> bool {
    now.duration_since(last_check).map_or(true, |since| since >= CHECK_INTERVAL)
}

/// The tray item and the System tab button: installs the update that was found, or checks for one.
pub fn on_tray_click(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = next_step(&app).await {
            log::error!("Update failed: {e}");
        }
    });
}

async fn next_step(app: &AppHandle) -> Result<(), String> {
    let available = matches!(*lock(app), Status::Available { .. });
    if available {
        install(app).await
    } else {
        check(app).await;
        Ok(())
    }
}

/// Asks the endpoint for a newer version. Does nothing while a check or install is running.
async fn check(app: &AppHandle) {
    let mut previous = None;
    let started = begin(app, |status| {
        previous = Some(status);
        Ok(Status::Checking)
    });
    if started.is_err() {
        return;
    }
    let handle = app.clone();
    let found = async {
        app.updater_builder()
            // Replaces the plugin's own hook, which only did the cleanup.
            .on_before_exit(move || {
                SHUT_DOWN_FOR_INSTALL.store(true, Ordering::SeqCst);
                handle.cleanup_before_exit();
                crate::shutdown();
            })
            .build()?
            .check()
            .await
    }
    .await;
    set(
        app,
        match found {
            Ok(Some(update)) => {
                log::info!("MULA {} is available (running {})", update.version, update.current_version);
                Status::Available { version: update.version.clone(), notes: update.body.clone(), update: Box::new(update) }
            }
            Ok(None) => Status::UpToDate,
            Err(e) => {
                log::warn!("Update check failed: {e}");
                match previous {
                    // An update found earlier can still be installed (e.g. the PC is offline now).
                    Some(found @ Status::Available { .. }) => found,
                    _ => Status::Failed { message: e.to_string() },
                }
            }
        },
    );
}

/// Downloads, verifies and installs the update the last check found, then restarts MULA. On
/// Windows the plugin instead runs the `on_before_exit` hook and exits while the installer takes
/// over and restarts MULA.
async fn install(app: &AppHandle) -> Result<(), String> {
    if cfg!(debug_assertions) {
        return Err("Updates are installed only by release builds".into());
    }
    let mut update = None;
    begin(app, |status| match status {
        Status::Available { version, update: found, .. } => {
            update = Some(found);
            Ok(Status::Installing { version })
        }
        _ => Err("No update to install; check for updates first".into()),
    })?;
    let update = update.expect("set by begin");
    log::info!("Installing MULA {}", update.version);

    match update.download_and_install(|_, _| {}, || {}).await {
        Ok(()) => {
            log::info!("MULA {} installed, restarting", update.version);
            // `RunEvent::Exit` runs it too, but a restart Tauri can't request skips that event.
            crate::shutdown();
            app.restart();
        }
        Err(e) => {
            log::error!("Installing MULA {} failed: {e}", update.version);
            if SHUT_DOWN_FOR_INSTALL.load(Ordering::SeqCst) {
                app.restart();
            }
            let message = e.to_string();
            set(app, Status::Failed { message: message.clone() });
            Err(message)
        }
    }
}

#[tauri::command]
pub fn update_status(app: AppHandle) -> Status {
    lock(&app).clone()
}

/// The System tab button; the result arrives as `update-status` events.
#[tauri::command]
pub async fn update_next_step(app: AppHandle) -> CmdResult<()> {
    Ok(next_step(&app).await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A config the plugin can't read stops MULA at startup, so check it here.
    #[test]
    fn the_updater_config_is_valid_and_uses_https() {
        let conf: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let updater = conf["plugins"]["updater"].clone();
        let config: tauri_plugin_updater::Config = serde_json::from_value(updater).unwrap();
        assert!(!config.pubkey.is_empty());
        assert!(config.require_signed_version);
        assert!(!config.endpoints.is_empty());
        assert!(config.endpoints.iter().all(|url| url.scheme() == "https"));
    }

    #[test]
    fn a_check_is_due_after_the_interval_on_the_wall_clock() {
        let last = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        assert!(!check_due(last, last + CHECK_INTERVAL - Duration::from_secs(1)));
        assert!(check_due(last, last + CHECK_INTERVAL));
        // The clock was set back.
        assert!(check_due(last, last - Duration::from_secs(60)));
    }

    #[test]
    fn status_is_sent_as_a_tagged_object() {
        let failed = Status::Failed { message: "offline".into() };
        assert_eq!(
            serde_json::to_value(&failed).unwrap(),
            serde_json::json!({ "state": "failed", "message": "offline" })
        );
        assert_eq!(serde_json::to_value(Status::UpToDate).unwrap(), serde_json::json!({ "state": "up_to_date" }));
    }

    #[test]
    fn the_tray_item_offers_the_next_step_and_is_off_while_busy() {
        assert_eq!(Status::Installing { version: "2.1.0".into() }.tray_text(), "Installing update 2.1.0…");
        assert_eq!(Status::Failed { message: "offline".into() }.tray_text(), "Update failed, try again");
        assert!(Status::Checking.busy());
        assert!(Status::Installing { version: "2.1.0".into() }.busy());
        assert!(!Status::UpToDate.busy());
        assert!(!Status::Failed { message: String::new() }.busy());
    }
}
