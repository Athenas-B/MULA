// Tab switching and the System tab (app info, updates, start with Windows, config folder).

import { invoke, listen, revealItemInDir } from "./tauri.js";
import { bindSettingCheckbox, errorText } from "./dom.js";

// Tab switching
export function initTabs() {
  const tabs = document.querySelectorAll(".tab");
  const panels = document.querySelectorAll(".tab-panel");

  tabs.forEach((tab) => {
    tab.addEventListener("click", () => {
      tabs.forEach((t) => t.classList.remove("active"));
      panels.forEach((p) => p.classList.remove("active"));

      tab.classList.add("active");
      document.getElementById("tab-" + tab.dataset.tab).classList.add("active");
    });
  });
}

// Load system info from Rust backend
async function loadAppInfo() {
  try {
    const info = await invoke("get_app_info");
    document.getElementById("app-version").textContent = info.version;
    document.getElementById("app-platform").textContent = info.platform;
    document.getElementById("app-arch").textContent = info.arch;
    document.getElementById("app-config-path").textContent = info.config_path;
  } catch (e) {
    console.error("Failed to load app info:", e);
  }
}

// Open config directory in file explorer
async function openConfigDir(e) {
  e.preventDefault();
  try {
    const path = await invoke("open_config_dir");
    await revealItemInDir(path);
  } catch (err) {
    console.error("Failed to open config directory:", err);
  }
}

// Updates: the backend checks on its own and sends "update-status"; the button does the next step.

/** The Updates row's text for an updater status (see updater::Status in Rust). */
export function updateStatusText(status) {
  switch (status.state) {
    case "checking":
      return "Checking for updates…";
    case "up_to_date":
      return "MULA is up to date";
    case "available":
      return `Version ${status.version} is available`;
    case "installing":
      return `Installing ${status.version}…`;
    case "failed":
      return "Update failed";
    default:
      return "Not checked yet";
  }
}

export function showUpdateStatus(status) {
  const text = document.getElementById("app-update-text");
  const btn = document.getElementById("app-update-btn");
  if (!text || !btn) return;
  text.textContent = updateStatusText(status);
  // The error or the release notes, on hover.
  text.title = status.state === "failed" ? status.message : status.notes || "";
  btn.textContent = status.state === "available" ? "Install and restart" : "Check now";
  btn.disabled = status.state === "checking" || status.state === "installing";
}

/** Installs the update that was found, or checks for one (on Windows MULA exits to install). */
export async function onUpdateClick() {
  try {
    await invoke("update_next_step");
  } catch (err) {
    showUpdateStatus({ state: "failed", message: errorText(err) });
  }
}

/** Shows the current status, then follows the events; a reply older than an event is dropped. */
export function initUpdateStatus() {
  let eventSeen = false;
  listen("update-status", (event) => {
    eventSeen = true;
    showUpdateStatus(event.payload);
  });
  return invoke("update_status")
    .then((status) => eventSeen || showUpdateStatus(status))
    .catch((e) => console.error("Failed to load update status:", e));
}

export function initSystem() {
  loadAppInfo();
  document.getElementById("app-update-btn")?.addEventListener("click", onUpdateClick);
  initUpdateStatus();
  document.getElementById("app-config-path").addEventListener("click", openConfigDir);

  const autostart = document.getElementById("app-autostart");
  if (autostart) {
    bindSettingCheckbox(autostart, "get_autostart", "set_autostart");
    // Keep the checkbox in sync when autostart is toggled from the tray menu.
    listen("autostart-changed", (event) => {
      autostart.checked = event.payload;
    });
  }
}
