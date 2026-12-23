mod agent_tools;
mod app_icon;
mod app_lookup;
mod artwork;
mod autostart;
mod base_slots;
mod capabilities;
#[cfg(test)]
mod contract_fixtures;
mod demo;
mod diagnostics;
mod display;
mod export;
mod feed;
mod focus;
mod import_flags;
#[cfg(unix)]
mod ingress;
mod keychain;
mod lighting;
mod menubar;
mod mhz;
mod migration;
mod obs;
mod pack_folder;
mod plugin_host;
mod plugin_install;
mod plugin_secrets;
mod plugins;
mod power;
#[cfg(target_os = "macos")]
mod quit;
mod recorder;
mod replay;
mod service;
mod session;
mod speed;
mod startup;
mod store;
mod streamlabs;
#[cfg(test)]
mod test_profiles;
mod turns;
mod twitch;
mod updates;
mod variable_carry;

use cooltek_sdk_service::{
    Gesture, InputValue, Profile, ServiceModule,
    obs::{MAX_LISTED_NAME_BYTES, ObsCatalog, ObsClient},
    streamlabs::StreamlabsCatalog,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};
use tauri::{Emitter, Manager, State};

struct AppState {
    store: Mutex<Result<store::ProfileStore, String>>,
    app_data: Result<PathBuf, String>,
    feeds: feed::Feeds,
    inventory: feed::InventoryWatcher,
    services: service::Services,
    sessions: session::Manager,
    focus: focus::FocusState,
    display: display::DisplayState,
    /// The saved profile last used on each keypad and dial serial number.
    last_profiles: startup::LastProfiles,
    /// The OBS endpoint setting and the in-memory OBS password.
    obs: obs::ObsState,
    /// The Streamlabs endpoint setting and the held API token.
    streamlabs: streamlabs::StreamlabsState,
    /// The Twitch setting, the held tokens and the sign-in; the only refresher.
    twitch: std::sync::Arc<twitch::TwitchState>,
    /// Import records and the dry-run-only flag of imported profiles.
    imports: import_flags::ImportFlags,
    /// Serializes artwork jobs (a single-permit async lock), so concurrent
    /// requests cannot decode several large images at once.
    artwork: tauri::async_runtime::Mutex<()>,
}

/// How long a sleep notification waits for the pre-sleep stop. Every service
/// is stopped in parallel, which takes at most `STOP_GRACE` plus the kill,
/// reap and pipe drain (about 1 s); the rest covers a command the session
/// driver may still be finishing (another bounded stop). macOS delays sleep
/// for an observer only up to about 30 s, so this stays well below that.
const SUSPEND_WAIT: Duration = Duration::from_secs(service::STOP_GRACE.as_secs() * 2 + 4);

/// Bootstrap failures carry the expected storage folder so the frontend can
/// tell the user where to look before retrying.
#[derive(Debug, Serialize)]
struct BootstrapError {
    message: String,
    storage_path: Option<String>,
}

impl AppState {
    fn open(app_data: Result<PathBuf, String>) -> Self {
        let store = app_data
            .clone()
            .and_then(store::ProfileStore::open_for_app_data);
        let focus = focus::FocusState::open(app_data.as_deref().map_err(Clone::clone));
        let display = display::DisplayState::open(app_data.as_deref().map_err(Clone::clone));
        let last_profiles = startup::LastProfiles::open(app_data.as_deref().map_err(Clone::clone));
        let obs = obs::ObsState::open(app_data.as_deref().map_err(Clone::clone));
        let streamlabs =
            streamlabs::StreamlabsState::open(app_data.as_deref().map_err(Clone::clone));
        let twitch = twitch::TwitchState::open(app_data.as_deref().map_err(Clone::clone));
        let imports = import_flags::ImportFlags::open(app_data.as_deref().map_err(Clone::clone));
        Self {
            store: Mutex::new(store),
            app_data,
            feeds: feed::Feeds::default(),
            inventory: feed::InventoryWatcher::default(),
            services: service::Services::default(),
            sessions: session::Manager::default(),
            focus,
            display,
            last_profiles,
            obs,
            streamlabs,
            twitch,
            imports,
            artwork: tauri::async_runtime::Mutex::new(()),
        }
    }

    fn with_store<T>(
        &self,
        operation: impl FnOnce(&store::ProfileStore) -> Result<T, String>,
    ) -> Result<T, String> {
        let store = self
            .store
            .lock()
            .map_err(|_| "profile storage lock is unavailable".to_string())?;
        operation(store.as_ref().map_err(Clone::clone)?)
    }

    /// Opens storage again if the previous attempt failed, so a retry after
    /// the user fixes the folder does not require restarting the app.
    fn bootstrap(&self) -> Result<store::AppBootstrap, BootstrapError> {
        if let (Ok(mut store), Ok(app_data)) = (self.store.lock(), &self.app_data)
            && store.is_err()
        {
            *store = store::ProfileStore::open_for_app_data(app_data.clone());
        }
        self.with_store(store::ProfileStore::bootstrap)
            .map(|mut bootstrap| {
                bootstrap.import_flags_error = self.mark_dry_run_only(&mut bootstrap.profiles);
                bootstrap
            })
            .map_err(|message| BootstrapError {
                message,
                storage_path: self
                    .app_data
                    .as_ref()
                    .ok()
                    .map(|path| path.join("profiles").to_string_lossy().into_owned()),
            })
    }

    /// Marks profiles that may run only as a dry run: by id or by content
    /// hash. An unreadable import list marks every profile and is returned,
    /// so the UI shows the recovery action.
    fn mark_dry_run_only(&self, profiles: &mut [store::ProfileSummary]) -> Option<String> {
        match self.imports.load() {
            Ok(records) => {
                let ids = records.dry_run_only();
                for summary in profiles {
                    summary.dry_run_only = ids.contains(&summary.id)
                        || records.flagged_hashes.contains_key(&summary.content_hash);
                }
                None
            }
            Err(error) => {
                for summary in profiles {
                    summary.dry_run_only = true;
                }
                Some(error)
            }
        }
    }

    fn list(&self) -> Result<store::ProfileListing, String> {
        let mut listing = self.with_store(store::ProfileStore::list)?;
        listing.import_flags_error = self.mark_dry_run_only(&mut listing.profiles);
        Ok(listing)
    }

    /// Why `profile` must not run with actions, or `None` (see
    /// `import_flags::ExecutionGuard::blocks`). Reads only the import list,
    /// never the profile store.
    fn execution_block(
        &self,
        profile_id: Option<&str>,
        source_profile_id: Option<&str>,
        profile: &Profile,
    ) -> Option<String> {
        self.execution_guard()
            .blocks(profile_id, source_profile_id, profile)
    }

    /// The flags for one check. A saved profile whose stored content hash
    /// is flagged counts as a flagged id even without a record, so a draft
    /// opened from it (its source) stays blocked after edits. The listing
    /// re-parses only changed files.
    fn execution_guard(&self) -> import_flags::ExecutionGuard {
        let mut guard = self.imports.guard();
        match self.with_store(|store| store.list()) {
            Ok(listing) => guard.flag_ids_by_content(
                listing
                    .profiles
                    .iter()
                    .map(|summary| (summary.id.as_str(), summary.content_hash.as_str())),
            ),
            Err(error) => {
                guard = import_flags::ExecutionGuard::failed(format!(
                    "the saved profiles cannot be listed: {error}"
                ))
            }
        }
        guard
    }

    /// Saves a profile. The saved id becomes dry-run only whenever the
    /// content's hash is flagged, or the target id or the draft's source id
    /// is flagged (the new content's hash is then flagged too). The flag is
    /// recorded before the file is written, under the store lock.
    fn save_profile(&self, request: SaveProfileRequest) -> Result<store::StoredProfile, String> {
        let SaveProfileRequest {
            id,
            profile,
            expected_modified_at_ms,
            source_profile_id,
            keep_version,
        } = request;
        self.with_store(|store| {
            let hash = import_flags::content_hash(&profile);
            // While the list cannot be read, a save that names a saved
            // profile (its target or its source) could carry imported
            // content and is refused. A brand-new profile with no source is
            // still saved. If its content has a flagged hash, it stays
            // flagged by that hash: no hash a saved profile has is ever
            // released or evicted, and "Mark all profiles as needing
            // review" flags every saved profile anyway.
            let records = match self.imports.load() {
                Ok(records) => records,
                Err(error) if id.is_some() || source_profile_id.is_some() => {
                    return Err(format!(
                        "this profile cannot be saved while the list of imported profiles is unreadable: {error}"
                    ));
                }
                Err(_) => return store.save(None, profile, expected_modified_at_ms),
            };
            // A target or source whose stored content is flagged counts as
            // flagged even without a record (a copy saved while the list
            // was unreadable, for example).
            let listing = store.list()?;
            let stored_hash = |id: &str| {
                listing
                    .profiles
                    .iter()
                    .find(|summary| summary.id == id)
                    .map(|summary| summary.content_hash.as_str())
            };
            let ids = records.dry_run_only();
            let flagged = records.flagged_hashes.contains_key(&hash)
                || [id.as_deref(), source_profile_id.as_deref()]
                    .into_iter()
                    .flatten()
                    .any(|id| {
                        ids.contains(id)
                            || stored_hash(id)
                                .is_some_and(|hash| records.flagged_hashes.contains_key(hash))
                    });
            if !flagged {
                return store.save_with(id.as_deref(), profile, expected_modified_at_ms, keep_version);
            }
            let target = match &id {
                Some(id) => {
                    // The conflict check runs before anything is flagged, so
                    // a refused save leaves the target as it was.
                    let current = store.load(id)?;
                    if expected_modified_at_ms
                        .is_some_and(|expected| expected != current.modified_at_ms)
                    {
                        return Err(store::CONFLICT_ERROR.into());
                    }
                    id.clone()
                }
                None => uuid::Uuid::new_v4().to_string(),
            };
            let before = records;
            let mut previous_hash = String::new();
            let tracked = tracked_hash(&profile, &hash);
            self.imports.update(&saved_hashes(store)?, |records| {
                previous_hash = records.flag(&target, &tracked, "derived", now_ms());
                Ok(())
            })?;
            let saved = match id {
                Some(id) => store.save_with(Some(&id), profile, expected_modified_at_ms, keep_version),
                None => store.create(&target, profile),
            };
            // A save can fail after the file was replaced (the folder flush):
            // what is on disk decides, never the error alone.
            let on_disk = store.load(&target).ok().map(|stored| stored.content_hash);
            if saved.is_err() && on_disk.as_deref() != Some(hash.as_str()) {
                // The new content never reached the disk: put back the
                // target's record as it was (its new hash may stay).
                let previous = before.profiles.get(&target).cloned();
                let _ = saved_hashes(store).and_then(|saved| {
                    self.imports.update(&saved, |records| {
                        match previous {
                            Some(record) => records.profiles.insert(target.clone(), record),
                            None => records.profiles.remove(&target),
                        };
                        Ok(())
                    })
                });
            } else if previous_hash != hash {
                // The new version is on disk; the previous version's hash
                // goes unless a saved profile or a record still has it.
                let _ = saved_hashes(store).and_then(|saved| {
                    self.imports.update(&saved, |records| {
                        records.release(&previous_hash, &saved);
                        Ok(())
                    })
                });
            }
            saved
        })
    }

    /// Imports an untrusted `.mhz` file as new, dry-run-only profiles. Never
    /// overwrites a profile. A failure removes the profiles created so far;
    /// one that cannot be removed keeps its flag and is named in the error.
    fn import_mhz(&self, bytes: &[u8], now_ms: u64) -> Result<MhzImport, String> {
        if bytes.len() > mhz::archive::MAX_ARCHIVE_BYTES {
            return Err(format!(
                "this file is larger than {} MiB",
                mhz::archive::MAX_ARCHIVE_BYTES / 1024 / 1024
            ));
        }
        let converted = mhz::convert(bytes)?;
        let source_sha256 = mhz::sha256_hex(bytes);
        self.with_store(|store| {
            let listing = store.list()?;
            if listing.profiles.len() + listing.unreadable.len() + converted.len()
                > store::MAX_PROFILES
            {
                return Err(format!(
                    "profile storage permits at most {} profiles; delete a profile before importing",
                    store::MAX_PROFILES
                ));
            }
            let mut names: Vec<String> = listing.profiles.into_iter().map(|p| p.name).collect();
            let mut imported: Vec<ImportedProfile> = Vec::new();
            for item in converted {
                let mut report = item.report;
                let id = uuid::Uuid::new_v4().to_string();
                let created = (|| {
                    let name = mhz::unique_name(&report.source_name, &names)?;
                    let mut profile = item.profile;
                    profile.name = name.clone();
                    replay::validate_profile(&profile)?;
                    let hash = tracked_hash(&profile, &import_flags::content_hash(&profile));
                    self.imports.update(&saved_hashes(store)?, |records| {
                        let _ = records.flag(&id, &hash, "mhz", now_ms);
                        if let Some(record) = records.profiles.get_mut(&id) {
                            record.source_sha256 = source_sha256.clone();
                        }
                        Ok(())
                    })?;
                    store.create(&id, profile)
                })();
                match created {
                    Ok(stored) => {
                        report.profile_name = stored.profile.name.clone();
                        names.push(stored.profile.name.clone());
                        imported.push(ImportedProfile { stored, report });
                    }
                    Err(error) => {
                        // A profile that reached the disk although its write
                        // reported an error (a failing flush) is rolled back
                        // with the others; one that never reached the disk
                        // keeps no record (its hash stays flagged).
                        match store.load(&id) {
                            Ok(stored) => imported.push(ImportedProfile {
                                stored,
                                report: report.clone(),
                            }),
                            Err(_) => {
                                let _ = saved_hashes(store).and_then(|saved| {
                                    self.imports.update(&saved, |records| {
                                        records.profiles.remove(&id);
                                        Ok(())
                                    })
                                });
                            }
                        }
                        let left = self.roll_back(store, &imported);
                        if left.is_empty() {
                            return Err(error);
                        }
                        return Err(format!(
                            "{error}; these imported profiles could not be removed and stay dry run only: {}",
                            left.join(", ")
                        ));
                    }
                }
            }
            Ok(MhzImport {
                profiles: imported,
                source_sha256,
            })
        })
    }

    /// Creates one profile from an app preset pack as a new, dry-run-only saved profile. The app validates the pack
    /// and names the profile; this validates the profile again, checks the store has room, flags the profile (by id and
    /// content hash) before its file is written, and never overwrites anything.
    fn create_pack_profile(
        &self,
        profile: Profile,
        now_ms: u64,
    ) -> Result<store::StoredProfile, String> {
        self.create_flagged_profile(profile, "pack", now_ms)
    }

    /// Imports a profile read from a JSON file as a new saved profile. One
    /// that opens a terminal or answers AI agent prompts (`import_flags::needs_review`) is created dry run
    /// only, like a pack's profile, until the user reviews it and allows it to
    /// execute actions; any other is saved like a new profile (and still stays
    /// dry run only when its content hash is flagged, as for a re-imported
    /// export of a flagged profile).
    fn import_profile(
        &self,
        profile: Profile,
        now_ms: u64,
    ) -> Result<store::StoredProfile, String> {
        replay::validate_profile(&profile)?;
        if import_flags::needs_review(&profile) {
            self.create_flagged_profile(profile, "import", now_ms)
        } else {
            self.save_profile(SaveProfileRequest {
                id: None,
                profile,
                expected_modified_at_ms: None,
                source_profile_id: None,
                keep_version: false,
            })
        }
    }

    /// Creates `profile` as a new saved profile flagged dry run only, its
    /// record naming `source`.
    fn create_flagged_profile(
        &self,
        profile: Profile,
        source: &str,
        now_ms: u64,
    ) -> Result<store::StoredProfile, String> {
        replay::validate_profile(&profile)?;
        self.with_store(|store| {
            let listing = store.list()?;
            if listing.profiles.len() + listing.unreadable.len() + 1 > store::MAX_PROFILES {
                return Err(format!(
                    "profile storage permits at most {} profiles; delete a profile before adding another",
                    store::MAX_PROFILES
                ));
            }
            let id = uuid::Uuid::new_v4().to_string();
            let hash = tracked_hash(&profile, &import_flags::content_hash(&profile));
            self.imports.update(&saved_hashes(store)?, |records| {
                let _ = records.flag(&id, &hash, source, now_ms);
                Ok(())
            })?;
            match store.create(&id, profile) {
                Ok(stored) => Ok(stored),
                Err(error) => {
                    // A file that never reached the disk keeps no record (its hash stays flagged, which only ever
                    // restricts).
                    let _ = saved_hashes(store).and_then(|saved| {
                        self.imports.update(&saved, |records| {
                            records.profiles.remove(&id);
                            Ok(())
                        })
                    });
                    Err(error)
                }
            }
        })
    }

    /// Writes a JSON export. When the draft's source or content is dry-run
    /// only, the exported content's hash is flagged (and pinned) before the
    /// file is written, so importing that file again stays dry run only.
    /// With an unreadable import list nothing is exported.
    fn export_profile(&self, request: ExportRequest) -> Result<export::ExportResult, String> {
        let app_data = self.app_data.as_deref().map_err(Clone::clone)?;
        let mut request = request;
        // Whether the content is flagged is asked of what the user exported, before secrets are taken out.
        let given_hash = import_flags::content_hash(&request.profile);
        // A profile saved before plugin secrets moved to the Keychain may still hold one; it never leaves in an export.
        let dropped_secrets = plugins::strip_secrets(&mut request.profile, app_data);
        let hash = import_flags::content_hash(&request.profile);
        self.with_store(|store| {
            let records = self.imports.load()?;
            let flagged = records.flagged_hashes.contains_key(&given_hash)
                || request
                    .source_profile_id
                    .as_deref()
                    .is_some_and(|id| records.dry_run_only().contains(id));
            if flagged && request.profile.binding_count() > 0 {
                self.imports.update(&saved_hashes(store)?, |records| {
                    records.flag_hash(&hash, true);
                    Ok(())
                })?;
            }
            Ok(())
        })?;
        let mut result = export::export(&request.profile, app_data, export::now_seconds()?)?;
        result.dropped_secrets = dropped_secrets;
        Ok(result)
    }

    /// Writes an official MasterHUB `.mhz` export under `<app data>/exports/`,
    /// next to the JSON export. The flag behaviour is exactly the JSON
    /// export's: when the draft's source or content is dry-run only, the
    /// exported content's hash is flagged (and pinned) before the file is
    /// written, and with an unreadable import list nothing is exported. The
    /// `.mhz` carries whatever the profile has (like the JSON export); plugin
    /// secrets never leave. `mhz::export::build` refuses, with a per-item
    /// report, any bound action the official format cannot represent. The
    /// base serial for the entry name is resolved by the caller (the Tauri
    /// command enumerates the connected hardware; unit tests pass it in, so
    /// no test touches the HID layer), and `None` falls back to the
    /// synthetic serial.
    fn export_mhz(
        &self,
        request: ExportRequest,
        base_serial: Option<String>,
    ) -> Result<export::ExportResult, String> {
        let app_data = self.app_data.as_deref().map_err(Clone::clone)?;
        let mut request = request;
        let given_hash = import_flags::content_hash(&request.profile);
        let dropped_secrets = plugins::strip_secrets(&mut request.profile, app_data);
        let hash = import_flags::content_hash(&request.profile);
        self.with_store(|store| {
            let records = self.imports.load()?;
            let flagged = records.flagged_hashes.contains_key(&given_hash)
                || request
                    .source_profile_id
                    .as_deref()
                    .is_some_and(|id| records.dry_run_only().contains(id));
            if flagged && request.profile.binding_count() > 0 {
                self.imports.update(&saved_hashes(store)?, |records| {
                    records.flag_hash(&hash, true);
                    Ok(())
                })?;
            }
            Ok(())
        })?;
        replay::validate_profile(&request.profile)?;
        // The entry name's base serial: the caller's first connected base,
        // else a synthetic one (a file import remaps sections by position
        // and never requires a matching serial).
        let base_serial =
            base_serial.unwrap_or_else(|| mhz::export::FALLBACK_BASE_SERIAL.to_owned());
        // The entry name's numeric id: a CRC-32 of the saved profile's id
        // when the draft came from one, else of the content (so it changes
        // with each edit). Only a short, non-unique label — collisions are
        // possible, and the importer never reads the id back.
        let profile_id = match &request.source_profile_id {
            Some(id) => u64::from(crc32fast::hash(id.as_bytes())),
            None => u64::from(crc32fast::hash(
                &serde_json::to_vec(&request.profile).map_err(|error| error.to_string())?,
            )),
        };
        let bytes = mhz::export::build(&request.profile, profile_id, &base_serial)?;
        let directory = app_data.join(export::DIRECTORY);
        let (_, stamp) = diagnostics::utc_stamps(export::now_seconds()?);
        let path = export::write_new(
            &directory,
            &export::mhz_file_name(&export::slug(&request.profile.name), &stamp),
            &bytes,
            "exported .mhz profile",
        )?;
        export::prune_per_slug(&directory, export::KEEP_EXPORTS, export::mhz_stamp);
        Ok(export::ExportResult {
            path: path.to_string_lossy().into_owned(),
            bytes: bytes.len() as u64,
            dropped_secrets,
        })
    }

    /// Deletes a saved profile. Its import record (if any) becomes a
    /// tombstone with its fingerprint, so its open draft and any copy stay
    /// dry run only; only tombstones are ever evicted from the list. While
    /// the list cannot be read, the id goes to the sentinel instead, and
    /// recovery restores it as a dry-run-only tombstone.
    fn delete_profile(&self, id: &str, expected_modified_at_ms: Option<u64>) -> Result<(), String> {
        self.with_store(|store| {
            match self.imports.load() {
                Ok(records) => {
                    store.delete(id, expected_modified_at_ms)?;
                    if records.profiles.contains_key(id) {
                        let _ = saved_hashes(store).and_then(|saved| {
                            self.imports.update(&saved, |records| {
                                if let Some(record) = records.profiles.get_mut(id) {
                                    record.deleted = true;
                                }
                                Ok(())
                            })
                        });
                    }
                }
                Err(_) => {
                    // Remembered first: a delete that recovery could not
                    // know about is refused.
                    self.imports.remember_deleted(id).map_err(|error| {
                        format!("the profile was not deleted: it could not be remembered for recovering the imported profile list ({error})")
                    })?;
                    store.delete(id, expected_modified_at_ms)?;
                }
            }
            Ok(())
        })
    }

    /// Deletes the profiles of a failed import. A record is dropped only
    /// when its profile was really deleted; the names of the profiles left
    /// behind (still flagged) are returned. Content hashes stay flagged.
    fn roll_back(&self, store: &store::ProfileStore, imported: &[ImportedProfile]) -> Vec<String> {
        let mut left = Vec::new();
        for done in imported {
            if store.delete(&done.stored.id, None).is_ok() {
                let _ = saved_hashes(store).and_then(|saved| {
                    self.imports.update(&saved, |records| {
                        records.profiles.remove(&done.stored.id);
                        Ok(())
                    })
                });
            } else {
                left.push(done.stored.profile.name.clone());
            }
        }
        left
    }

    /// Clears the dry-run-only flag of a saved profile and of its content
    /// hash. The backend recomputes the hash of the saved file (`load`
    /// always hashes what it parsed, never a cached value) and requires
    /// the one the confirmation showed, all under the store lock, so a
    /// version changed after the dialog opened is refused. The backend
    /// cannot prove a person clicked; the confirmation dialog is that step.
    fn allow_execution(&self, request: AllowRequest) -> Result<store::ProfileListing, String> {
        self.with_store(|store| {
            let stored = store.load(&request.id)?;
            if stored.content_hash != request.content_hash {
                return Err(store::CONFLICT_ERROR.into());
            }
            self.imports.update(&saved_hashes(store)?, |records| {
                let by_id = records
                    .profiles
                    .get_mut(&request.id)
                    .filter(|record| record.dry_run_only)
                    .map(|record| record.dry_run_only = false)
                    .is_some();
                let by_hash = records
                    .flagged_hashes
                    .remove(&stored.content_hash)
                    .is_some();
                if by_id || by_hash {
                    Ok(())
                } else {
                    Err("this profile is not an imported dry-run-only profile".into())
                }
            })?;
            Ok(())
        })?;
        self.list()
    }

    /// The recovery action "Mark all profiles as needing review": flags
    /// every saved profile (id and content hash) and rewrites the import
    /// list, keeping the readable records of a list that can still be read
    /// and the hashes and ids the sentinel keeps.
    fn mark_all_for_review(&self) -> Result<store::ProfileListing, String> {
        self.with_store(|store| {
            let mut records = self.imports.load_for_recovery()?;
            let listing = store.list()?;
            if listing.truncated {
                return Err(format!(
                    "more than {} profile files exist, so not every profile can be marked; remove extra files from the profile folder first",
                    store::MAX_PROFILES
                ));
            }
            for summary in &listing.profiles {
                let hash = if summary.binding_count == 0 {
                    ""
                } else {
                    summary.content_hash.as_str()
                };
                let _ = records.flag(&summary.id, hash, "review", now_ms());
            }
            // Profiles that cannot be read are marked by id.
            for unreadable in &listing.unreadable {
                if store::validate_id(&unreadable.id).is_ok() {
                    let _ = records.flag(&unreadable.id, "", "review", now_ms());
                }
            }
            self.imports.replace(&saved_hashes(store)?, &records)
        })?;
        self.list()
    }
}

/// The content hashes of every saved profile, which the import list never
/// releases or evicts while a profile has that content. A listing that
/// fails or cannot show every profile file refuses the write instead of
/// treating the missing profiles as absent.
fn saved_hashes(store: &store::ProfileStore) -> Result<BTreeSet<String>, String> {
    let listing = store.list()?;
    if listing.truncated {
        return Err(format!(
            "more than {} profile files exist, so not every profile can be checked; remove extra files from the profile folder first",
            store::MAX_PROFILES
        ));
    }
    Ok(listing
        .profiles
        .into_iter()
        .map(|summary| summary.content_hash)
        .collect())
}

/// The content hash to flag for `profile`: none for a profile with no
/// binding, which runs nothing and would otherwise match every blank
/// profile. Such a profile stays tracked by its id and by the drafts that
/// name it as their source.
fn tracked_hash(profile: &Profile, hash: &str) -> String {
    if profile.binding_count() == 0 {
        String::new()
    } else {
        hash.to_owned()
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

/// `save_profile` arguments; unknown fields are refused, so a misspelt
/// `sourceProfileId` cannot silently drop the provenance hint.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SaveProfileRequest {
    id: Option<String>,
    profile: Profile,
    #[serde(default)]
    expected_modified_at_ms: Option<u64>,
    /// The saved profile the draft was opened from, also after edits.
    #[serde(default)]
    source_profile_id: Option<String>,
    /// Keep the version this save replaces whatever the history spacing rule
    /// says (restoring an earlier version asks for it).
    #[serde(default)]
    keep_version: bool,
}

/// `export_profile` arguments.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExportRequest {
    profile: Profile,
    /// The saved profile the draft was opened from, also after edits.
    #[serde(default)]
    source_profile_id: Option<String>,
}

/// `allow_imported_profile_execution` arguments.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AllowRequest {
    id: String,
    /// `StoredProfile::content_hash` of the version the confirmation showed.
    content_hash: String,
}

/// One profile created by a `.mhz` import and what happened to each control.
#[derive(Debug, Serialize)]
struct ImportedProfile {
    stored: store::StoredProfile,
    report: mhz::ImportReport,
}

/// `import_mhz_profile` result.
#[derive(Debug, Serialize)]
struct MhzImport {
    profiles: Vec<ImportedProfile>,
    /// SHA-256 of the imported file, the only provenance kept besides time.
    source_sha256: String,
}

#[derive(Serialize)]
struct ProfileValidity {
    valid: bool,
}

#[tauri::command]
fn bootstrap(state: State<'_, AppState>) -> Result<store::AppBootstrap, BootstrapError> {
    state.bootstrap()
}

#[tauri::command]
fn list_profiles(state: State<'_, AppState>) -> Result<store::ProfileListing, String> {
    state.list()
}

#[tauri::command]
fn load_profile(state: State<'_, AppState>, id: String) -> Result<store::StoredProfile, String> {
    state.with_store(|store| store.load(&id))
}

// The editor's "Earlier versions" list: the versions automatic and manual
// saving keep for this profile, newest first. A version is restored by
// loading it and saving it as the profile, so conflict protection and the
// imported-content flags apply unchanged.
#[tauri::command]
fn profile_versions(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<store::ProfileVersion>, String> {
    state.with_store(move |store| store.versions(&id))
}

#[tauri::command]
fn load_profile_version(
    state: State<'_, AppState>,
    id: String,
    modified_at_ms: u64,
) -> Result<store::StoredProfile, String> {
    state.with_store(move |store| store.load_version(&id, modified_at_ms))
}

#[tauri::command]
fn save_profile(
    state: State<'_, AppState>,
    request: SaveProfileRequest,
) -> Result<store::StoredProfile, String> {
    replay::validate_profile(&request.profile)?;
    state.save_profile(request)
}

// Deleting keeps the profile's import record and content hash as tombstones,
// so its draft (still open in the editor) stays dry run only.
#[tauri::command]
fn delete_profile(
    state: State<'_, AppState>,
    id: String,
    expected_modified_at_ms: Option<u64>,
) -> Result<(), String> {
    state.delete_profile(&id, expected_modified_at_ms)
}

// Imports an official MasterHUB `.mhz` file (`mhz`). The webview sends the
// picked or dropped file's bytes as the raw request body; no path is passed.
// Each profile in it becomes a new, dry-run-only saved profile.
#[tauri::command(async)]
fn import_mhz_profile(
    state: State<'_, AppState>,
    request: tauri::ipc::Request<'_>,
) -> Result<MhzImport, String> {
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err("the .mhz import expects the raw file bytes".into());
    };
    state.import_mhz(bytes, now_ms())
}

// A profile from an app preset pack (`preset-packs` in the app): created as a new saved profile that can run only as
// a dry run until the user allows it to execute actions, like an imported .mhz profile.
#[tauri::command(async)]
fn create_pack_profile(
    state: State<'_, AppState>,
    profile: Profile,
) -> Result<store::StoredProfile, String> {
    state.create_pack_profile(profile, now_ms())
}

// The pack files in `<app data>/packs/`, read but not checked: the webview checks each with the shipped packs' rules.
#[tauri::command(async)]
fn list_folder_packs(state: State<'_, AppState>) -> Result<pack_folder::PackFolder, String> {
    pack_folder::list(state.app_data.as_deref().map_err(Clone::clone)?)
}

// The plugins in `<app data>/plugins/`, each with its manifest or why it cannot be used, and its state while it runs.
#[tauri::command(async)]
fn list_plugins(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<plugins::Listing, String> {
    let statuses = app
        .try_state::<plugin_host::PluginHost>()
        .map(|host| host.statuses())
        .unwrap_or_default();
    let approved = plugin_approvals(&app)?.read();
    let secrets = app.state::<plugin_secrets::PluginSecrets>();
    Ok(plugins::listing(
        state.app_data.as_deref().map_err(Clone::clone)?,
        statuses,
        &approved,
        &|plugin, param| secrets.is_set(plugin, param).ok(),
    ))
}

fn plugin_approvals(
    app: &tauri::AppHandle,
) -> Result<tauri::State<'_, plugins::Approvals>, String> {
    app.try_state::<plugins::Approvals>().ok_or_else(|| {
        "the application data folder is not available, so no plugin can be enabled".into()
    })
}

// Enables a plugin after the user reviewed its manifest in the first-enable dialog. `fingerprint` is the one the
// dialog was opened with: when plugin.json changed since, nothing is enabled, so the user approves exactly what they
// saw. A Live run that uses the plugin starts it at once.
#[tauri::command(async)]
fn enable_plugin(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: String,
    fingerprint: String,
) -> Result<(), String> {
    let host = app.try_state::<plugin_host::PluginHost>();
    // The host hears of the change under the approvals lock, so a quick enable and disable reach it in order.
    plugins::enable(
        state.app_data.as_deref().map_err(Clone::clone)?,
        &*plugin_approvals(&app)?,
        &id,
        &fingerprint,
        |current| {
            if let Some(host) = &host {
                host.set_approval(&id, Some(current));
            }
        },
    )
}

// Removes a plugin's approval; a running instance stops at once.
#[tauri::command(async)]
fn disable_plugin(app: tauri::AppHandle, id: String) -> Result<(), String> {
    let host = app.try_state::<plugin_host::PluginHost>();
    plugins::disable(&*plugin_approvals(&app)?, &id, || {
        if let Some(host) = &host {
            host.set_approval(&id, None);
        }
    })
}

// Stores the value of a plugin's secret parameter in the Keychain, shared by every key and action of that plugin with
// a secret of that id. The value is never returned; the listing says only whether one is set.
#[tauri::command(async)]
fn set_plugin_secret(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    secrets: State<'_, plugin_secrets::PluginSecrets>,
    plugin: String,
    param: String,
    value: String,
) -> Result<(), String> {
    let (manifest, _) =
        plugins::installed(state.app_data.as_deref().map_err(Clone::clone)?, &plugin)?;
    manifest.check_secret(&param, &value)?;
    secrets.set(&plugin, &param, &value)?;
    // A running plugin that takes its secrets at start hears the new one now.
    if let Some(host) = app.try_state::<plugin_host::PluginHost>() {
        host.send_secrets(&plugin);
    }
    Ok(())
}

// The values a plugin offers for one text parameter whose manifest says `lookup`, for the editor to suggest. Starts
// the plugin if no executing profile runs it; it keeps running a minute after the last lookup.
#[tauri::command(async)]
fn plugin_lookup(
    app: tauri::AppHandle,
    plugin: String,
    kind: String,
    target: String,
    param: String,
    params: std::collections::BTreeMap<String, cooltek_sdk_service::PluginValue>,
) -> Result<Vec<plugin_host::LookupValue>, String> {
    let kind = match kind.as_str() {
        "action" => cooltek_sdk_service::PluginUseKind::Action,
        "condition" => cooltek_sdk_service::PluginUseKind::Condition,
        _ => return Err("a lookup is for an action or a condition".into()),
    };
    let host = app
        .try_state::<plugin_host::PluginHost>()
        .ok_or("plugins cannot run")?;
    host.lookup(&plugin, kind, &target, &param, &params)
}

#[tauri::command(async)]
fn forget_plugin_secret(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    secrets: State<'_, plugin_secrets::PluginSecrets>,
    plugin: String,
    param: String,
) -> Result<(), String> {
    let (manifest, _) =
        plugins::installed(state.app_data.as_deref().map_err(Clone::clone)?, &plugin)?;
    if !manifest
        .secret_params()
        .iter()
        .any(|declared| declared.id == param)
    {
        return Err(format!("{} has no secret parameter {param}", manifest.name));
    }
    secrets.forget(&plugin, &param)?;
    if let Some(host) = app.try_state::<plugin_host::PluginHost>() {
        host.send_secrets(&plugin);
    }
    Ok(())
}

// The system's folder dialog, to pick a plugin's folder to install. `None` when the user cancels.
#[tauri::command(async)]
fn choose_plugin_folder() -> Result<Option<String>, String> {
    plugin_install::choose_folder()
}

// What installing the folder at `path` would do, for the install review: the plugin as it would be listed (its
// approval and secrets as installing gives them), its files and size, and the installed copy it replaces.
#[tauri::command(async)]
fn review_plugin_install(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<plugin_install::InstallReview, String> {
    let approved = plugin_approvals(&app)?.read();
    let secrets = app.state::<plugin_secrets::PluginSecrets>();
    plugin_install::review(
        state.app_data.as_deref().map_err(Clone::clone)?,
        &path,
        &approved,
        &|plugin, param| secrets.is_set(plugin, param).ok(),
    )
}

// Installs (or updates) the plugin in the folder at `path` after the review. `fingerprint` is the reviewed
// plugin.json's: when it changed since, nothing is installed. With `enable`, that plugin.json is also enabled.
#[tauri::command(async)]
fn install_plugin(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    path: String,
    fingerprint: String,
    enable: bool,
) -> Result<(), String> {
    let host = app.try_state::<plugin_host::PluginHost>();
    plugin_install::install(
        state.app_data.as_deref().map_err(Clone::clone)?,
        &*plugin_approvals(&app)?,
        host.as_deref(),
        &path,
        &fingerprint,
        enable,
    )
}

// Removes a plugin: stops it, removes its approval and Keychain secrets, deletes its folder and its data folder.
#[tauri::command(async)]
fn remove_plugin(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    let host = app.try_state::<plugin_host::PluginHost>();
    plugin_install::remove(
        state.app_data.as_deref().map_err(Clone::clone)?,
        &*plugin_approvals(&app)?,
        host.as_deref(),
        &app.state::<plugin_secrets::PluginSecrets>(),
        &id,
    )
}

// Opens `<app data>/plugins/` in the Finder, creating it when missing.
#[tauri::command(async)]
fn open_plugins_folder(state: State<'_, AppState>) -> Result<(), String> {
    plugins::open(state.app_data.as_deref().map_err(Clone::clone)?)
}

// Opens `<app data>/packs/` in the Finder, creating it when missing.
#[tauri::command(async)]
fn open_packs_folder(state: State<'_, AppState>) -> Result<(), String> {
    pack_folder::open(state.app_data.as_deref().map_err(Clone::clone)?)
}

// A profile read from a JSON file in the app (the webview parses and checks the file first). One that opens a terminal
// is created dry run only until the user allows it, like a pack's profile; any other is saved as a new profile.
#[tauri::command(async)]
fn import_profile(
    state: State<'_, AppState>,
    profile: Profile,
) -> Result<store::StoredProfile, String> {
    state.import_profile(profile, now_ms())
}

// The explicit "Allow this imported profile to execute actions" action. The
// UI calls it only after a confirmation that names the profile and lists its
// capabilities, naming the content hash of the saved version it showed.
#[tauri::command]
fn allow_imported_profile_execution(
    state: State<'_, AppState>,
    request: AllowRequest,
) -> Result<store::ProfileListing, String> {
    state.allow_execution(request)
}

// Recovery when the imported profile list is missing or damaged: every saved
// profile becomes dry run only until allowed again, one by one.
#[tauri::command]
fn mark_all_profiles_for_review(
    state: State<'_, AppState>,
) -> Result<store::ProfileListing, String> {
    state.mark_all_for_review()
}

#[tauri::command]
fn validate_profile(profile: Profile) -> Result<ProfileValidity, String> {
    replay::validate_profile(&profile)?;
    Ok(ProfileValidity { valid: true })
}

// Writes one profile as a local JSON file under `<app data>/exports/`.
#[tauri::command]
fn export_profile(
    state: State<'_, AppState>,
    request: ExportRequest,
) -> Result<export::ExportResult, String> {
    state.export_profile(request)
}

/// The serial of the first connected MasterHUB base, for the `.mhz` entry
/// name; None when no base is connected (the export then uses a synthetic
/// serial, which a file import never requires to match).
fn connected_base_serial() -> Option<String> {
    let registry = cooltek_sdk_masterhub::DeviceRegistry::new().ok()?;
    lighting::base_modules(&registry.devices())
        .into_iter()
        .find_map(|base| base.serial_number)
}

// Writes one profile as an official MasterHUB `.mhz` file under
// `<app data>/exports/`, like the JSON export but in the official format.
// Any bound action the official format cannot represent refuses the export
// with a per-item report. The entry name's base serial is the first
// connected base, else a synthetic one (a file import remaps sections by
// position and never requires a matching serial); like every other hardware
// access, the enumeration happens here at the command layer.
#[tauri::command]
fn export_mhz(
    state: State<'_, AppState>,
    request: ExportRequest,
) -> Result<export::ExportResult, String> {
    let base_serial = connected_base_serial();
    state.export_mhz(request, base_serial)
}

/// `export_quick_map` arguments.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct QuickMapRequest {
    svg: String,
    profile_name: String,
}

// Writes the Quick map drawing as a local SVG file under `<app data>/exports/`.
#[tauri::command]
fn export_quick_map(
    state: State<'_, AppState>,
    request: QuickMapRequest,
) -> Result<export::ExportResult, String> {
    let app_data = state.app_data.as_deref().map_err(Clone::clone)?;
    export::export_quick_map(
        &request.svg,
        &request.profile_name,
        app_data,
        export::now_seconds()?,
    )
}

// Shows a saved Quick map in the Finder. Takes the file name `export_quick_map` returned, never a path.
#[tauri::command(async)]
fn reveal_quick_map(state: State<'_, AppState>, name: String) -> Result<(), String> {
    export::reveal_quick_map(state.app_data.as_deref().map_err(Clone::clone)?, &name)
}

#[tauri::command]
fn replay_demo(profile: Profile, kind: replay::DemoKind) -> Result<replay::ReplayResult, String> {
    replay::replay_demo(profile, kind)
}

#[tauri::command]
fn preview_binding(
    profile: Profile,
    module: ServiceModule,
    control: u8,
    gesture: Gesture,
    serial_number: Option<String>,
    value: Option<InputValue>,
    dial_function: Option<usize>,
) -> Result<replay::ReplayEvent, String> {
    replay::preview_binding(
        profile,
        module,
        control,
        gesture,
        serial_number,
        value,
        dial_function,
    )
}

#[tauri::command]
fn preview_keypad(
    profile: Profile,
    path: Vec<String>,
    control: u8,
    serial_number: Option<String>,
) -> Result<replay::KeypadPreview, String> {
    replay::preview_keypad(profile, path, control, serial_number)
}

// Device feeds are read-only: enumeration and input reads only, never software
// mode, profiles, or actions. Enumeration and joining run off the main thread.
//
// `list_live_devices` enumerates on demand with its own registry rather than
// returning the watcher's latest snapshot, so it is never up to one poll
// interval stale and reports enumeration errors. Both share `live_devices`, so
// the list matches `device://inventory` for the same enumeration.
#[tauri::command(async)]
fn list_live_devices() -> Result<Vec<feed::LiveDevice>, String> {
    let registry = cooltek_sdk_masterhub::DeviceRegistry::new()
        .map_err(|error| format!("could not enumerate HID devices: {error}"))?;
    Ok(feed::live_devices_with_host_positions(&registry.devices()))
}

#[tauri::command(async)]
fn start_feed(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    source: feed::FeedSource,
) -> Result<String, String> {
    let feed_id = feed::feed_id(&source)?;
    // A running service owns its interface; the feed must not open it too.
    // The check and the registration are atomic with service starts, so the
    // feed never opens a path a service is starting on (its feed stop has
    // already run).
    let thread_id = feed_id.clone();
    let checked = source.clone();
    service::start_feed_checked(&state.services, &checked, || {
        state.feeds.start(feed_id, move |stop| {
            feed::run_feed(&thread_id, &source, stop, |message| {
                let emitted = match message {
                    feed::FeedMessage::Input(payload) => app.emit(feed::INPUT_EVENT, payload),
                    feed::FeedMessage::Status(payload) => app.emit(feed::STATUS_EVENT, payload),
                };
                if let Err(error) = emitted {
                    eprintln!("could not emit a device feed event: {error}");
                }
            })
        })
    })
}

#[tauri::command(async)]
fn stop_feed(state: State<'_, AppState>, feed_id: String) -> Result<(), String> {
    state.feeds.stop(&feed_id)
}

// Dial lighting (the Lighting page): a dial a run holds is reached through that run's control channel, which
// already has it in software mode, and takes the backlight only (the colour fills the screen and would wipe the
// run's picture); the others are written through the app's own handle, like the CLI's dial
// commands, which puts them in software mode first. Reset still needs the dial free: it leaves software mode.
#[tauri::command(async)]
fn set_dial_lighting(
    state: State<'_, AppState>,
    targets: Vec<String>,
    backlight: u8,
    colour: [u8; 3],
) -> Result<usize, String> {
    let (held, free) = service::split_held(&state.services, &targets)?;
    let mut written = 0;
    if !free.is_empty() {
        let registry = cooltek_sdk_masterhub::DeviceRegistry::new()
            .map_err(|error| format!("could not enumerate HID devices: {error}"))?;
        written += lighting::apply_dial_lighting(&registry, &free, backlight, colour)?;
    }
    for pipe in held {
        pipe.request(
            serde_json::json!({"type":"dial_look","backlight":backlight}),
            service::CONTROL_TIMEOUT,
        )?;
        written += 1;
    }
    Ok(written)
}

// Knob and fader lighting: one colour, effect and brightness for one LED or
// every LED of each target module, written as output reports. A module a run
// holds is reached through that run's control channel, since the run owns its
// handle; the rest are written through the app's own handle.
#[tauri::command(async)]
fn set_led_lighting(
    state: State<'_, AppState>,
    targets: Vec<String>,
    led: Option<u8>,
    colour: [u8; 3],
    mode: u8,
    brightness: u8,
) -> Result<usize, String> {
    let (held, free) = service::split_held(&state.services, &targets)?;
    let mut written = 0;
    if !free.is_empty() {
        let registry = cooltek_sdk_masterhub::DeviceRegistry::new()
            .map_err(|error| format!("could not enumerate HID devices: {error}"))?;
        let look = lighting::LedLook {
            colour,
            mode,
            brightness,
        };
        written += lighting::apply_led_lighting(&registry, &free, led, look)?;
    }
    for pipe in held {
        pipe.request(
            serde_json::json!({"type":"led_look","led":led,"colour":colour,"mode":mode,"brightness":brightness}),
            service::CONTROL_TIMEOUT,
        )?;
        written += 1;
    }
    Ok(written)
}

// A demo owns the modules it plays on (the 15-key module, and for some a knob or roller module beside it) for as long
// as it plays. Each module's own session, if it has one, lets go of it and waits (`Reason::Demo`); the demo is an
// unmanaged run with no bindings in Test mode, so nothing a control does reaches the Mac. A module the demo draws on
// (`drawn`, the default) runs in software mode, so no profile display is drawn over it, and is drawn through the run's
// control channel (`demo_key_image`); one it only reads, such as knobs or rollers, which have no software mode, runs in
// hardware mode. `demo_end` stops it and the session starts again.
#[tauri::command(async)]
fn demo_start(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    path_hex: String,
    drawn: Option<bool>,
) -> Result<String, String> {
    if state.sessions.is_closed() || state.services.is_closed() {
        return Err(service::SHUTTING_DOWN.into());
    }
    let service_id = service::service_id(&path_hex)?;
    state.sessions.hold(&path_hex)?;
    // The session's process is told to stop; the module is free once it has gone.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while state.services.is_running(&service_id) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let request = service::StartRequest {
        profile: demo::blank_profile()?,
        path_hex: path_hex.clone(),
        execute: false,
        software_mode: drawn.unwrap_or(true),
        profile_id: None,
        source_profile_id: None,
        display: None,
        obs: None,
        streamlabs: None,
        twitch: None,
    };
    run_service(&app, &request, None, ServiceEvents::Demo).inspect_err(|_| {
        let _ = state.sessions.release(&path_hex);
    })
}

// Ends a demo: its run stops (SIGINT, so a software-mode run blanks its screens and keeps software mode, an automatic
// stop), and the module's session starts again.
#[tauri::command(async)]
fn demo_end(state: State<'_, AppState>, path_hex: String) -> Result<(), String> {
    let service_id = service::service_id(&path_hex)?;
    let stopped = if state.services.is_running(&service_id) {
        state.services.stop(&service_id, service::STOP_GRACE)
    } else {
        Ok(())
    };
    state.sessions.release(&path_hex)?;
    stopped
}

// Runs one pass of the display speed test on the module a demo holds (see `speed.rs`), reporting progress on
// `demo://speed` and returning the numbers. `demo_speed_cancel` ends it early.
#[tauri::command(async)]
fn demo_speed_pass(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    service_id: String,
    pass: speed::Pass,
    seconds: u64,
) -> Result<speed::PassResult, String> {
    let pipe = state
        .services
        .control(&service_id)
        .ok_or("the demo is not running")?;
    let sink = speed::ControlSink {
        pipe,
        frames: speed::frames()?,
    };
    speed::CANCEL.store(false, std::sync::atomic::Ordering::SeqCst);
    let clock = speed::SystemClock(Instant::now());
    let mut last = Instant::now();
    let result = speed::run_pass(
        &sink,
        &clock,
        pass,
        Duration::from_secs(seconds.clamp(1, speed::MAX_SECONDS)),
        &speed::CANCEL,
        &mut |progress| {
            if last.elapsed() >= Duration::from_millis(250) {
                last = Instant::now();
                let _ = app.emit("demo://speed", (pass, progress));
            }
        },
    );
    Ok(result)
}

#[tauri::command(async)]
fn demo_speed_cancel() {
    speed::CANCEL.store(true, std::sync::atomic::Ordering::SeqCst);
}

// Draws one picture on one key of the module a demo holds. The picture is a PNG the webview drew; it is fitted to
// the key and encoded here, as every key image is, before the run writes it.
#[tauri::command(async)]
fn demo_key_image(
    state: State<'_, AppState>,
    service_id: String,
    key: u8,
    image_base64: String,
) -> Result<(), String> {
    let jpeg = demo::key_jpeg(image_base64)?;
    let pipe = state
        .services
        .control(&service_id)
        .ok_or("the demo is not running")?;
    pipe.request(
        serde_json::json!({"type":"key_image","key":key,"jpeg":jpeg}),
        service::CONTROL_TIMEOUT,
    )
    .map(drop)
}

// A demo's picture for the dial's screen, as the webview drew it, for a demo that holds the dial in software mode.
#[tauri::command(async)]
fn demo_dial_image(
    state: State<'_, AppState>,
    service_id: String,
    image_base64: String,
) -> Result<(), String> {
    let jpeg = demo::dial_jpeg(image_base64)?;
    let pipe = state
        .services
        .control(&service_id)
        .ok_or("the demo is not running")?;
    pipe.request(
        serde_json::json!({"type":"dial_image","jpeg":jpeg}),
        service::CONTROL_TIMEOUT,
    )
    .map(drop)
}

// What a knob or fader module reports about its LEDs: live brightness and the
// saved effect per LED, never a colour. Read only. A module a run holds
// answers through that run's control channel.
#[tauri::command(async)]
fn read_led_state(
    state: State<'_, AppState>,
    target: String,
) -> Result<lighting::LedReadback, String> {
    let (held, free) = service::split_held(&state.services, std::slice::from_ref(&target))?;
    if let Some(pipe) = held.first() {
        let answer = pipe.request(
            serde_json::json!({"type":"led_state"}),
            service::CONTROL_TIMEOUT,
        )?;
        let bytes = |key: &str| -> Result<Vec<u8>, String> {
            answer
                .get(key)
                .and_then(serde_json::Value::as_array)
                .ok_or_else(|| "the running module sent an unreadable LED report".to_string())?
                .iter()
                .map(|value| {
                    value
                        .as_u64()
                        .and_then(|value| u8::try_from(value).ok())
                        .ok_or_else(|| {
                            "the running module sent an unreadable LED report".to_string()
                        })
                })
                .collect()
        };
        return Ok(lighting::LedReadback {
            brightness: bytes("brightness")?,
            modes: bytes("modes")?,
        });
    }
    debug_assert_eq!(free.len(), 1);
    let registry = cooltek_sdk_masterhub::DeviceRegistry::new()
        .map_err(|error| format!("could not enumerate HID devices: {error}"))?;
    lighting::read_led_module(&registry, &target)
}

// The connected bases for the Lighting page. The base takes lighting but no
// input, so the input feed's inventory never lists it.
#[tauri::command(async)]
fn list_base_modules() -> Result<Vec<lighting::BaseModule>, String> {
    let registry = cooltek_sdk_masterhub::DeviceRegistry::new()
        .map_err(|error| format!("could not enumerate HID devices: {error}"))?;
    Ok(lighting::base_modules(&registry.devices()))
}

#[tauri::command(async)]
fn reset_dial_lighting(state: State<'_, AppState>, targets: Vec<String>) -> Result<usize, String> {
    service::check_lighting_allowed(&state.services, &targets)?;
    let registry = cooltek_sdk_masterhub::DeviceRegistry::new()
        .map_err(|error| format!("could not enumerate HID devices: {error}"))?;
    lighting::reset_dial_lighting(&registry, &targets)
}

// Profile actions run only in a supervised `masterhub-service` child process,
// never in the app. A read-only feed on the same interface is stopped first
// so the service owns the device. The run is wrapped in a sleep/wake and
// reconnect session (`session.rs`). The result is the session id (the first
// service id, or `session:<uuid>` when that id still names an older session),
// or the service id of an unmanaged run.
// Once app exit began nothing starts, not even an unmanaged run. Only a
// missing session driver falls back to an unmanaged run; a driver thread that
// died refuses the start (`session::DRIVER_STOPPED`), since an unmanaged run
// would ignore sleep.
#[tauri::command(async)]
fn start_service(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    request: service::StartRequest,
) -> Result<String, String> {
    if let Some(started) = state.sessions.start(request.clone()) {
        return started;
    }
    if state.sessions.is_closed() || state.services.is_closed() {
        return Err(service::SHUTTING_DOWN.into());
    }
    if request.execute
        && let Some(reason) = state.execution_block(
            request.profile_id.as_deref(),
            request.source_profile_id.as_deref(),
            &request.profile,
        )
    {
        return Err(reason);
    }
    run_service(&app, &request, None, ServiceEvents::Run)
}

/// Which events a service process reports on: a run of the Run panel, or a demo's own process, whose events the Run
/// panel never sees (its process shares the module's service id, so the same events would be taken for the module's run).
#[derive(Clone, Copy)]
enum ServiceEvents {
    Run,
    Demo,
}

impl ServiceEvents {
    fn record(self) -> &'static str {
        match self {
            Self::Run => service::RECORD_EVENT,
            Self::Demo => demo::RECORD_EVENT,
        }
    }

    fn status(self) -> &'static str {
        match self {
            Self::Run => service::STATUS_EVENT,
            Self::Demo => demo::STATUS_EVENT,
        }
    }
}

/// Starts one service process; `sessions` also receives its exit.
fn run_service(
    app: &tauri::AppHandle,
    request: &service::StartRequest,
    sessions: Option<mpsc::Sender<session::Input>>,
    events: ServiceEvents,
) -> Result<String, String> {
    let handle = app.clone();
    // Profile key requests are asked for only for processes the session
    // driver starts, and only when the profile binds a `profile` action. A
    // driver start on a device it cannot identify still runs without a
    // session; the driver then ignores that process's requests.
    let profile_switch_requests =
        sessions.is_some() && service::uses_profile_action(&request.profile);
    // Display flags, only for a session-managed process and from
    // the settings its session started with (never the current setting). A
    // flat keypad profile is written as one page so its keys can be drawn;
    // the session keeps its own profile.
    let display = display::spawn_display(sessions.is_some(), request);
    let mut request = match display.profile {
        Some(profile) => service::StartRequest {
            profile,
            ..request.clone()
        },
        None => request.clone(),
    };
    // The Twitch sign-in, only for a session-managed process of a profile
    // that sends Twitch messages, from the current tokens at every spawn of a
    // session that still holds one.
    request.twitch = twitch::at_spawn(
        request.twitch.as_ref(),
        sessions.is_some() && twitch::uses_twitch(&request.profile),
        || app.state::<AppState>().twitch.for_new_session(),
    );
    let request = &request;
    // One forwarder per spawn: nothing of this process reaches the driver
    // after its exit (see `SpawnForwarder`).
    let forwarder = sessions.map(session::SpawnForwarder::new);
    let emit: service::Emit = Arc::new(move |message| {
        if let Some(forwarder) = &forwarder {
            forwarder.forward(&message);
        }
        // A 401 in a service: the app, the only refresher, renews the token.
        if let service::ServiceMessage::Record(payload) = &message
            && twitch::is_token_rejected(&payload.record)
        {
            handle.state::<AppState>().twitch.on_rejected();
        }
        let emitted = match message {
            service::ServiceMessage::Record(payload) => handle.emit(events.record(), payload),
            service::ServiceMessage::Status(payload) => handle.emit(events.status(), payload),
        };
        if let Err(error) = emitted {
            eprintln!("could not emit a service event: {error}");
        }
    });
    let state = app.state::<AppState>();
    service::start_service(
        &state.services,
        request.clone(),
        profile_switch_requests,
        display.args,
        state.app_data.as_deref().map_err(Clone::clone),
        service_program(),
        |feed_id| state.feeds.stop(feed_id),
        emit,
    )
}

/// The session driver's side effects against the real services.
struct AppRunner {
    app: tauri::AppHandle,
    sessions: mpsc::Sender<session::Input>,
    /// Variable values of a run that is about to restart, handed to the next run of the module.
    carry: variable_carry::VariableCarry,
}

impl AppRunner {
    /// True when `service_id` is still running after a bounded wait. A
    /// crashed process emits `exited` just before its handle is marked done;
    /// letting it settle keeps a restart (or a user start right after the
    /// exit) from being refused as a duplicate.
    fn still_running(&self, service_id: &str) -> bool {
        let services = &self.app.state::<AppState>().services;
        let deadline = Instant::now() + Duration::from_millis(500);
        while services.is_running(service_id) {
            if Instant::now() >= deadline {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }
}

/// How long the session driver waits for a module re-enumeration request to return.
const REENUMERATE_WAIT: Duration = Duration::from_secs(2);

/// Re-enumerates the USB device behind the HID path `path_hex` on a worker thread, waiting at most
/// [`REENUMERATE_WAIT`], so an IOKit call that blocks can never hold up the session driver for long.
fn reenumerate_module(path_hex: &str) -> Result<(), String> {
    let path = cooltek_sdk_cli::device::parse_path(path_hex)?;
    let path =
        std::ffi::CString::new(path.0).map_err(|_| "the HID path holds a NUL byte".to_string())?;
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name("reenumerate".into())
        .spawn(move || {
            let _ = sender.send(cooltek_sdk_masterhub::reenumerate::reenumerate(&path));
        })
        .map_err(|error| format!("could not start the re-enumeration: {error}"))?;
    receiver
        .recv_timeout(REENUMERATE_WAIT)
        .unwrap_or_else(|_| Err("the re-enumeration did not return in time".into()))
}

impl session::Runner for AppRunner {
    fn check(&mut self, request: &service::StartRequest) -> Result<(), String> {
        let id = service::service_id(&request.path_hex)?;
        if self.still_running(&id) {
            return Err(format!("service {id} is already running"));
        }
        service::check_request(request)
    }

    fn start(&mut self, request: &service::StartRequest) -> Result<String, String> {
        if let Ok(id) = service::service_id(&request.path_hex) {
            self.still_running(&id);
        }
        let started = run_service(
            &self.app,
            request,
            Some(self.sessions.clone()),
            ServiceEvents::Run,
        );
        if let Ok(id) = &started {
            self.carry.restore(self.app.clone(), id);
        }
        started
    }

    fn stop(&mut self, service_id: &str, kind: service::StopKind) {
        let state = self.app.state::<AppState>();
        self.carry.snapshot(&state.services, service_id);
        if let Err(error) = state
            .services
            .stop_as(service_id, service::STOP_GRACE, kind)
        {
            eprintln!("could not stop {service_id}: {error}");
        }
    }

    fn stop_many(&mut self, stops: &[(String, service::StopKind)]) {
        let state = self.app.state::<AppState>();
        for (id, _) in stops {
            self.carry.snapshot(&state.services, id);
        }
        state.services.stop_many(stops, service::STOP_GRACE);
    }

    fn reenumerate(&mut self, path_hex: &str) -> Result<(), String> {
        reenumerate_module(path_hex)
    }

    fn can_switch_mode(&self) -> bool {
        true
    }

    fn set_profile(&mut self, service_id: &str, profile: &Profile) -> Result<(), String> {
        self.app
            .state::<AppState>()
            .services
            .set_profile(service_id, profile)
    }

    fn set_mode(&mut self, service_id: &str, execute: bool) -> Result<(), String> {
        self.app
            .state::<AppState>()
            .services
            .set_mode(service_id, execute)
    }

    fn closed(&self) -> bool {
        let state = self.app.state::<AppState>();
        state.sessions.is_closed() || state.services.is_closed()
    }

    fn emit(&mut self, state: &session::SessionState) {
        if let Err(error) = self.app.emit(session::STATE_EVENT, state) {
            eprintln!("could not emit a session event: {error}");
        }
    }

    fn enumerate(&mut self) -> Option<Vec<feed::LiveDevice>> {
        let registry = cooltek_sdk_masterhub::DeviceRegistry::new().ok()?;
        Some(feed::live_devices_with_host_positions(&registry.devices()))
    }

    // The listing comes from the store's summary cache (only changed files
    // are parsed), so a profile key reads and parses just the profile it
    // switches to (`load_saved`). Unreadable profiles are not listed, as
    // `switch_session_profile` would refuse them; a listed profile is valid
    // (it parsed and fits the store limit).
    fn saved_profiles(&mut self) -> Result<Vec<session::SavedEntry>, String> {
        let state = self.app.state::<AppState>();
        Ok(state
            .with_store(store::ProfileStore::list)?
            .profiles
            .into_iter()
            .map(|summary| session::SavedEntry {
                id: summary.id,
                name: summary.name,
                content_hash: summary.content_hash,
            })
            .collect())
    }

    fn load_saved(&mut self, id: &str) -> Result<Profile, String> {
        let stored = self
            .app
            .state::<AppState>()
            .with_store(|store| store.load(id))?;
        replay::validate_profile(&stored.profile)?;
        Ok(stored.profile)
    }

    fn display_settings(&mut self) -> display::DisplaySettings {
        self.app.state::<AppState>().display.for_new_session()
    }

    fn display_turn(&mut self, device: &feed::LiveDevice) -> u16 {
        self.app.state::<turns::ModuleTurns>().turn_of(device)
    }

    fn obs_launch(&mut self) -> Option<obs::ObsLaunch> {
        self.app.state::<AppState>().obs.for_new_session()
    }

    fn streamlabs_launch(&mut self) -> Option<streamlabs::StreamlabsLaunch> {
        self.app.state::<AppState>().streamlabs.for_new_session()
    }

    fn twitch_launch(&mut self) -> Option<twitch::TwitchLaunch> {
        self.app.state::<AppState>().twitch.for_new_session()
    }

    fn execution_guard(&mut self) -> import_flags::ExecutionGuard {
        self.app.state::<AppState>().execution_guard()
    }

    // The global default profile, else the last saved profile used on this
    // serial, each only while it still loads and validates, otherwise the
    // blank built-in profile (also when the record file is unreadable).
    // Whether it may execute is decided by the session driver.
    fn startup_profile(
        &mut self,
        module: ServiceModule,
        serial: Option<&str>,
    ) -> Option<(Option<String>, Profile)> {
        let state = self.app.state::<AppState>();
        Some(startup::choose(
            state.last_profiles.default_profile(),
            state.last_profiles.get(module, serial),
            |id| {
                let stored = state.with_store(|store| store.load(id))?;
                replay::validate_profile(&stored.profile)?;
                Ok(stored.profile)
            },
        ))
    }

    fn remember_profile(&mut self, module: ServiceModule, serial: Option<&str>, profile_id: &str) {
        let state = self.app.state::<AppState>();
        if let Err(error) = state.last_profiles.remember(module, serial, profile_id) {
            eprintln!("could not remember the module's last profile: {error}");
        }
    }
}

fn service_program() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().ok();
    // The override is a development aid; release builds never read it.
    let env_override = cfg!(debug_assertions)
        .then(|| std::env::var_os(service::BINARY_ENV))
        .flatten();
    service::resolve_service_binary(
        env_override.as_deref(),
        exe.as_deref().and_then(Path::parent),
        cfg!(debug_assertions),
    )
}

// Writes a local diagnostic bundle; nothing is uploaded. Probing is read-only
// and runs on a blocking worker; interfaces held by a running feed or service
// are checked right before each open and skipped.
#[tauri::command]
async fn create_diagnostics(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    request: diagnostics::DiagnosticsRequest,
) -> Result<diagnostics::DiagnosticsResult, String> {
    let app_data = state.app_data.clone()?;
    let running = diagnostics::Running {
        feeds: state.feeds.running_ids(),
        services: state.services.running_ids(),
    };
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let in_use = |path: &[u8]| {
            let hex = cooltek_sdk_cli::capture::encode_hex(path);
            state.feeds.is_running(&format!("live:{hex}"))
                || state.services.is_running(&format!("service:{hex}"))
        };
        diagnostics::create(
            request,
            &app_data,
            &running,
            &in_use,
            service_program(),
            &mut diagnostics::HidProbe::default(),
        )
    })
    .await
    .map_err(|error| format!("the diagnostics worker failed: {error}"))?
}

// Offline artwork preparation: decode, fit and encode on a blocking worker.
// Nothing is sent to a device or over the network. One job runs at a time.
#[tauri::command]
async fn prepare_artwork(
    state: State<'_, AppState>,
    request: artwork::PrepareRequest,
) -> Result<artwork::PrepareResult, String> {
    let _permit = state.artwork.lock().await;
    tauri::async_runtime::spawn_blocking(move || artwork::prepare_artwork(&request))
        .await
        .map_err(|error| format!("the artwork worker failed: {error}"))?
}

// Macro recording and its permission preflights (`recorder`). The recorder is
// one global listener for the one editor that can record, so the commands need
// no state; start and stop wait on the event tap, so they run off the main
// thread.
#[tauri::command(async)]
fn macro_record_start() -> Result<(), String> {
    recorder::start()
}

#[tauri::command]
fn macro_record_state() -> Result<recorder::RecordingView, String> {
    recorder::view()
}

#[tauri::command(async)]
fn macro_record_stop() -> Result<recorder::RecordingView, String> {
    recorder::stop()
}

#[tauri::command(async)]
fn input_permissions() -> Result<recorder::InputPermissions, String> {
    recorder::permissions()
}

#[tauri::command]
fn autostart_status() -> Result<autostart::AutostartStatus, String> {
    autostart::status()
}

// The base's rotation and any rotation the user chose for single modules, for what the module screens draw
// (`turns.rs`). Applies to runs that start later.
#[tauri::command]
fn set_module_turns(
    state: State<'_, turns::ModuleTurns>,
    preferences: turns::Preferences,
) -> Result<(), String> {
    state.set(preferences)
}

#[tauri::command]
fn menubar_status(state: State<'_, menubar::MenubarState>) -> bool {
    state.enabled()
}

#[tauri::command]
fn set_menubar(app: tauri::AppHandle, enabled: bool) -> Result<bool, String> {
    menubar::set_enabled(&app, enabled)
}

#[tauri::command]
fn set_autostart(enabled: bool) -> Result<autostart::AutostartStatus, String> {
    autostart::set(enabled)
}

#[tauri::command(async)]
fn check_for_updates() -> Result<updates::UpdateInfo, String> {
    updates::check()
}

#[tauri::command]
fn open_release_page() -> Result<(), String> {
    updates::open_release_page()
}

#[tauri::command]
fn open_about_link(target: String, hash: Option<String>) -> Result<(), String> {
    updates::open_about_link(&target, hash.as_deref())
}

#[tauri::command]
fn start_permission_drag(window: tauri::WebviewWindow) -> Result<(), String> {
    // Synchronous commands already run on the main thread, which AppKit dragging needs.
    #[cfg(target_os = "macos")]
    {
        recorder::start_permission_drag(&window)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window;
        Err("Dragging the app is available on macOS only".to_string())
    }
}

#[tauri::command]
fn open_permission_settings(target: recorder::PermissionTarget) -> Result<(), String> {
    recorder::open_permission_settings(target)
}

#[tauri::command]
async fn prepare_key_artwork(
    state: State<'_, AppState>,
    request: artwork::PrepareRequest,
) -> Result<cooltek_sdk_service::KeyArtwork, String> {
    let _permit = state.artwork.lock().await;
    tauri::async_runtime::spawn_blocking(move || artwork::prepare_key_artwork(&request))
        .await
        .map_err(|error| format!("the artwork worker failed: {error}"))?
}

#[tauri::command]
async fn prepare_dial_animation(
    state: State<'_, AppState>,
    request: artwork::PrepareRequest,
) -> Result<cooltek_sdk_service::DialAnimation, String> {
    let _permit = state.artwork.lock().await;
    tauri::async_runtime::spawn_blocking(move || artwork::prepare_dial_animation(&request))
        .await
        .map_err(|error| format!("the artwork worker failed: {error}"))?
}

// Writes the prepared JPEG under `<app data>/artwork/`; nothing is uploaded.
#[tauri::command]
async fn save_artwork(
    state: State<'_, AppState>,
    request: artwork::SaveRequest,
) -> Result<artwork::SaveResult, String> {
    let app_data = state.app_data.clone()?;
    let generated_at = export::now_seconds()?;
    tauri::async_runtime::spawn_blocking(move || {
        artwork::save_artwork(&request, &app_data, generated_at)
    })
    .await
    .map_err(|error| format!("the artwork worker failed: {error}"))?
}

// The installed app's icon for the key artwork suggestion of an Open
// application action; one job at a time, like the other artwork work.
#[tauri::command]
async fn app_icon(
    state: State<'_, AppState>,
    request: app_icon::AppIconRequest,
) -> Result<app_icon::AppIconResult, String> {
    let _permit = state.artwork.lock().await;
    tauri::async_runtime::spawn_blocking(move || app_icon::app_icon(&request))
        .await
        .map_err(|error| format!("the artwork worker failed: {error}"))?
}

// The icons of the apps in an app picker's list, in one call instead of one
// per row; the same worker queue as app_icon.
#[tauri::command]
async fn app_icons(
    state: State<'_, AppState>,
    request: app_icon::AppIconsRequest,
) -> Result<app_icon::AppIconsResult, String> {
    let _permit = state.artwork.lock().await;
    tauri::async_runtime::spawn_blocking(move || app_icon::app_icons(&request))
        .await
        .map_err(|error| format!("the artwork worker failed: {error}"))?
}

// Stopping a managed service's current process (or its session id) ends the
// session, so it is not restarted.
#[tauri::command(async)]
fn stop_service(state: State<'_, AppState>, service_id: String) -> Result<(), String> {
    if state.sessions.stop(&service_id, false)? {
        return Ok(());
    }
    // The user's Stop of a run no session manages: the built-in animation returns.
    state.services.stop_as(
        &service_id,
        service::STOP_GRACE,
        service::StopKind::HandBack,
    )
}

// Restarts a session waiting in `needs_confirmation` with its stored
// request. The UI calls it only after the user confirmed resuming actions,
// naming the `profile_generation` of the profile the dialog showed; a later
// profile switch refuses it with `session::PROFILE_CHANGED`.
#[tauri::command(async)]
fn resume_session(
    state: State<'_, AppState>,
    session_id: String,
    profile_generation: u64,
) -> Result<(), String> {
    state.sessions.resume(&session_id, profile_generation)
}

// Ends a session from any phase; unknown ids are ignored. A dead session
// driver is reported (`session::DRIVER_STOPPED`) instead of doing nothing.
#[tauri::command(async)]
fn stop_session(state: State<'_, AppState>, session_id: String) -> Result<(), String> {
    state.sessions.stop(&session_id, true).map(drop)
}

// The current state of every session, as its last `session://state` event.
// A window asks once it listens: a session started automatically when the
// app opened was announced before the webview existed, and a reload forgets.
#[tauri::command(async)]
fn list_sessions(state: State<'_, AppState>) -> Result<Vec<session::SessionState>, String> {
    state.sessions.sessions()
}

// Focused-app rules (`focus.rs`). Opt-in: nothing matches until enabled.
#[tauri::command]
fn list_focus_rules(state: State<'_, AppState>) -> Result<focus::FocusRules, String> {
    state.focus.list()
}

// Adds or edits one rule; its profile must be a readable saved profile.
#[tauri::command]
fn save_focus_rule(
    state: State<'_, AppState>,
    rule: focus::RuleInput,
) -> Result<focus::FocusRules, String> {
    state.with_store(|store| store.load(&rule.profile_id).map(drop))?;
    state.focus.update(|rules| focus::upsert(rules, rule))
}

#[tauri::command]
fn delete_focus_rule(state: State<'_, AppState>, id: String) -> Result<focus::FocusRules, String> {
    state.focus.update(|rules| focus::remove(rules, &id))
}

#[tauri::command]
fn set_focus_rules_enabled(
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<focus::FocusRules, String> {
    state
        .focus
        .update(|rules| Ok(focus::FocusRules { enabled, ..rules }))
}

// Module control and the dial content (`display.rs`). App by default. A
// change applies at the next Start; sessions the user started keep the value
// they started with. Automatic sessions run only under App: a save, or a
// read that finds the file unreadable, lets the session driver end the ones
// the setting no longer allows.
#[tauri::command]
fn display_settings(state: State<'_, AppState>) -> Result<display::DisplaySettings, String> {
    let settings = state.display.get();
    if settings.is_err() {
        state.sessions.display_settings_changed();
    }
    settings
}

#[tauri::command]
fn set_display_settings(
    state: State<'_, AppState>,
    settings: display::DisplaySettings,
) -> Result<display::DisplaySettings, String> {
    let saved = state.display.set(settings);
    state.sessions.display_settings_changed();
    saved
}

/// `default_profile` result: the saved profile every automatic start uses
/// first, or null for none.
#[derive(Debug, PartialEq, Serialize)]
struct DefaultProfile {
    profile_id: Option<String>,
}

// The global default profile for automatic starts (`startup.rs`), stored as
// an id beside the last profile of each module. An unreadable file is an
// error here and means "no default" for automatic starts.
#[tauri::command]
fn default_profile(state: State<'_, AppState>) -> Result<DefaultProfile, String> {
    state
        .last_profiles
        .default_profile()
        .map(|profile_id| DefaultProfile { profile_id })
}

// Sets or (with null) clears it; the profile must be a readable saved
// profile. It applies at the next automatic start.
#[tauri::command]
fn set_default_profile(
    state: State<'_, AppState>,
    profile_id: Option<String>,
) -> Result<DefaultProfile, String> {
    if let Some(id) = &profile_id {
        let stored = state.with_store(|store| store.load(id))?;
        replay::validate_profile(&stored.profile)?;
    }
    state
        .last_profiles
        .set_default_profile(profile_id.as_deref())?;
    Ok(DefaultProfile { profile_id })
}

// The OBS WebSocket setting (`obs.rs`). Off by default; loopback endpoints
// only. A change applies at the next Start. The password is held in memory
// only and is never returned: the reply says only whether one is set.
#[tauri::command]
fn obs_settings(state: State<'_, AppState>) -> Result<obs::ObsSettingsView, String> {
    state.obs.get()
}

#[tauri::command(async)]
fn set_obs_settings(
    state: State<'_, AppState>,
    settings: obs::ObsSettings,
) -> Result<obs::ObsSettingsView, String> {
    state.obs.set(settings)
}

#[tauri::command]
fn set_obs_password(
    state: State<'_, AppState>,
    password: Option<String>,
) -> Result<obs::ObsSettingsView, String> {
    state.obs.set_password(password)
}

// The OBS listings for the editor pickers: one short loopback connection per
// reply, using the saved endpoint and the in-memory password. Refused while
// OBS is off in Settings, with the reason the editor shows in its place. The
// name arguments are data: they travel only as JSON strings to OBS. The
// name bound is the profile's own limit, like the listings.

// "Test connection": probes the saved endpoint with the in-memory password and
// names the result. Sends no OBS request.
#[tauri::command(async)]
fn obs_status(state: State<'_, AppState>) -> Result<obs::ObsConnection, String> {
    let settings = state.obs.get()?;
    if !settings.settings.enabled {
        return Ok(obs::ObsConnection::describe(
            None,
            false,
            settings.settings.port,
        ));
    }
    let launch = state.obs.for_listing()?;
    let status = ObsClient::new(launch.endpoint, launch.password).probe();
    Ok(obs::ObsConnection::describe(
        Some(status),
        obs::obs_process_running(),
        settings.settings.port,
    ))
}

#[tauri::command(async)]
fn obs_catalog(state: State<'_, AppState>) -> Result<ObsCatalog, String> {
    let launch = state.obs.for_listing()?;
    ObsClient::new(launch.endpoint, launch.password).catalog()
}

#[tauri::command(async)]
fn obs_source_filters(state: State<'_, AppState>, source: String) -> Result<Vec<String>, String> {
    if source.len() > MAX_LISTED_NAME_BYTES {
        return Err(format!(
            "the source name is longer than {MAX_LISTED_NAME_BYTES} bytes"
        ));
    }
    let launch = state.obs.for_listing()?;
    ObsClient::new(launch.endpoint, launch.password).source_filters(&source)
}

#[tauri::command(async)]
fn obs_scene_sources(state: State<'_, AppState>, scene: String) -> Result<Vec<String>, String> {
    if scene.len() > MAX_LISTED_NAME_BYTES {
        return Err(format!(
            "the scene name is longer than {MAX_LISTED_NAME_BYTES} bytes"
        ));
    }
    let launch = state.obs.for_listing()?;
    ObsClient::new(launch.endpoint, launch.password).scene_sources(&scene)
}

// The Streamlabs Desktop setting (`streamlabs.rs`), like the OBS one: off by
// default, loopback endpoints only, applied at the next Start. The API token
// goes to the Keychain and is never returned: replies say only whether one is
// set.
#[tauri::command]
fn streamlabs_settings(
    state: State<'_, AppState>,
) -> Result<streamlabs::StreamlabsSettingsView, String> {
    state.streamlabs.get()
}

#[tauri::command(async)]
fn set_streamlabs_settings(
    state: State<'_, AppState>,
    settings: streamlabs::StreamlabsSettings,
) -> Result<streamlabs::StreamlabsSettingsView, String> {
    state.streamlabs.set(settings)
}

#[tauri::command]
fn set_streamlabs_token(
    state: State<'_, AppState>,
    token: Option<String>,
) -> Result<streamlabs::StreamlabsSettingsView, String> {
    state.streamlabs.set_token(token)
}

// "Test connection": authenticates with the held token and reads
// StreamingService.getModel, which changes nothing, then names the result.
#[tauri::command(async)]
fn streamlabs_status(
    state: State<'_, AppState>,
) -> Result<streamlabs::StreamlabsConnection, String> {
    state.streamlabs.probe()
}

// The Streamlabs listings for the editor name fields, like the OBS ones: one
// short loopback connection per reply with the saved endpoint and the held
// token, which never reaches the webview. Refused without connecting while
// Streamlabs is off or no token is held. The scene name is data, bounded by
// the profile's own limit.
#[tauri::command(async)]
fn streamlabs_catalog(state: State<'_, AppState>) -> Result<StreamlabsCatalog, String> {
    state.streamlabs.catalog()
}

#[tauri::command(async)]
fn streamlabs_scene_sources(
    state: State<'_, AppState>,
    scene: String,
) -> Result<Vec<String>, String> {
    state.streamlabs.scene_sources(&scene)
}

// The Twitch setting (`twitch.rs`), like the Streamlabs one: off by default.
// The client id is the user's own application's (bring-your-own-app, no secret
// anywhere); sign-in uses the device code grant and the tokens go to the
// Keychain and are never returned — replies say only whether they are set.
#[tauri::command]
fn twitch_settings(state: State<'_, AppState>) -> Result<twitch::TwitchSettingsView, String> {
    state.twitch.get()
}

#[tauri::command(async)]
fn set_twitch_settings(
    state: State<'_, AppState>,
    settings: twitch::TwitchSettings,
) -> Result<twitch::TwitchSettingsView, String> {
    state.twitch.set(settings)
}

// `null` forgets the tokens; a two-line access-then-refresh value is the only
// accepted shape (the sign-in flow stores it; the webview never sends tokens).
#[tauri::command]
fn set_twitch_tokens(
    state: State<'_, AppState>,
    tokens: Option<String>,
) -> Result<twitch::TwitchSettingsView, String> {
    state.twitch.set_tokens(tokens)
}

// "Test connection": validates the tokens (refreshing once on a 401) and
// reads the signed-in user. Never carries a token.
#[tauri::command(async)]
fn twitch_status(state: State<'_, AppState>) -> Result<twitch::TwitchConnection, String> {
    state.twitch.probe()
}

// Device-code sign-in: start opens Twitch's activation page in the browser and
// returns the verification URL and user code (the
// device code stays in the backend); poll answers once per call, and on `done`
// stores the new tokens in the Keychain.
#[tauri::command(async)]
fn twitch_sign_in_start(state: State<'_, AppState>) -> Result<twitch::TwitchSignInView, String> {
    let sign_in = state.twitch.sign_in_start()?;
    twitch::open_activation_page(&sign_in.verification_uri);
    Ok(sign_in)
}

#[tauri::command(async)]
fn twitch_sign_in_poll(state: State<'_, AppState>) -> Result<twitch::TwitchSignInPollView, String> {
    state.twitch.sign_in_poll()
}

#[tauri::command]
fn twitch_cancel_sign_in(state: State<'_, AppState>) -> Result<twitch::TwitchSettingsView, String> {
    state.twitch.sign_in_cancel();
    state.twitch.get()
}

#[tauri::command(async)]
fn twitch_sign_out(state: State<'_, AppState>) -> Result<twitch::TwitchSettingsView, String> {
    state.twitch.sign_out()
}

// The category (game) names matching `query`, for the editor's category field.
#[tauri::command(async)]
fn twitch_categories(state: State<'_, AppState>, query: String) -> Result<Vec<String>, String> {
    state.twitch.categories(&query)
}

// The last app other than OpenStreamHub that was frontmost.
#[tauri::command]
fn focus_current_app(state: State<'_, AppState>) -> focus::CurrentApp {
    state.focus.current_app()
}

// The system's app picker for the "Open app" action: the chosen app's bundle id and everyday name, or none on cancel.
#[tauri::command(async)]
fn choose_app() -> Result<Option<app_lookup::AppInfo>, String> {
    app_lookup::choose()
}

// The bundled `osh`, its `~/.local/bin/osh` link and the agent hook configurations for the AI agents panel.
#[tauri::command(async)]
fn agent_tool_status() -> Result<agent_tools::AgentToolStatus, String> {
    agent_tools::status()
}

// Creates `~/.local/bin/osh` as a link to the bundled `osh`; refuses a regular file or a link to anything else.
#[tauri::command(async)]
fn link_agent_tool() -> Result<agent_tools::AgentToolStatus, String> {
    agent_tools::link()
}

// What the AI agents checklist reads: whether Claude Code's and Codex's settings hold our hooks (read only), and how
// many prompts the deck answered this session.
#[tauri::command(async)]
fn agent_signals() -> Result<agent_tools::AgentSignals, String> {
    agent_tools::signals()
}

// Removes `~/.local/bin/osh` only when it links to an OpenStreamHub `osh`.
#[tauri::command(async)]
fn unlink_agent_tool() -> Result<agent_tools::AgentToolStatus, String> {
    agent_tools::unlink()
}

// The everyday name of an installed app by bundle id, or none when it is not found.
#[tauri::command(async)]
fn app_name(bundle_id: String) -> Option<String> {
    app_lookup::name_for(&bundle_id)
}

// The apps running now, for the focused-app rule picker.
#[tauri::command(async)]
fn list_running_apps(app: tauri::AppHandle) -> Vec<focus::RunningApp> {
    focus::running_apps(&app.config().identifier)
}

/// `switch_session_profile` result: the saved profile the session now uses
/// and the session's new `profile_generation`, which a later
/// `resume_session` must name.
#[derive(Serialize)]
struct SwitchedProfile {
    #[serde(flatten)]
    stored: store::StoredProfile,
    profile_generation: u64,
}

// Restarts a managed session with a saved profile (a focused-app rule
// matched). The session safety rule applies: a dry run restarts at once, an
// executing session waits in `needs_confirmation` for `resume_session`.
#[tauri::command(async)]
fn switch_session_profile(
    state: State<'_, AppState>,
    session_id: String,
    profile_id: String,
) -> Result<SwitchedProfile, String> {
    let stored = state.with_store(|store| store.load(&profile_id))?;
    replay::validate_profile(&stored.profile)?;
    let profile_generation =
        state
            .sessions
            .switch_profile(&session_id, &stored.id, stored.profile.clone())?;
    Ok(SwitchedProfile {
        stored,
        profile_generation,
    })
}

// The profile a paused session holds for `profile_generation`, exactly as
// `resume_session` restarts it. The Resume dialog lists its capabilities
// after a switch whose reply carried no profile body (a profile key). A stale
// generation is refused with `session::PROFILE_CHANGED`.
#[tauri::command(async)]
fn session_profile(
    state: State<'_, AppState>,
    session_id: String,
    profile_generation: u64,
) -> Result<session::HeldProfile, String> {
    state
        .sessions
        .session_profile(&session_id, profile_generation)
}

/// `apply_saved_profile` result: the saved profile the sessions now use and,
/// per affected session, its new `profile_generation` and whether an
/// executing session paused for confirmation. A session with an `error`
/// keeps running its previous profile.
#[derive(Serialize)]
struct SavedProfileApplied {
    #[serde(flatten)]
    stored: store::StoredProfile,
    sessions: Vec<session::AppliedSession>,
}

// Applies a saved profile to every running session that holds it (the user
// saved the profile a run uses; the save path calls this). The swap keeps
// the session, its mode and its device: the process restarts with the saved
// content, a dry run at once, an executing session without a new
// confirmation only when the saved profile adds nothing the confirmed
// profile could not do. A refused session keeps its old profile, with the
// reason in its result.
#[tauri::command(async)]
fn apply_saved_profile(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<SavedProfileApplied, String> {
    let stored = state.with_store(|store| store.load(&profile_id))?;
    replay::validate_profile(&stored.profile)?;
    let sessions = state
        .sessions
        .apply_saved(&stored.id, stored.profile.clone())?;
    Ok(SavedProfileApplied { stored, sessions })
}

/// Matches a frontmost-app change and tells the frontend.
fn focus_changed(app: &tauri::AppHandle, bundle_id: Option<String>) {
    let state = app.state::<AppState>();
    let payload = state.focus.observe(bundle_id, |profile_id| {
        state
            .with_store(|store| store.load(profile_id).map(drop))
            .is_ok()
    });
    if let Err(error) = app.emit(focus::CHANGED_EVENT, payload) {
        eprintln!("could not emit a focus event: {error}");
    }
}

pub fn run() {
    // A second launch focuses the existing window instead of opening another
    // editor over the same profile files.
    let builder = tauri::Builder::default().plugin(tauri_plugin_single_instance::init(
        |app, _arguments, _working_directory| {
            menubar::show_window(app);
        },
    ));
    #[cfg(target_os = "macos")]
    let builder = builder.menu(quit::menu).on_menu_event(quit::on_menu_event);

    let app = builder
        .on_window_event(|window, event| {
            // With "Keep running in the menu bar" on, the close button hides
            // the window; quitting goes through `menubar::request_quit`, which
            // asks the frontend to close the window itself.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event
                && window.label() == "main"
                && window
                    .app_handle()
                    .state::<menubar::MenubarState>()
                    .enabled()
            {
                api.prevent_close();
                menubar::hide_window(window.app_handle());
            }
        })
        .setup(|app| {
            let app_data = app
                .path()
                .app_data_dir()
                .map_err(|error| format!("could not resolve profile storage: {error}"))
                .and_then(|app_data| {
                    migration::adopt_previous_identifier(&app_data)?;
                    Ok(app_data)
                });
            if let Ok(app_data) = &app_data {
                service::clean_stale_profiles(&service::profile_dir(app_data));
                // The socket outside processes (agent hooks, `osh`) use to set profile variables.
                #[cfg(unix)]
                {
                    let handle = app.handle().clone();
                    let forward: ingress::Forward = Arc::new(move |body| {
                        handle
                            .try_state::<AppState>()
                            .map(|state| ingress::forward_to(&state.services, body))
                            .unwrap_or_default()
                    });
                    match ingress::Ingress::start(&ingress::dir(app_data), forward) {
                        Ok(ingress) => {
                            app.manage(ingress);
                        }
                        Err(error) => eprintln!("{error}"),
                    }
                }
            }
            app.manage(menubar::MenubarState::open(app_data.as_deref().ok()));
            app.manage(turns::ModuleTurns::open(app_data.as_deref().ok()));
            let plugins_dir = app_data.as_deref().ok().map(plugins::dir);
            if let Some(plugins_dir) = &plugins_dir {
                plugin_install::clean_leftovers(plugins_dir);
            }
            if let Ok(app_data) = app_data.as_deref() {
                app.manage(plugins::Approvals::new(app_data));
            }
            let plugin_secrets = plugin_secrets::PluginSecrets::keychain();
            app.manage(plugin_secrets.clone());
            app.manage(AppState::open(app_data));
            menubar::init(app.handle());
            let state = app.state::<AppState>();
            // A renewed Twitch token reaches the running services of that user in place.
            let pusher = app.handle().clone();
            state
                .twitch
                .set_pusher(Box::new(move |user_id, client_id, token| {
                    pusher
                        .state::<AppState>()
                        .services
                        .push_twitch_token(user_id, client_id, token);
                }));
            let obs_off = app.handle().clone();
            state.obs.set_disabler(Box::new(move || {
                let state = obs_off.state::<AppState>();
                // Sessions first: a restart under way has registered its process once this returns.
                if let Err(error) = state.sessions.integration_off(session::Integration::Obs) {
                    eprintln!("OBS may come back when a profile restarts: {error}");
                }
                state.services.disable_obs();
            }));
            let streamlabs_off = app.handle().clone();
            state.streamlabs.set_disabler(Box::new(move || {
                let state = streamlabs_off.state::<AppState>();
                if let Err(error) = state
                    .sessions
                    .integration_off(session::Integration::Streamlabs)
                {
                    eprintln!("Streamlabs may come back when a profile restarts: {error}");
                }
                state.services.disable_streamlabs();
            }));
            let disabler = app.handle().clone();
            state.twitch.set_disabler(Box::new(move || {
                let state = disabler.state::<AppState>();
                if let Err(error) = state.sessions.integration_off(session::Integration::Twitch) {
                    eprintln!("Twitch may come back when a profile restarts: {error}");
                }
                state.services.disable_twitch();
            }));
            state.twitch.start_maintainer();
            // Plugin processes, started for the module runs that execute a profile using them.
            #[cfg(unix)]
            if let Some(plugins_dir) = plugins_dir {
                let handle = app.handle().clone();
                let forward: ingress::Forward = Arc::new(move |body| {
                    handle
                        .try_state::<AppState>()
                        .map(|state| ingress::forward_to(&state.services, body))
                        .unwrap_or_default()
                });
                let approved = app
                    .try_state::<plugins::Approvals>()
                    .map(|approvals| approvals.read())
                    .unwrap_or_default();
                match plugin_host::PluginHost::start(
                    &plugins_dir,
                    approved,
                    plugin_secrets,
                    forward,
                ) {
                    Ok(host) => {
                        state
                            .services
                            .set_plugin_hooks(service::PluginHooks::for_host(&host));
                        app.manage(host);
                    }
                    Err(error) => eprintln!("{error}"),
                }
            }
            let sessions = state.sessions.sender();
            let runner = AppRunner {
                app: app.handle().clone(),
                sessions: sessions.clone(),
                carry: variable_carry::VariableCarry::default(),
            };
            if let Err(error) = state.sessions.spawn(runner) {
                eprintln!("{error}");
            }
            // Sleep/wake events. A suspend waits (bounded by SUSPEND_WAIT)
            // for the driver to stop every service in parallel, so each can
            // finish its cleanup first (a software-mode run blanks its
            // screens and keeps software mode, `--blank-on-stop`).
            let power_events = sessions.clone();
            let sink: power::Sink = Arc::new(move |event| {
                let (done, finished) = mpsc::channel();
                let wait = event == power::PowerEvent::Suspend;
                let done = wait.then_some(done);
                if power_events
                    .send(session::Input::Power(event, done))
                    .is_ok()
                    && wait
                {
                    let _ = finished.recv_timeout(SUSPEND_WAIT);
                }
            });
            if let Err(error) = power::system_source().start(sink) {
                eprintln!("{error}");
            }
            // Hot-plug detection: the watcher emits `device://inventory` once
            // at start and whenever the input-capable device list changes.
            // Without it the app still works; devices can be listed on demand.
            let handle = app.handle().clone();
            let started = state.inventory.start(move |stop| {
                feed::watch_inventory(stop, feed::hid_inventory(), feed::wait, |payload| {
                    let _ = sessions.send(session::Input::Inventory(payload.devices.clone()));
                    if let Err(error) = handle.emit(feed::INVENTORY_EVENT, payload) {
                        eprintln!("could not emit the device inventory: {error}");
                    }
                })
            });
            if let Err(error) = started {
                eprintln!("{error}");
            }
            // Frontmost-app changes for the opt-in focused-app rules.
            let handle = app.handle().clone();
            let own_bundle_id = app.config().identifier.clone();
            if let Err(error) = focus::watch(own_bundle_id, move |bundle_id| {
                focus_changed(&handle, bundle_id);
            }) {
                eprintln!("{error}");
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            bootstrap,
            list_profiles,
            load_profile,
            profile_versions,
            load_profile_version,
            save_profile,
            delete_profile,
            import_mhz_profile,
            create_pack_profile,
            list_folder_packs,
            open_packs_folder,
            list_plugins,
            open_plugins_folder,
            enable_plugin,
            disable_plugin,
            set_plugin_secret,
            forget_plugin_secret,
            plugin_lookup,
            choose_plugin_folder,
            review_plugin_install,
            install_plugin,
            remove_plugin,
            import_profile,
            allow_imported_profile_execution,
            mark_all_profiles_for_review,
            validate_profile,
            export_profile,
            export_mhz,
            export_quick_map,
            reveal_quick_map,
            replay_demo,
            preview_binding,
            preview_keypad,
            list_live_devices,
            start_feed,
            stop_feed,
            set_dial_lighting,
            set_led_lighting,
            list_base_modules,
            reset_dial_lighting,
            read_led_state,
            demo_start,
            demo_end,
            demo_speed_pass,
            demo_speed_cancel,
            demo_key_image,
            demo_dial_image,
            start_service,
            stop_service,
            resume_session,
            stop_session,
            list_sessions,
            list_focus_rules,
            save_focus_rule,
            delete_focus_rule,
            set_focus_rules_enabled,
            focus_current_app,
            list_running_apps,
            choose_app,
            app_name,
            display_settings,
            set_display_settings,
            default_profile,
            set_default_profile,
            obs_settings,
            set_obs_settings,
            set_obs_password,
            obs_status,
            obs_catalog,
            obs_source_filters,
            obs_scene_sources,
            streamlabs_settings,
            set_streamlabs_settings,
            set_streamlabs_token,
            streamlabs_status,
            streamlabs_catalog,
            streamlabs_scene_sources,
            twitch_settings,
            set_twitch_settings,
            set_twitch_tokens,
            twitch_status,
            twitch_sign_in_start,
            twitch_sign_in_poll,
            twitch_categories,
            twitch_cancel_sign_in,
            twitch_sign_out,
            switch_session_profile,
            session_profile,
            apply_saved_profile,
            create_diagnostics,
            prepare_artwork,
            prepare_key_artwork,
            prepare_dial_animation,
            save_artwork,
            app_icon,
            app_icons,
            macro_record_start,
            macro_record_state,
            macro_record_stop,
            input_permissions,
            autostart_status,
            check_for_updates,
            open_release_page,
            open_about_link,
            set_autostart,
            menubar_status,
            set_menubar,
            set_module_turns,
            open_permission_settings,
            start_permission_drag,
            agent_tool_status,
            link_agent_tool,
            unlink_agent_tool,
            agent_signals
        ])
        .build(tauri::generate_context!())
        .expect("could not start the OpenStreamHub desktop app");

    app.run(|app, event| {
        if let tauri::RunEvent::Exit = event {
            let state = app.state::<AppState>();
            // Sessions end first so nothing restarts while services stop.
            // Both refuse later starts, so a session still busy past the
            // wait cannot spawn an orphan after stop_all.
            state.sessions.shutdown(Duration::from_millis(500));
            // Bounded: closes each child's stdin (so the modules return to
            // hardware mode, unlike a SIGINT stop, which blanks them), up to
            // STOP_GRACE, then SIGKILL; never joins.
            state.services.stop_all(service::STOP_GRACE);
            #[cfg(unix)]
            if let Some(host) = app.try_state::<plugin_host::PluginHost>() {
                host.stop_all();
            }
            state.feeds.stop_all();
            state.inventory.stop();
            #[cfg(unix)]
            if let Some(ingress) = app.try_state::<ingress::Ingress>() {
                ingress.stop();
            }
            return;
        }
        // Only user/system exit requests (code None) are routed through the
        // draft guard. An explicit app.exit(code) proceeds as requested.
        if let tauri::RunEvent::ExitRequested {
            ref api,
            code: None,
            ..
        } = event
            && app.get_webview_window("main").is_some()
        {
            // Tauri exit requests pass through the same draft guard as the
            // close button. The frontend can cancel it or destroy the window
            // after the user's decision. Once the last window is destroyed,
            // Tauri removes it before requesting exit again, so that final
            // request proceeds without a loop.
            api.prevent_exit();
            menubar::request_quit(app);
            return;
        }
        // Clicking the Dock icon (or opening the app again) while the window
        // is hidden in the menu bar brings it back.
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Reopen {
            has_visible_windows: false,
            ..
        } = event
        {
            menubar::show_window(app);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed(app_data: Result<PathBuf, String>) -> AppState {
        AppState {
            store: Mutex::new(Err("could not open storage".into())),
            app_data,
            feeds: feed::Feeds::default(),
            inventory: feed::InventoryWatcher::default(),
            services: service::Services::default(),
            sessions: session::Manager::default(),
            focus: focus::FocusState::open(Err("no app data".into())),
            display: display::DisplayState::open(Err("no app data".into())),
            last_profiles: startup::LastProfiles::open(Err("no app data".into())),
            obs: obs::ObsState::open(Err("no app data".into())),
            streamlabs: streamlabs::StreamlabsState::open(Err("no app data".into())),
            twitch: twitch::TwitchState::open(Err("no app data".into())),
            imports: import_flags::ImportFlags::open(Err("no app data".into())),
            artwork: tauri::async_runtime::Mutex::new(()),
        }
    }

    #[test]
    fn app_state_reports_the_store_open_error_for_every_storage_operation() {
        let state = failed(Err("no app data".into()));
        let mut called = false;
        let result = state.with_store(|_| {
            called = true;
            Ok(())
        });
        assert_eq!(result.unwrap_err(), "could not open storage");
        assert!(!called);
        assert_eq!(
            state.with_store(|store| store.list()).unwrap_err(),
            "could not open storage"
        );
        let error = state.bootstrap().unwrap_err();
        assert_eq!(error.message, "could not open storage");
        assert_eq!(error.storage_path, None);
    }

    #[test]
    fn bootstrap_retry_reopens_storage_after_the_folder_is_fixed() {
        let directory = tempfile::tempdir().unwrap();
        let app_data = directory.path().join("dev.openstreamhub");
        // A file where the app data folder belongs blocks opening storage.
        std::fs::write(&app_data, b"not a folder").unwrap();
        let state = AppState::open(Ok(app_data.clone()));
        let error = state.bootstrap().unwrap_err();
        assert!(error.message.contains("must be a directory"));
        assert_eq!(
            error.storage_path.as_deref(),
            Some(app_data.join("profiles").to_str().unwrap())
        );
        assert!(state.with_store(|store| store.list()).is_err());

        std::fs::remove_file(&app_data).unwrap();
        std::fs::create_dir(&app_data).unwrap();
        let bootstrap = state.bootstrap().unwrap();
        assert_eq!(bootstrap.profiles.len(), 1);
        assert!(state.with_store(|store| store.list()).is_ok());
    }

    /// Every command in `generate_handler!` must also be in the build.rs app
    /// manifest (which generates its permission file) and allowed by the main
    /// capability, or Tauri refuses it at runtime.
    #[test]
    fn invoke_handlers_build_manifest_and_capability_list_the_same_commands() {
        use std::collections::BTreeSet;
        fn quoted_or_bare(block: &str) -> BTreeSet<String> {
            block
                .split(',')
                .map(|item| item.trim().trim_matches('"').to_owned())
                .filter(|item| !item.is_empty())
                .collect()
        }
        let source = include_str!("lib.rs");
        let needle = concat!("generate_", "handler![");
        let start = source.find(needle).unwrap() + needle.len();
        let handlers = quoted_or_bare(&source[start..start + source[start..].find(']').unwrap()]);
        let build = include_str!("../build.rs");
        let start = build.find(".commands(&[").unwrap() + ".commands(&[".len();
        let manifest = quoted_or_bare(&build[start..start + build[start..].find(']').unwrap()]);
        assert_eq!(handlers, manifest, "generate_handler! vs build.rs");
        let capability: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/main.json")).unwrap();
        let allowed: BTreeSet<String> = capability["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|permission| permission.as_str())
            .filter_map(|permission| permission.strip_prefix("allow-"))
            .map(|permission| permission.replace('-', "_"))
            .collect();
        assert_eq!(
            handlers, allowed,
            "generate_handler! vs capabilities/main.json"
        );
        let generated = Path::new(env!("CARGO_MANIFEST_DIR")).join("permissions/autogenerated");
        for command in &handlers {
            assert!(
                generated.join(format!("{command}.toml")).is_file(),
                "missing permissions/autogenerated/{command}.toml"
            );
        }
    }

    #[test]
    fn app_state_runs_operations_against_an_open_store() {
        let directory = tempfile::tempdir().unwrap();
        let state = AppState::open(Ok(directory.path().join("app")));
        let bootstrap = state.bootstrap().unwrap();
        assert_eq!(bootstrap.profiles.len(), 1);
    }

    fn open_state() -> (tempfile::TempDir, AppState) {
        let directory = tempfile::tempdir().unwrap();
        let state = AppState::open(Ok(directory.path().join("app")));
        state.bootstrap().unwrap();
        (directory, state)
    }

    fn imported_state() -> (tempfile::TempDir, AppState, store::StoredProfile) {
        let (directory, state) = open_state();
        let file = mhz::tests::mhz(&mhz::tests::full_profile());
        let stored = state
            .import_mhz(&file, 1)
            .unwrap()
            .profiles
            .remove(0)
            .stored;
        (directory, state, stored)
    }

    fn save(
        state: &AppState,
        id: Option<&str>,
        profile: &Profile,
        source: Option<&str>,
    ) -> Result<store::StoredProfile, String> {
        state.save_profile(SaveProfileRequest {
            id: id.map(str::to_owned),
            profile: profile.clone(),
            expected_modified_at_ms: None,
            source_profile_id: source.map(str::to_owned),
            keep_version: false,
        })
    }

    fn flagged(state: &AppState, id: &str) -> bool {
        state
            .list()
            .unwrap()
            .profiles
            .iter()
            .find(|summary| summary.id == id)
            .unwrap()
            .dry_run_only
    }

    fn refused() -> Option<String> {
        Some(import_flags::DRY_RUN_ONLY.to_string())
    }

    fn pack_profile(name: &str) -> Profile {
        serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "name": name,
            "bindings": [{
                "module": "m131e", "control": 0, "gesture": "pressed",
                "action": {"type": "shortcut", "key": "space", "modifiers": []}
            }]
        }))
        .unwrap()
    }

    #[test]
    fn a_pack_profile_is_created_new_and_dry_run_only_and_its_copies_stay_so() {
        let (directory, state) = open_state();
        let existing = state.list().unwrap().profiles[0].clone();
        let existing_path = directory
            .path()
            .join(format!("app/profiles/{}.json", existing.id));
        let existing_bytes = std::fs::read(&existing_path).unwrap();

        let created = state
            .create_pack_profile(pack_profile("DaVinci Resolve"), 7)
            .unwrap();
        assert_eq!(created.profile.name, "DaVinci Resolve");
        let listing = state.list().unwrap();
        assert_eq!(listing.profiles.len(), 2);
        let summary = listing
            .profiles
            .iter()
            .find(|item| item.id == created.id)
            .unwrap();
        assert!(summary.dry_run_only);
        assert!(
            !listing
                .profiles
                .iter()
                .find(|item| item.id == existing.id)
                .unwrap()
                .dry_run_only
        );
        assert_eq!(std::fs::read(&existing_path).unwrap(), existing_bytes);
        let record = &state.imports.load().unwrap().profiles[&created.id];
        assert_eq!(
            (
                record.source.as_str(),
                record.dry_run_only,
                record.imported_at_ms
            ),
            ("pack", true, 7)
        );

        // The same content saved as a copy stays flagged, whatever its name or id.
        let copy = save(&state, None, &pack_profile("My copy"), None).unwrap();
        assert!(
            state
                .list()
                .unwrap()
                .profiles
                .iter()
                .find(|item| item.id == copy.id)
                .unwrap()
                .dry_run_only
        );
        // A second pack creates a second profile; the first is untouched.
        let second = state
            .create_pack_profile(pack_profile("Audacity"), 8)
            .unwrap();
        assert_ne!(second.id, created.id);
        assert_eq!(state.list().unwrap().profiles.len(), 4);
    }

    #[test]
    fn a_json_import_that_opens_a_terminal_is_dry_run_only_until_allowed() {
        let (_directory, state) = open_state();
        let mut terminal = pack_profile("Agents");
        terminal.bindings[0].action = cooltek_sdk_service::Action::TerminalCommand {
            app: cooltek_sdk_service::TerminalApp::Iterm2,
            command: "codex".into(),
            directory: Some("~/code".into()),
        };
        let imported = state.import_profile(terminal.clone(), 11).unwrap();
        let flagged = |id: &str| flagged(&state, id);
        assert!(flagged(&imported.id));
        let record = &state.imports.load().unwrap().profiles[&imported.id];
        assert_eq!(
            (
                record.source.as_str(),
                record.dry_run_only,
                record.imported_at_ms
            ),
            ("import", true, 11)
        );
        // An Execute run refuses it until it is allowed.
        assert_eq!(
            state
                .execution_guard()
                .blocks(Some(&imported.id), None, &imported.profile),
            refused()
        );
        // A copy stays flagged by its content.
        let copy = save(&state, None, &terminal, None).unwrap();
        assert!(flagged(&copy.id));
        // The usual review clears it.
        state
            .allow_execution(AllowRequest {
                id: imported.id.clone(),
                content_hash: imported.content_hash.clone(),
            })
            .unwrap();
        assert!(!flagged(&imported.id));

        // A JSON import without one stays an ordinary profile.
        let plain = state.import_profile(pack_profile("Plain"), 12).unwrap();
        assert!(!flagged(&plain.id));
        assert!(
            !state
                .imports
                .load()
                .unwrap()
                .profiles
                .contains_key(&plain.id)
        );
        // An invalid profile creates nothing.
        let before = state.list().unwrap().profiles.len();
        let mut invalid = terminal;
        invalid.bindings[0].action = cooltek_sdk_service::Action::TerminalCommand {
            app: cooltek_sdk_service::TerminalApp::Terminal,
            command: "claude\nid".into(),
            directory: None,
        };
        assert!(state.import_profile(invalid, 13).is_err());
        assert_eq!(state.list().unwrap().profiles.len(), before);
    }

    #[test]
    fn every_bundled_preset_pack_holds_a_profile_the_service_accepts() {
        let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../presets");
        let mut checked = 0;
        for entry in std::fs::read_dir(&directory).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|extension| extension != "json") {
                continue;
            }
            let pack: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            let profile: Profile = serde_json::from_value(pack["profile"].clone())
                .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            replay::validate_profile(&profile)
                .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            checked += 1;
        }
        assert!(checked >= 7, "only {checked} packs found");
    }

    #[test]
    fn an_invalid_pack_profile_creates_nothing() {
        let (_directory, state) = open_state();
        let mut bad = pack_profile("Bad");
        bad.bindings[0].control = 99;
        assert!(state.create_pack_profile(bad, 1).is_err());
        assert_eq!(state.list().unwrap().profiles.len(), 1);
    }

    #[test]
    fn an_mhz_import_creates_new_dry_run_only_profiles_and_never_overwrites() {
        let (directory, state) = open_state();
        let existing = state.list().unwrap().profiles[0].clone();
        let existing_path = directory
            .path()
            .join(format!("app/profiles/{}.json", existing.id));
        let existing_bytes = std::fs::read(&existing_path).unwrap();
        let file = mhz::tests::mhz(&mhz::tests::full_profile());

        let first = state.import_mhz(&file, 42).unwrap();
        assert_eq!(first.profiles.len(), 1);
        assert_eq!(first.source_sha256, mhz::sha256_hex(&file));
        let imported = &first.profiles[0];
        assert_eq!(imported.stored.profile.name, "Desk setup (imported)");
        assert_eq!(imported.report.profile_name, "Desk setup (imported)");
        let second = state.import_mhz(&file, 43).unwrap();
        assert_eq!(
            second.profiles[0].stored.profile.name,
            "Desk setup (imported 2)"
        );
        let listing = state.list().unwrap();
        assert_eq!(listing.profiles.len(), 3);
        assert_eq!(listing.import_flags_error, None);
        for summary in &listing.profiles {
            assert_eq!(
                summary.dry_run_only,
                summary.id != existing.id,
                "{summary:?}"
            );
        }
        assert!(
            state
                .bootstrap()
                .unwrap()
                .profiles
                .iter()
                .any(|s| s.dry_run_only)
        );
        assert_eq!(std::fs::read(&existing_path).unwrap(), existing_bytes);
        let records = state.imports.load().unwrap();
        let record = &records.profiles[&imported.stored.id];
        assert_eq!(
            (
                record.source.as_str(),
                record.dry_run_only,
                record.imported_at_ms
            ),
            ("mhz", true, 42)
        );
        assert!(
            records
                .flagged_hashes
                .contains_key(&imported.stored.content_hash)
        );
        assert!(
            directory
                .path()
                .join("app/profiles")
                .join(import_flags::SENTINEL)
                .is_file()
        );
        let stored_text = std::fs::read_to_string(
            directory
                .path()
                .join(format!("app/profiles/{}.json", imported.stored.id)),
        )
        .unwrap()
            + &std::fs::read_to_string(directory.path().join("app/imported-profiles.json"))
                .unwrap();
        for secret in [
            mhz::tests::BASE_SERIAL,
            mhz::tests::KEYPAD_SERIAL,
            "someone",
        ] {
            assert!(!stored_text.contains(secret), "{secret} stored");
        }
    }

    #[test]
    fn a_rejected_mhz_file_leaves_no_profile_and_no_record() {
        let (directory, state) = open_state();
        for bad in [
            b"garbage".to_vec(),
            vec![0; mhz::archive::MAX_ARCHIVE_BYTES + 1],
            mhz::tests::zip(&[mhz::tests::item("profile1_A", b"{")]),
        ] {
            assert!(state.import_mhz(&bad, 1).is_err());
        }
        assert_eq!(state.list().unwrap().profiles.len(), 1);
        assert!(!directory.path().join("app/imported-profiles.json").exists());
        std::fs::write(directory.path().join("app/imported-profiles.json"), b"{").unwrap();
        let file = mhz::tests::mhz(&mhz::tests::full_profile());
        assert!(state.import_mhz(&file, 1).is_err());
        assert_eq!(state.list().unwrap().profiles.len(), 1);
    }

    #[test]
    fn deleting_the_open_profile_keeps_its_draft_dry_run_only_for_start_and_save() {
        let (_directory, state, imported) = imported_state();
        state
            .with_store(|store| store.delete(&imported.id, None))
            .unwrap();
        // The draft stays open with no saved id; its source id is gone.
        assert_eq!(
            state.execution_block(None, None, &imported.profile),
            refused()
        );
        assert_eq!(
            state.execution_block(None, Some(&imported.id), &imported.profile),
            refused()
        );
        let mut edited = imported.profile.clone();
        edited.bindings.clear();
        assert_eq!(
            state.execution_block(None, Some(&imported.id), &edited),
            refused()
        );
        // Saving the draft again, with or without its source, stays flagged.
        let resaved = save(&state, None, &imported.profile, None).unwrap();
        assert!(flagged(&state, &resaved.id));
        let edited_saved = save(&state, None, &edited, Some(&imported.id)).unwrap();
        assert!(flagged(&state, &edited_saved.id));
        assert_eq!(
            state.execution_block(Some(&edited_saved.id), None, &edited),
            refused()
        );
    }

    #[test]
    fn copies_and_re_imported_exports_stay_dry_run_only_without_any_hint() {
        let (_directory, state, imported) = imported_state();
        // A JSON export re-imported: a new profile with a new name, no source.
        let mut exported = imported.profile.clone();
        exported.name = "Desk (imported 3)".into();
        let reimported = save(&state, None, &exported, None).unwrap();
        assert!(flagged(&state, &reimported.id));
        assert_eq!(
            state.execution_block(Some(&reimported.id), None, &reimported.profile),
            refused()
        );
        // A bogus source hint does not help either.
        let bogus = save(
            &state,
            None,
            &exported,
            Some(&uuid::Uuid::new_v4().to_string()),
        )
        .unwrap();
        assert!(flagged(&state, &bogus.id));
        // An edited draft is refused through its source and, once saved with
        // that source, its new content hash is flagged for later copies.
        let mut edited = imported.profile.clone();
        edited.bindings.clear();
        edited.name = "Edited".into();
        assert_eq!(
            state.execution_block(None, Some(&imported.id), &edited),
            refused()
        );
        save(&state, None, &edited, Some(&imported.id)).unwrap();
        let copy_of_edit = save(&state, None, &edited, None).unwrap();
        assert!(flagged(&state, &copy_of_edit.id));
    }

    #[test]
    fn saving_flagged_content_over_an_unflagged_profile_flags_that_profile() {
        let (_directory, state, imported) = imported_state();
        let other = state
            .list()
            .unwrap()
            .profiles
            .into_iter()
            .find(|summary| !summary.dry_run_only)
            .unwrap();
        let mut over = imported.profile.clone();
        over.name = "Everyday".into();
        let saved = save(&state, Some(&other.id), &over, Some(&other.id)).unwrap();
        assert_eq!(saved.id, other.id);
        assert!(flagged(&state, &other.id));
        assert_eq!(
            state.execution_block(Some(&other.id), Some(&other.id), &over),
            refused()
        );
        // An unrelated profile still runs.
        let plain = crate::test_profiles::folders();
        let fresh = save(&state, None, &plain, None).unwrap();
        assert!(!flagged(&state, &fresh.id));
        assert_eq!(
            state.execution_block(Some(&fresh.id), Some(&fresh.id), &plain),
            None
        );
    }

    #[test]
    fn allowing_needs_the_reviewed_content_hash_and_clears_id_and_hash() {
        let (_directory, state, imported) = imported_state();
        let copy = save(&state, None, &imported.profile, Some(&imported.id)).unwrap();
        let wrong = AllowRequest {
            id: imported.id.clone(),
            content_hash: "0".repeat(64),
        };
        assert_eq!(
            state.allow_execution(wrong).unwrap_err(),
            store::CONFLICT_ERROR
        );
        assert!(flagged(&state, &imported.id));
        let allow = || AllowRequest {
            id: imported.id.clone(),
            content_hash: imported.content_hash.clone(),
        };
        let listing = state.allow_execution(allow()).unwrap();
        assert!(
            !listing
                .profiles
                .iter()
                .find(|p| p.id == imported.id)
                .unwrap()
                .dry_run_only
        );
        assert_eq!(
            state.execution_block(Some(&imported.id), Some(&imported.id), &imported.profile),
            None
        );
        assert!(state.allow_execution(allow()).is_err());
        // The copy keeps its own id flag.
        assert!(flagged(&state, &copy.id));
        assert_eq!(
            state.execution_block(Some(&copy.id), None, &copy.profile),
            refused()
        );
    }

    #[test]
    fn a_missing_or_damaged_list_fails_closed_until_everything_is_marked_for_review() {
        let (directory, state, imported) = imported_state();
        let plain = crate::test_profiles::folders();
        let list = directory.path().join("app/imported-profiles.json");
        for damage in [None, Some(&b"{"[..])] {
            match damage {
                None => std::fs::remove_file(&list).unwrap(),
                Some(bytes) => std::fs::write(&list, bytes).unwrap(),
            }
            let blocked = state.execution_block(None, None, &plain).unwrap();
            assert!(blocked.starts_with("actions cannot run"), "{blocked}");
            let listing = state.list().unwrap();
            assert!(listing.import_flags_error.is_some());
            assert!(listing.profiles.iter().all(|summary| summary.dry_run_only));
            assert!(state.bootstrap().unwrap().import_flags_error.is_some());
            let listing = state.mark_all_for_review().unwrap();
            assert_eq!(listing.import_flags_error, None);
            assert!(listing.profiles.iter().all(|summary| summary.dry_run_only));
            assert_eq!(
                state.execution_block(Some(&imported.id), None, &imported.profile),
                refused()
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_rollback_that_cannot_delete_keeps_the_record_and_reports_it() {
        use std::os::unix::fs::PermissionsExt;
        let (directory, state, imported) = imported_state();
        let profiles = directory.path().join("app/profiles");
        let done = vec![ImportedProfile {
            stored: imported.clone(),
            report: mhz::convert(&mhz::tests::mhz(&mhz::tests::full_profile()))
                .unwrap()
                .remove(0)
                .report,
        }];
        std::fs::set_permissions(&profiles, std::fs::Permissions::from_mode(0o500)).unwrap();
        let left = state
            .with_store(|store| Ok(state.roll_back(store, &done)))
            .unwrap();
        std::fs::set_permissions(&profiles, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(left, std::slice::from_ref(&imported.profile.name));
        assert!(state.imports.load().unwrap().profiles[&imported.id].dry_run_only);
        assert!(flagged(&state, &imported.id));
        // When the delete works, the record goes; the content hash stays.
        let left = state
            .with_store(|store| Ok(state.roll_back(store, &done)))
            .unwrap();
        assert!(left.is_empty());
        let records = state.imports.load().unwrap();
        assert!(!records.profiles.contains_key(&imported.id));
        assert!(records.flagged_hashes.contains_key(&imported.content_hash));
    }

    #[test]
    fn new_command_arguments_refuse_unknown_fields() {
        let profile = serde_json::to_value(crate::test_profiles::folders()).unwrap();
        let ok: SaveProfileRequest = serde_json::from_value(serde_json::json!({
            "id": null, "profile": profile, "expectedModifiedAtMs": null, "sourceProfileId": "x"
        }))
        .unwrap();
        assert_eq!(ok.source_profile_id.as_deref(), Some("x"));
        for typo in [
            "copyOf",
            "sourceProfileID",
            "source_profile_id",
            "expected_modified_at_ms",
        ] {
            let mut value = serde_json::json!({ "id": null, "profile": profile });
            value[typo] = serde_json::json!("x");
            assert!(
                serde_json::from_value::<SaveProfileRequest>(value).is_err(),
                "{typo}"
            );
        }
        assert!(
            serde_json::from_value::<AllowRequest>(
                serde_json::json!({"id": "a", "contentHash": "h"})
            )
            .is_ok()
        );
        assert!(
            serde_json::from_value::<AllowRequest>(
                serde_json::json!({"id": "a", "expectedModifiedAtMs": 1})
            )
            .is_err()
        );
    }

    #[test]
    fn an_exported_edit_of_a_flagged_draft_stays_flagged_when_imported_again() {
        let (_directory, state, imported) = imported_state();
        // Edited, unsaved, then exported: the file holds content nobody saved.
        let mut edited = imported.profile.clone();
        edited.bindings.clear();
        edited.name = "Edited".into();
        state
            .export_profile(ExportRequest {
                profile: edited.clone(),
                source_profile_id: Some(imported.id.clone()),
            })
            .unwrap();
        // Imported again as JSON: a new profile with no source.
        edited.name = "Edited (imported)".into();
        let reimported = save(&state, None, &edited, None).unwrap();
        assert!(flagged(&state, &reimported.id));
        assert_eq!(state.execution_block(None, None, &edited), refused());
    }

    #[cfg(unix)]
    #[test]
    fn an_export_that_drops_a_legacy_secret_keeps_the_dry_run_flag() {
        let (directory, state, imported) = imported_state();
        let app_data = directory.path().join("app");
        let folder = plugins::dir(&app_data).join("com.example.lights");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join(plugins::MANIFEST_FILE),
            serde_json::json!({
                "schema": 1, "id": "com.example.lights", "name": "Lights", "version": "1.0.0",
                "command": ["bin/lights"],
                "actions": [{ "id": "login", "label": "Log in", "params": [
                    { "id": "token", "label": "Token", "type": "text", "secret": true }
                ] }]
            })
            .to_string(),
        )
        .unwrap();
        let mut legacy = imported.profile.clone();
        legacy.bindings[0].action = serde_json::from_value(serde_json::json!({
            "type": "plugin", "plugin": "com.example.lights", "min_version": "1.0.0",
            "action": "login", "params": { "token": "old" }
        }))
        .unwrap();
        // Flagged by its content only, as an imported file that was never saved would be.
        let given = import_flags::content_hash(&legacy);
        state
            .with_store(|store| {
                state.imports.update(&saved_hashes(store)?, |records| {
                    records.flag_hash(&given, true);
                    Ok(())
                })
            })
            .unwrap();
        let result = state
            .export_profile(ExportRequest {
                profile: legacy.clone(),
                source_profile_id: None,
            })
            .unwrap();
        assert_eq!(result.dropped_secrets, ["Token (com.example.lights)"]);
        let mut stripped = legacy;
        plugins::strip_secrets(&mut stripped, &app_data);
        assert!(
            state
                .imports
                .load()
                .unwrap()
                .flagged_hashes
                .contains_key(&import_flags::content_hash(&stripped))
        );
    }

    /// A schema-5 profile whose every action has an official counterpart.
    fn mappable_profile() -> Profile {
        use cooltek_sdk_service::{
            Action, Binding, KeypadBinding, KeypadLayout, KeypadPage, KeypadTile, Modifier,
        };
        let mut slots: Vec<Option<KeypadTile>> = vec![None; KeypadLayout::KEY_COUNT];
        slots[0] = Some(KeypadTile::Action {
            label: "Copy".into(),
            bindings: vec![KeypadBinding {
                gesture: Gesture::Pressed,
                serial_number: None,
                action: Action::Shortcut {
                    key: "c".into(),
                    modifiers: vec![Modifier::Control],
                },
            }],
            faces: Vec::new(),
        });
        Profile {
            schema_version: Profile::CURRENT_SCHEMA,
            name: "Desk".into(),
            bindings: vec![
                Binding {
                    module: ServiceModule::M003K,
                    control: 0,
                    gesture: Gesture::Clockwise,
                    serial_number: None,
                    action: Action::Volume { delta: 5 },
                },
                Binding {
                    module: ServiceModule::M003K,
                    control: 0,
                    gesture: Gesture::CounterClockwise,
                    serial_number: None,
                    action: Action::Volume { delta: -5 },
                },
            ],
            keypad: Some(KeypadLayout {
                pages: vec![KeypadPage {
                    id: KeypadLayout::ROOT_PAGE_ID.into(),
                    name: "Root".into(),
                    slots,
                    artwork: Default::default(),
                }],
            }),
            dial_functions: None,
            dial_display: None,
            screen_brightness: None,
            variables: Vec::new(),
        }
    }

    #[test]
    fn an_mhz_export_writes_an_archive_that_imports_back_as_the_same_profile() {
        let (directory, state, _imported) = imported_state();
        let profile = mappable_profile();
        let result = state
            .export_mhz(
                ExportRequest {
                    profile: profile.clone(),
                    source_profile_id: Some("saved-1".into()),
                },
                Some("M4315-123456".into()),
            )
            .unwrap();
        assert!(result.path.ends_with(".mhz"), "{}", result.path);
        assert!(result.path.contains("/exports/desk-"), "{}", result.path);
        let bytes = std::fs::read(&result.path).unwrap();
        assert_eq!(bytes.len() as u64, result.bytes);
        // The written file is one archive the importer reads, and it maps
        // back to exactly the exported profile.
        let contents = mhz::archive::read(&bytes).unwrap();
        assert_eq!(contents.profiles.len(), 1);
        // The entry name carries the passed serial, reduced to its letters
        // and digits as the official format requires (the hyphen goes).
        assert_eq!(contents.profiles[0].entry_serial, "M4315123456");
        let converted = mhz::convert(&bytes).unwrap();
        assert_eq!(converted.len(), 1);
        assert_eq!(converted[0].profile, profile);
        let _ = directory;
    }

    #[test]
    fn an_mhz_export_without_a_base_serial_uses_the_fallback_serial() {
        let (_directory, state, _imported) = imported_state();
        let profile = mappable_profile();
        let result = state
            .export_mhz(
                ExportRequest {
                    profile,
                    source_profile_id: None,
                },
                None,
            )
            .unwrap();
        let bytes = std::fs::read(&result.path).unwrap();
        let contents = mhz::archive::read(&bytes).unwrap();
        assert_eq!(
            contents.profiles[0].entry_serial,
            mhz::export::FALLBACK_BASE_SERIAL
        );
    }

    #[test]
    fn an_mhz_export_refuses_a_profile_with_an_unmappable_action() {
        let (directory, state, _imported) = imported_state();
        let mut profile = mappable_profile();
        let tile = profile.keypad.as_mut().unwrap().pages[0].slots[0]
            .as_mut()
            .unwrap();
        let cooltek_sdk_service::KeypadTile::Action { bindings, .. } = tile else {
            unreachable!("the fixture binds a key")
        };
        bindings[0].action = cooltek_sdk_service::Action::Timer {
            seconds: 5,
            label: None,
            sound: None,
        };
        let error = state
            .export_mhz(
                ExportRequest {
                    profile,
                    source_profile_id: None,
                },
                None,
            )
            .unwrap_err();
        assert!(
            error.contains("cannot be exported as an official .mhz file"),
            "{error}"
        );
        assert!(error.contains("timer"), "{error}");
        assert!(error.contains("key 1"), "{error}");
        assert!(!directory.path().join("app/exports").exists());
    }

    #[test]
    fn an_mhz_export_of_a_flagged_source_flags_the_exported_content_like_the_json_export() {
        let (_directory, state, imported) = imported_state();
        let profile = mappable_profile();
        assert!(
            !state
                .imports
                .load()
                .unwrap()
                .flagged_hashes
                .contains_key(&import_flags::content_hash(&profile))
        );
        let result = state
            .export_mhz(
                ExportRequest {
                    profile: profile.clone(),
                    source_profile_id: Some(imported.id.clone()),
                },
                None,
            )
            .unwrap();
        assert!(result.path.ends_with(".mhz"));
        assert!(
            state
                .imports
                .load()
                .unwrap()
                .flagged_hashes
                .contains_key(&import_flags::content_hash(&profile))
        );
    }

    #[test]
    fn a_failed_save_over_an_unflagged_profile_does_not_flag_it() {
        let (_directory, state, imported) = imported_state();
        let other = state
            .list()
            .unwrap()
            .profiles
            .into_iter()
            .find(|summary| !summary.dry_run_only)
            .unwrap();
        let error = state
            .save_profile(SaveProfileRequest {
                id: Some(other.id.clone()),
                profile: imported.profile.clone(),
                expected_modified_at_ms: Some(other.modified_at_ms + 1),
                source_profile_id: Some(other.id.clone()),
                keep_version: false,
            })
            .unwrap_err();
        assert_eq!(error, store::CONFLICT_ERROR);
        assert!(!flagged(&state, &other.id));
        assert!(
            !state
                .imports
                .load()
                .unwrap()
                .profiles
                .contains_key(&other.id)
        );
    }

    #[test]
    fn marking_everything_for_review_keeps_hashes_of_deleted_imports() {
        let (directory, state, imported) = imported_state();
        state
            .with_store(|store| store.delete(&imported.id, None))
            .unwrap();
        std::fs::write(directory.path().join("app/imported-profiles.json"), b"{").unwrap();
        state.mark_all_for_review().unwrap();
        // The deleted profile's open draft, saved again, is still dry run only.
        assert_eq!(
            state.execution_block(None, None, &imported.profile),
            refused()
        );
        let resaved = save(&state, None, &imported.profile, None).unwrap();
        assert!(flagged(&state, &resaved.id));
    }

    #[test]
    fn r4_compaction_never_unflags_a_live_profile_and_refuses_an_over_cap_write() {
        let (_directory, state, imported) = imported_state();
        // More than 1,024 tombstoned flagged rounds and more than 4,096 pinned
        // export fingerprints, all newer than the import.
        let mut records = state.imports.load().unwrap();
        for index in 0..1100u64 {
            let id = uuid::Uuid::new_v4().to_string();
            let _ = records.flag(
                &id,
                &format!("{:064x}", index + 1),
                "derived",
                1_000 + index,
            );
            records.profiles.get_mut(&id).unwrap().deleted = true;
        }
        for index in 0..4200u64 {
            records.flag_hash(&format!("{:064x}", 100_000 + index), true);
        }
        state
            .imports
            .replace(&state.with_store(saved_hashes).unwrap(), &records)
            .unwrap();
        let records = state.imports.load().unwrap();
        assert!(records.profiles.len() <= import_flags::MAX_RECORDS);
        assert!(records.flagged_hashes.len() <= import_flags::MAX_HASHES);
        // The live import stays blocked: listed, Start, a hint-less copy, an
        // edited draft with its source.
        assert!(flagged(&state, &imported.id));
        assert_eq!(
            state.execution_block(Some(&imported.id), None, &imported.profile),
            refused()
        );
        assert_eq!(
            state.execution_block(None, None, &imported.profile),
            refused()
        );
        let mut edited = imported.profile.clone();
        edited.bindings.clear();
        assert_eq!(
            state.execution_block(None, Some(&imported.id), &edited),
            refused()
        );
        let copy = save(&state, None, &imported.profile, None).unwrap();
        assert!(flagged(&state, &copy.id));
        // More live records than the cap: the write is refused, nothing cleared.
        let mut over = state.imports.load().unwrap();
        for index in 0..=import_flags::MAX_RECORDS as u64 {
            over.flag(
                &uuid::Uuid::new_v4().to_string(),
                &format!("{:064x}", 900_000 + index),
                "derived",
                5_000 + index,
            );
        }
        assert!(
            state
                .imports
                .replace(&state.with_store(saved_hashes).unwrap(), &over)
                .is_err()
        );
        assert!(flagged(&state, &imported.id));
        assert_eq!(
            state.execution_block(None, None, &imported.profile),
            refused()
        );
        // Deleting a saved profile turns its record into a tombstone.
        state.delete_profile(&copy.id, None).unwrap();
        assert!(state.imports.load().unwrap().profiles[&copy.id].deleted);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn r4_a_failed_save_keeps_the_fingerprint_of_the_version_on_disk() {
        let (directory, state, imported) = imported_state();
        let path = directory
            .path()
            .join(format!("app/profiles/{}.json", imported.id));
        let mut edited = imported.profile.clone();
        edited.bindings.clear();
        let lock = |flag: &str| {
            assert!(
                std::process::Command::new("chflags")
                    .arg(flag)
                    .arg(&path)
                    .status()
                    .unwrap()
                    .success()
            );
        };
        lock("uchg");
        let result = save(&state, Some(&imported.id), &edited, Some(&imported.id));
        lock("nouchg");
        assert!(result.is_err());
        // A hint-less copy of the version still on disk stays dry run only.
        assert_eq!(
            state.execution_block(None, None, &imported.profile),
            refused()
        );
        let copy = save(&state, None, &imported.profile, None).unwrap();
        assert!(flagged(&state, &copy.id));
    }

    #[test]
    fn r4_saves_that_could_derive_from_flagged_content_are_refused_while_the_list_is_unreadable() {
        let (directory, state, imported) = imported_state();
        let other = state
            .list()
            .unwrap()
            .profiles
            .into_iter()
            .find(|summary| !summary.dry_run_only)
            .unwrap();
        let list = directory.path().join("app/imported-profiles.json");
        let good = std::fs::read(&list).unwrap();
        std::fs::write(&list, b"{").unwrap();
        let mut edited = imported.profile.clone();
        edited.bindings.clear();
        assert!(save(&state, Some(&other.id), &edited, Some(&other.id)).is_err());
        assert!(save(&state, None, &edited, Some(&imported.id)).is_err());
        assert!(save(&state, Some(&imported.id), &edited, Some(&imported.id)).is_err());
        // A brand-new profile without a source can still be saved; content
        // matching a flagged fingerprint is caught by content once the list
        // is readable again.
        let fresh = save(&state, None, &imported.profile, None).unwrap();
        std::fs::write(&list, good).unwrap();
        assert!(flagged(&state, &fresh.id));
        assert_eq!(
            state.execution_block(Some(&fresh.id), None, &fresh.profile),
            refused()
        );
    }

    fn unflagged(state: &AppState) -> store::ProfileSummary {
        state
            .list()
            .unwrap()
            .profiles
            .into_iter()
            .find(|summary| !summary.dry_run_only)
            .unwrap()
    }

    #[test]
    fn r5_a_copy_saved_without_a_record_stays_flagged_when_the_original_is_edited() {
        let (directory, state, imported) = imported_state();
        let list = directory.path().join("app/imported-profiles.json");
        let good = std::fs::read(&list).unwrap();
        std::fs::write(&list, b"{").unwrap();
        let copy = save(&state, None, &imported.profile, None).unwrap();
        std::fs::write(&list, good).unwrap();
        let mut edited = imported.profile.clone();
        edited.bindings.clear();
        save(&state, Some(&imported.id), &edited, Some(&imported.id)).unwrap();
        assert!(flagged(&state, &copy.id));
        assert_eq!(
            state.execution_block(Some(&copy.id), Some(&copy.id), &copy.profile),
            refused()
        );
    }

    #[test]
    fn r5_a_save_that_reached_the_disk_keeps_its_flag_when_the_flush_fails() {
        let (_directory, state, imported) = imported_state();
        let other = unflagged(&state);
        let mut over = imported.profile.clone();
        over.name = "Everyday".into();
        store::fault::SYNC.with(|fault| fault.set(true));
        let result = save(&state, Some(&other.id), &over, Some(&other.id));
        store::fault::SYNC.with(|fault| fault.set(false));
        assert!(result.is_err());
        // The new content is on disk, so the target stays flagged by id: an
        // edit of it (no other hint) is still dry run only.
        let mut edited = over.clone();
        edited.bindings.clear();
        let saved = save(&state, Some(&other.id), &edited, Some(&other.id)).unwrap();
        assert!(flagged(&state, &saved.id));
    }

    #[test]
    fn r5_recovery_restores_the_ids_of_deleted_imports() {
        let (directory, state, imported) = imported_state();
        state.delete_profile(&imported.id, None).unwrap();
        std::fs::write(directory.path().join("app/imported-profiles.json"), b"{").unwrap();
        state.mark_all_for_review().unwrap();
        let mut edited = imported.profile.clone();
        edited.bindings.clear();
        assert_eq!(
            state.execution_block(None, Some(&imported.id), &edited),
            refused()
        );
    }

    #[test]
    fn r5_a_delete_while_the_list_is_unreadable_is_remembered_for_recovery() {
        let (directory, state, imported) = imported_state();
        std::fs::write(directory.path().join("app/imported-profiles.json"), b"{").unwrap();
        state.delete_profile(&imported.id, None).unwrap();
        state.mark_all_for_review().unwrap();
        let mut edited = imported.profile.clone();
        edited.bindings.clear();
        assert_eq!(
            state.execution_block(None, Some(&imported.id), &edited),
            refused()
        );
    }

    #[test]
    fn r5_a_failed_import_leaves_no_live_record_for_a_missing_profile() {
        let (directory, state) = open_state();
        let file = mhz::tests::mhz(&mhz::tests::full_profile());
        store::fault::WRITE.with(|fault| fault.set(true));
        let result = state.import_mhz(&file, 1);
        store::fault::WRITE.with(|fault| fault.set(false));
        assert!(result.is_err());
        let profiles = directory.path().join("app/profiles");
        for (id, record) in state.imports.load().unwrap().profiles {
            assert!(
                record.deleted || profiles.join(format!("{id}.json")).is_file(),
                "live record for missing {id}"
            );
        }
    }

    #[test]
    fn r6_a_recordless_flagged_copy_stays_flagged_when_edited() {
        let (directory, state, imported) = imported_state();
        let list = directory.path().join("app/imported-profiles.json");
        let good = std::fs::read(&list).unwrap();
        std::fs::write(&list, b"{").unwrap();
        let copy = save(&state, None, &imported.profile, None).unwrap();
        std::fs::write(&list, good).unwrap();
        let mut edited = copy.profile.clone();
        edited.bindings.clear();
        // An unsaved edit of the copy (the copy is its source) is blocked.
        assert_eq!(
            state.execution_block(None, Some(&copy.id), &edited),
            refused()
        );
        // Saving the edit keeps the copy dry run only.
        let saved = save(&state, Some(&copy.id), &edited, Some(&copy.id)).unwrap();
        assert!(flagged(&state, &saved.id));
        assert_eq!(
            state.execution_block(Some(&saved.id), Some(&saved.id), &saved.profile),
            refused()
        );
    }

    fn parses() -> usize {
        store::fault::PARSES.with(std::cell::Cell::get)
    }

    #[test]
    fn r6_listing_and_flagged_saves_do_not_reparse_every_profile() {
        let (_directory, state, imported) = imported_state();
        for index in 0..20 {
            let mut profile = crate::test_profiles::folders();
            profile.name = format!("P{index}");
            profile.bindings[0].action = cooltek_sdk_service::Action::Volume {
                delta: index as i16 + 1,
            };
            save(&state, None, &profile, None).unwrap();
        }
        state.list().unwrap();
        let before = parses();
        state.list().unwrap();
        assert_eq!(parses() - before, 0, "an unchanged listing parses nothing");
        let mut edited = imported.profile.clone();
        edited.bindings.clear();
        let before = parses();
        save(&state, Some(&imported.id), &edited, Some(&imported.id)).unwrap();
        assert!(parses() - before <= 5, "{}", parses() - before);
        let before = parses();
        state.mark_all_for_review().unwrap();
        assert!(parses() - before <= 2, "{}", parses() - before);
    }

    #[test]
    fn r6_mark_all_refuses_when_not_every_profile_can_be_listed() {
        let (directory, state, _imported) = imported_state();
        let profiles = directory.path().join("app/profiles");
        let bytes = serde_json::to_vec(&crate::test_profiles::folders()).unwrap();
        for _ in 0..store::MAX_PROFILES {
            std::fs::write(
                profiles.join(format!("{}.json", uuid::Uuid::new_v4())),
                &bytes,
            )
            .unwrap();
        }
        let error = state.mark_all_for_review().unwrap_err();
        assert!(error.contains("profile files"), "{error}");
    }

    #[test]
    fn r6_an_import_whose_flush_fails_leaves_no_unreported_profile() {
        let (_directory, state) = open_state();
        let before = state.list().unwrap().profiles.len();
        let file = mhz::tests::mhz(&mhz::tests::full_profile());
        store::fault::SYNC.with(|fault| fault.set(true));
        let result = state.import_mhz(&file, 1);
        store::fault::SYNC.with(|fault| fault.set(false));
        let error = result.unwrap_err();
        let after = state.list().unwrap().profiles;
        assert!(
            after.len() == before || after.iter().any(|p| error.contains(&p.name)),
            "{error}: {after:?}"
        );
    }

    #[test]
    fn r6_recovery_reports_an_unreadable_marker_and_deletes_refuse_without_one() {
        let (directory, state, imported) = imported_state();
        let marker = directory
            .path()
            .join("app/profiles")
            .join(import_flags::SENTINEL);
        std::fs::write(directory.path().join("app/imported-profiles.json"), b"{").unwrap();
        // An oversized marker cannot be read: recovery says so.
        std::fs::write(&marker, vec![b'x'; 2 * 1024 * 1024]).unwrap();
        let error = state.mark_all_for_review().unwrap_err();
        assert!(error.contains("marker"), "{error}");
        // A delete that cannot be remembered for recovery is refused.
        std::fs::remove_file(&marker).unwrap();
        std::fs::create_dir(&marker).unwrap();
        assert!(state.delete_profile(&imported.id, None).is_err());
        assert!(state.with_store(|store| store.load(&imported.id)).is_ok());
    }

    #[test]
    fn r7_allow_recomputes_the_hash_of_a_same_stamp_rewrite() {
        let (directory, state, imported) = imported_state();
        let path = directory
            .path()
            .join(format!("app/profiles/{}.json", imported.id));
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"delta\": -5"));
        // Same length, same modification time, different content.
        std::fs::write(&path, text.replacen("\"delta\": -5", "\"delta\": -6", 1)).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(before))
            .unwrap();
        state.list().unwrap();
        let error = state
            .allow_execution(AllowRequest {
                id: imported.id.clone(),
                content_hash: imported.content_hash.clone(),
            })
            .unwrap_err();
        assert_eq!(error, store::CONFLICT_ERROR);
        let rewritten = state.with_store(|store| store.load(&imported.id)).unwrap();
        assert_ne!(rewritten.content_hash, imported.content_hash);
        assert_eq!(
            state.execution_block(Some(&imported.id), Some(&imported.id), &rewritten.profile),
            refused()
        );
    }

    #[test]
    fn r7_an_import_that_binds_nothing_never_flags_blank_profiles() {
        let (_directory, state) = open_state();
        let source = serde_json::json!({
            "profileName": "Nothing",
            "knobsList": {"MHKBFAKE0003": {"rotateR": {"btnFunc": "timer", "left": {}, "right": {}}}}
        });
        let imported = state
            .import_mhz(&mhz::tests::mhz(&source), 1)
            .unwrap()
            .profiles
            .remove(0)
            .stored;
        assert_eq!(imported.profile.binding_count(), 0);
        assert!(flagged(&state, &imported.id));
        let blank = Profile {
            schema_version: 1,
            name: "New profile".into(),
            bindings: Vec::new(),
            keypad: None,
            dial_functions: None,
            dial_display: None,
            screen_brightness: None,
            variables: Vec::new(),
        };
        let saved = save(&state, None, &blank, None).unwrap();
        assert!(!flagged(&state, &saved.id));
        assert_eq!(state.execution_block(None, None, &saved.profile), None);
        // Edits of the import itself stay tracked by id and source.
        assert_eq!(
            state.execution_block(None, Some(&imported.id), &saved.profile),
            refused()
        );
    }

    #[test]
    fn r7_deleting_drops_the_cached_summary() {
        let (_directory, state, imported) = imported_state();
        state.list().unwrap();
        assert!(
            state
                .with_store(|store| Ok(store.cached_ids()))
                .unwrap()
                .contains(&imported.id)
        );
        state.delete_profile(&imported.id, None).unwrap();
        assert!(
            !state
                .with_store(|store| Ok(store.cached_ids()))
                .unwrap()
                .contains(&imported.id)
        );
    }

    #[test]
    fn r7_a_delete_that_cannot_be_remembered_is_refused() {
        let (directory, state, imported) = imported_state();
        std::fs::write(directory.path().join("app/imported-profiles.json"), b"{").unwrap();
        std::fs::remove_file(
            directory
                .path()
                .join("app/profiles")
                .join(import_flags::SENTINEL),
        )
        .unwrap();
        let error = state.delete_profile(&imported.id, None).unwrap_err();
        assert!(error.contains("not deleted"), "{error}");
        assert!(state.with_store(|store| store.load(&imported.id)).is_ok());
    }

    #[test]
    fn r7_an_unreadable_marker_explains_how_to_recover_by_hand() {
        let (directory, state, _imported) = imported_state();
        std::fs::write(directory.path().join("app/imported-profiles.json"), b"{").unwrap();
        std::fs::write(
            directory
                .path()
                .join("app/profiles")
                .join(import_flags::SENTINEL),
            vec![b'x'; 2 * 1024 * 1024],
        )
        .unwrap();
        let error = state.mark_all_for_review().unwrap_err();
        assert!(error.contains("empty file"), "{error}");
    }
}
