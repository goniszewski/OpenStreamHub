//! Export of one profile as an official MasterHUB `.mhz` file.
//!
//! This is the reverse of `mapping`: a `Profile` becomes the official JSON
//! payload and is wrapped in a hand-written in-memory ZIP (a local file
//! header, the central directory and the EOCD record; raw deflate through
//! `flate2`, CRC-32 through `crc32fast`, both already dependencies of the
//! importer). The single entry is named `profile<id>_<baseSerial>`, exactly
//! the name the official app writes (`docs/research/masterhub-mhz-format.md`).
//!
//! Decisions the format leaves open, all documented here and in
//! `docs/importing-masterhub-profiles.md`:
//!
//! - **Entry naming.** `profileId` is a stable number derived from the saved
//!   profile's id (the official app writes its own local id; import never
//!   reads it back). `<baseSerial>` is the first connected base's serial;
//!   when no base is connected the constant [`FALLBACK_BASE_SERIAL`] is used,
//!   because a file import remaps module sections by position and never
//!   requires a matching serial.
//! - **Module serials.** Our profiles carry no module serials (the importer
//!   never stores one), so every module section is keyed by a synthetic
//!   serial constant. A profile that selects a serial per binding cannot be
//!   represented — a single-profile file binds a whole module — so the export
//!   refuses it with a per-item report.
//! - **Images.** Key artwork, dial display images and animations are not
//!   exported: the official payload would carry them as JSON `Buffer` byte
//!   arrays and base64 JPEGs that the official app reads back without checks.
//!   Tiles are written with empty image fields, which is a valid `.mhz` (a
//!   profile without images is a valid `.mhz`).
//! - **Appearance and UI state** (colours, fonts, key faces, `dial_display`,
//!   `screen_brightness`, declared variables, `keypadBtnConfig` beyond the
//!   page count) has no official counterpart that the importer reads, so it
//!   is not written; the official file carries bindings and labels only.
//! - **Unmappable actions refuse the export.** Every `Action` variant that
//!   `mapping` can produce maps back, including its func fields; anything
//!   else (OBS, Streamlabs, Discord, plugins, `launch_app`, `run_program`,
//!   `terminal_command`, macros, timers, conditionals, variable actions,
//!   absolute volume, keypad-named keys, serial selectors, …) makes `build`
//!   fail with a per-item report, in the spirit of the import's compatibility
//!   report. Nothing is ever silently dropped: an unbound key is written as an
//!   empty tile, but a bound action that cannot be represented refuses the
//!   whole export, because a silently unbound key would run differently in
//!   the official app.
//! - **Two dial shapes round-trip with a representation change** (kept
//!   because the device behaviour is identical, nothing bound is lost, and
//!   refusing would block a whole export over it): a profile with flat M131E
//!   dial bindings (no `dial_functions`) exports as the official single-dial
//!   shape — an empty `functionList` and the dial node itself holding the
//!   sides — which our importer reads back as one dial function with the
//!   same side actions; and dial functions that are all unbound export as
//!   named empty functions, which our importer reads back as no dial
//!   functions at all (it drops a function list in which no function has
//!   bindings).
//!
//! The result has been validated only by round-tripping it through our own
//! importer (`archive` + `json` + `mapping`), never against the official
//! Windows app. Everything bound round-trips exactly, except the two dial
//! representations above, which round-trip with the documented change.

use super::mapping;
use cooltek_sdk_service::{
    Action, Binding, Gesture, KeypadBinding, KeypadLayout, KeypadPage, KeypadTile, MediaCommand,
    Modifier, Profile, ProfileDirection, ServiceModule, SystemCommand, TwitchModeOp,
};
use flate2::{Compression, write::DeflateEncoder};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::Write;

/// Synthetic module serials used as the section keys of the exported file
/// (our profiles store no module serials; see the module docs).
const KEYPAD_SERIAL: &str = "OSH4315X0001";
const KNOB_SERIAL: &str = "OSH003K00001";
const DIAL_SERIAL: &str = "OSH131E00001";
const ROLLER_SERIAL: &str = "OSH032L00001";
const FADER_SERIAL: &str = "OSH005S00001";
/// The `<baseSerial>` of the entry name when no base is connected.
pub const FALLBACK_BASE_SERIAL: &str = "OSHLOCALBASE1";
/// Most per-item rows listed in a refusal report.
const MAX_REPORT_ITEMS: usize = 100;
/// The fixed DOS timestamp written into the ZIP (1980-01-01 00:00:00), so
/// an export of the same profile is byte-for-byte deterministic.
const DOS_TIME: u16 = 0;
const DOS_DATE: u16 = 0x0021;

const LOCAL: u32 = 0x0403_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const EOCD: u32 = 0x0605_4b50;
const VERSION: u16 = 20;
const DEFLATED: u16 = 8;

/// Writes one in-memory ZIP holding exactly one deflated entry `name`: a
/// local file header, the entry data, one central directory record and the
/// end-of-central-directory record. No data descriptor, no ZIP64, no extra
/// fields, so `archive::read` accepts it as-is.
pub fn zip_entry(name: &str, data: &[u8]) -> Result<Vec<u8>, String> {
    if name.is_empty() || name.len() > u16::MAX as usize || name.contains('\0') {
        return Err("the archive entry name is invalid".into());
    }
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::new(9));
    encoder
        .write_all(data)
        .map_err(|error| format!("could not compress the profile: {error}"))?;
    let compressed = encoder
        .finish()
        .map_err(|error| format!("could not compress the profile: {error}"))?;
    let crc = crc32fast::hash(data);
    let name = name.as_bytes();
    let mut out = Vec::with_capacity(data.len() / 2 + 256);
    // Local file header: sizes and CRC are known up front, so no data
    // descriptor flag is set.
    out.extend_from_slice(&LOCAL.to_le_bytes());
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&DEFLATED.to_le_bytes());
    out.extend_from_slice(&DOS_TIME.to_le_bytes());
    out.extend_from_slice(&DOS_DATE.to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&(name.len() as u16).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(name);
    out.extend_from_slice(&compressed);
    // Central directory record.
    let directory_offset = out.len() as u32;
    out.extend_from_slice(&CENTRAL.to_le_bytes());
    out.extend_from_slice(&VERSION.to_le_bytes()); // made by: host 0 (DOS)
    out.extend_from_slice(&VERSION.to_le_bytes()); // needed to extract
    out.extend_from_slice(&0u16.to_le_bytes()); // flags
    out.extend_from_slice(&DEFLATED.to_le_bytes());
    out.extend_from_slice(&DOS_TIME.to_le_bytes());
    out.extend_from_slice(&DOS_DATE.to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&(name.len() as u16).to_le_bytes());
    // Extra length, comment length, start disk, internal attributes.
    out.extend_from_slice(&[0; 8]);
    out.extend_from_slice(&0u32.to_le_bytes()); // external attributes
    out.extend_from_slice(&0u32.to_le_bytes()); // local header offset
    out.extend_from_slice(name);
    // End of central directory.
    let directory_size = out.len() as u32 - directory_offset;
    out.extend_from_slice(&EOCD.to_le_bytes());
    out.extend_from_slice(&[0; 4]); // disk numbers
    out.extend_from_slice(&1u16.to_le_bytes()); // entries on this disk
    out.extend_from_slice(&1u16.to_le_bytes()); // entries in total
    out.extend_from_slice(&directory_size.to_le_bytes());
    out.extend_from_slice(&directory_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment length
    Ok(out)
}

/// The numeric profile id written into the payload and the entry name: at
/// most nine digits, so the entry name matches the official
/// `profile<digits>_<serial>` pattern.
fn numeric_id(profile_id: u64) -> u64 {
    let id = profile_id % 1_000_000_000;
    if id == 0 { 1 } else { id }
}

/// The base serial reduced to its ASCII letters and digits (1 to 64), the
/// shape `archive::is_profile_name` accepts in an entry name.
fn clean_serial(base_serial: &str) -> Result<String, String> {
    let serial: String = base_serial
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    if serial.is_empty() || serial.len() > 64 {
        return Err("the base serial has no usable characters for the entry name".into());
    }
    Ok(serial)
}

/// The one entry name of a single-profile `.mhz`: `profile<id>_<baseSerial>`.
pub fn entry_name(profile_id: u64, base_serial: &str) -> Result<String, String> {
    Ok(format!(
        "profile{}_{}",
        numeric_id(profile_id),
        clean_serial(base_serial)?
    ))
}

/// Builds the whole `.mhz`: the official JSON payload of `profile`, zipped
/// under `profile<id>_<baseSerial>`. Fails with a per-item report when any
/// bound action (or serial selector) has no official representation.
pub fn build(profile: &Profile, profile_id: u64, base_serial: &str) -> Result<Vec<u8>, String> {
    let payload = payload(profile, profile_id, base_serial)?;
    let json = serde_json::to_vec(&payload)
        .map_err(|error| format!("could not encode the .mhz profile: {error}"))?;
    zip_entry(&entry_name(profile_id, base_serial)?, &json)
}

/// Collects one refusal per unmappable bound thing.
#[derive(Default)]
struct Exporter {
    items: Vec<String>,
}

impl Exporter {
    fn refuse(&mut self, path: &str, reason: impl Into<String>) {
        self.items.push(format!("{path}: {}", reason.into()));
    }

    fn finish(self) -> Result<(), String> {
        if self.items.is_empty() {
            return Ok(());
        }
        let mut out = String::from("This profile cannot be exported as an official .mhz file:");
        for item in self.items.iter().take(MAX_REPORT_ITEMS) {
            out.push_str("\n- ");
            out.push_str(item);
        }
        if self.items.len() > MAX_REPORT_ITEMS {
            out.push_str(&format!(
                "\n- … and {} more",
                self.items.len() - MAX_REPORT_ITEMS
            ));
        }
        Err(out)
    }
}

/// The official key name for one of our stored keys, or None for the keypad
/// keys (the importer never maps those, so they have no official name).
fn official_key(key: &str) -> Option<String> {
    if key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric() {
        return Some(key.to_ascii_uppercase());
    }
    Some(match key {
        "return" => "Enter".to_owned(),
        "tab" => "Tab".to_owned(),
        "space" => "Space".to_owned(),
        "delete" => "Backspace".to_owned(),
        "escape" => "Escape".to_owned(),
        "forward_delete" => "Delete".to_owned(),
        "home" => "Home".to_owned(),
        "end" => "End".to_owned(),
        "page_up" => "PageUp".to_owned(),
        "page_down" => "PageDown".to_owned(),
        "arrow_left" => "Left".to_owned(),
        "arrow_right" => "Right".to_owned(),
        "arrow_up" => "Up".to_owned(),
        "arrow_down" => "Down".to_owned(),
        other => {
            let number: u8 = other.strip_prefix('f')?.parse().ok()?;
            return (1..=20).contains(&number).then(|| format!("F{number}"));
        }
    })
}

fn official_modifier(modifier: Modifier) -> &'static str {
    match modifier {
        Modifier::Command => "Win",
        Modifier::Control => "Control",
        Modifier::Option => "Alt",
        Modifier::Shift => "Shift",
    }
}

/// Where an action is bound: a key tile (or multi-tasking step), or a
/// rotating side (knob, roller, dial function), which the official format
/// restricts to volume steps and shortcuts.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Key,
    Rotate,
}

/// Maps one action to its official `btnFunc` and the fields that carry its
/// parameters. Returns None (and records an item) when the action has no
/// official representation at this place.
fn map_action(
    ex: &mut Exporter,
    action: &Action,
    path: &str,
    place: Place,
    step: bool,
) -> Option<(&'static str, Value)> {
    if place == Place::Rotate
        && !matches!(
            action,
            Action::Volume { .. } | Action::Shortcut { .. } | Action::ToggleMute
        )
    {
        ex.refuse(
            path,
            "a rotating control can only export a volume step or a shortcut",
        );
        return None;
    }
    match action {
        Action::Shortcut { key, modifiers } => {
            let Some(key) = official_key(key) else {
                ex.refuse(
                    path,
                    format!("the shortcut key `{key}` has no official key name"),
                );
                return None;
            };
            let mut keys: Vec<String> = modifiers
                .iter()
                .map(|m| official_modifier(*m).to_owned())
                .collect();
            keys.push(key);
            Some((
                "hot-key",
                json!({"hotKeySettingMode": "hotkey", "hotkey": {"key": keys, "code": []}}),
            ))
        }
        Action::OpenUrl { url } => Some(("web-url", json!({"url": url}))),
        Action::Text { text, press_enter } => {
            Some(("text", json!({"content": text, "afterEnter": press_enter})))
        }
        Action::MultiAction { actions } => {
            if step {
                ex.refuse(path, "a multi-step action cannot contain another one");
                return None;
            }
            let mut list = Vec::new();
            for (index, step_action) in actions.iter().enumerate() {
                let step_path = format!("{path} · step {}", index + 1);
                match map_action(ex, step_action, &step_path, Place::Key, true) {
                    Some((func, fields)) => {
                        if func == "profile" {
                            ex.refuse(&step_path, "a profile switch cannot be a sequence step");
                            return None;
                        }
                        let mut row = json!({"action": func});
                        overlay(&mut row, &fields);
                        list.push(row);
                    }
                    None => return None,
                }
            }
            Some(("multi-tasking", json!({"actionList": list})))
        }
        Action::Profile { direction } => {
            if step {
                ex.refuse(path, "a profile switch cannot be a sequence step");
                return None;
            }
            let option = match direction {
                ProfileDirection::Next => 0,
                ProfileDirection::Previous => 1,
            };
            Some(("profile", json!({"dropdownOption": option})))
        }
        Action::Volume { delta } => {
            // The official format stores only a direction; the importer reads
            // every step back as `mapping::VOLUME_STEP`, so any other
            // magnitude would silently change device behaviour.
            if *delta != mapping::VOLUME_STEP && *delta != -mapping::VOLUME_STEP {
                ex.refuse(
                    path,
                    format!(
                        "the official format stores only a direction and re-imports every step \
                         as {}%; this {}% step cannot be exported",
                        mapping::VOLUME_STEP,
                        delta
                    ),
                );
                return None;
            }
            Some((
                "volume-control",
                json!({
                    "dropdownOption": if *delta > 0 { 0 } else { 1 },
                    "volumeAction": if *delta > 0 { "volume-up" } else { "volume-down" },
                }),
            ))
        }
        Action::ToggleMute => {
            if place == Place::Rotate {
                ex.refuse(
                    path,
                    "mute on a rotating control would toggle on every detent and is not exported",
                );
                return None;
            }
            Some((
                "volume-control",
                json!({"dropdownOption": 2, "volumeAction": "volume-mute"}),
            ))
        }
        Action::Media { command } => {
            let option = match command {
                MediaCommand::PlayPause => 4,
                MediaCommand::Stop => 5,
                MediaCommand::PreviousTrack => 2,
                MediaCommand::NextTrack => 3,
            };
            Some(("media-track-control", json!({"dropdownOption": option})))
        }
        Action::System { command } => match command {
            SystemCommand::Undo => Some(("undo-redo", json!({"dropdownOption": 0}))),
            SystemCommand::Redo => Some(("undo-redo", json!({"dropdownOption": 1}))),
            SystemCommand::Screenshot => Some(("screen-capture", json!({}))),
        },
        Action::TwitchChatMessage { message } => {
            Some(("chat-message", json!({"twitchMessage": message})))
        }
        Action::TwitchClearChat => Some(("clear-chat", json!({}))),
        Action::TwitchEmoteMode { op } => twitch_mode(ex, "emote-chat", op, json!({}), path),
        Action::TwitchFollowersMode {
            op,
            duration_minutes,
        } => twitch_mode(
            ex,
            "followers-chat",
            op,
            json!({"followersChatDuration": duration_minutes}),
            path,
        ),
        Action::TwitchSlowMode {
            op,
            duration_seconds,
        } => twitch_mode(
            ex,
            "slow-chat",
            op,
            json!({"slowChatDuration": duration_seconds}),
            path,
        ),
        Action::TwitchSubscriberMode { op } => twitch_mode(ex, "sub-chat", op, json!({}), path),
        Action::TwitchShieldMode { op } => twitch_mode(ex, "shield-mode", op, json!({}), path),
        Action::TwitchPlayAd { length_seconds } => {
            Some(("play-ad", json!({"adDuration": length_seconds})))
        }
        Action::TwitchSetStreamInfo { title, category } => {
            if category.is_some() {
                ex.refuse(
                    path,
                    "the official action stores the category as an IGDB id, which cannot be exported",
                );
                return None;
            }
            Some(("stream-game-title", json!({"streamGameInfoTitle": title})))
        }
        Action::TwitchCreateStreamMarker { description } => {
            Some(("create-stream-marker", json!({"desc": description})))
        }
        Action::TwitchCreateClip => Some(("create-clip", json!({}))),
        Action::TwitchOpenLastClip => Some(("open-last-clip", json!({}))),
        _ => {
            ex.refuse(
                path,
                format!("`{}` has no official .mhz equivalent", action.type_name()),
            );
            None
        }
    }
}

/// The official chat-mode actions only toggle; our on/off choices have no
/// official equivalent and refuse the export.
fn twitch_mode(
    ex: &mut Exporter,
    func: &'static str,
    op: &TwitchModeOp,
    fields: Value,
    path: &str,
) -> Option<(&'static str, Value)> {
    match op {
        TwitchModeOp::Toggle => Some((func, fields)),
        _ => {
            ex.refuse(
                path,
                format!(
                    "the official `{func}` action only toggles; on/off has no official equivalent"
                ),
            );
            None
        }
    }
}

/// The placeholder fields every official keypad tile carries (see
/// `defaultKeypadObj` in the format analysis), with empty image fields: no
/// artwork is exported.
fn base_tile(id: usize, func: &str, title: &str) -> Value {
    json!({
        "id": id,
        "btnFunc": func,
        "title": title,
        "enableTitle": true,
        "displayType": "color",
        "btnColor": {"r": 0, "g": 0, "b": 0},
        "btnIconColor": {"r": 255, "g": 255, "b": 255},
        "btnTextColor": {"r": 255, "g": 255, "b": 255},
        "btnFontStyle": "",
        "btnFontSizeStep": 0,
        "btnAlignText": "center",
        "fontWeight": "normal",
        "imageType": "",
        "iconPath": "",
        "logo": "",
        "volumeAction": "volume-up",
        "direction": "up",
        "hotkey": {"key": [], "code": []},
        "hotKeySettingMode": "hotkey",
        "hotkeyMacro": {"keys": []},
        "url": "",
        "app": "",
        "appFilePath": "",
        "actionAppMode": "Open",
        "content": "",
        "dropdownOption": 0,
        "actionList": [],
        "folder": [],
        "folderIndex": 0,
        "btnType": "",
        "imageBuffer": {"type": "Buffer", "data": []},
        "bigImageBuffer": {"type": "Buffer", "data": []},
        "originalImageBuffer": {"type": "Buffer", "data": []},
        "imageIcon": "",
        "frames": [],
        "smallFrames": [],
    })
}

/// The placeholder fields of a knob, roller or dial side.
fn base_side() -> Value {
    json!({
        "dropdownOption": 0,
        "hotkey": {"key": [], "code": []},
        "volumeAction": "volume-up",
    })
}

/// Merges the fields a mapped action carries into a tile or side object.
fn overlay(object: &mut Value, fields: &Value) {
    if let (Some(object), Some(fields)) = (object.as_object_mut(), fields.as_object()) {
        for (key, value) in fields {
            object.insert(key.clone(), value.clone());
        }
    }
}

/// Whether a page has any folder tile.
fn has_folder_children(page: &KeypadPage) -> bool {
    page.slots
        .iter()
        .any(|tile| matches!(tile, Some(KeypadTile::Folder { .. })))
}

/// One bound side of a rotation control, as a gesture/serial/action triple.
type SideBinding<'a> = (Gesture, Option<&'a str>, &'a Action);

impl Exporter {
    /// The keypad pages as the official linear page array plus the
    /// `keypadBtnConfig` UI state. The root page becomes page 0; the chain of
    /// folder tiles that themselves have children becomes the next-page
    /// chain (pages 1..n); every other folder tile becomes a one-level
    /// `new-folder` tile, whose child page must be a leaf.
    fn keypad_section(&mut self, layout: &KeypadLayout) -> (Value, Value) {
        let Some(root) = layout.page(KeypadLayout::ROOT_PAGE_ID) else {
            self.refuse("Keypad", "the profile has no root page");
            return (json!({KEYPAD_SERIAL: []}), json!({KEYPAD_SERIAL: {}}));
        };
        // The chain: from each page, the lowest-slot folder child that itself
        // has folder children continues the chain; otherwise the chain ends.
        let mut chain: Vec<&KeypadPage> = vec![root];
        let mut next_link: HashMap<&str, &str> = HashMap::new();
        while chain.len() < KeypadLayout::MAX_PAGES {
            let current = *chain.last().expect("the chain is never empty");
            let children: Vec<(usize, &str)> = current
                .slots
                .iter()
                .enumerate()
                .filter_map(|(slot, tile)| match tile {
                    Some(KeypadTile::Folder { page_id }) => Some((slot, page_id.as_str())),
                    _ => None,
                })
                .collect();
            let Some((_, child_id)) = children
                .iter()
                .filter(|(_, id)| {
                    layout.page(id).is_some_and(|page| {
                        has_folder_children(page) && !chain.iter().any(|p| p.id == *id)
                    })
                })
                .min_by_key(|(slot, _)| *slot)
            else {
                break;
            };
            let Some(child) = layout.page(child_id) else {
                break;
            };
            next_link.insert(current.id.as_str(), child_id);
            chain.push(child);
        }
        let chain_ids: HashSet<&str> = chain.iter().map(|page| page.id.as_str()).collect();

        let mut pages = Vec::with_capacity(chain.len());
        for (index, page) in chain.iter().enumerate() {
            let mut tiles = Vec::with_capacity(KeypadLayout::KEY_COUNT);
            for slot in 0..KeypadLayout::KEY_COUNT {
                if index > 0 && slot == 0 {
                    // Slot 0 of a page below the root is the reserved Back key.
                    tiles.push(base_tile(0, "back-to-master", "Back"));
                    continue;
                }
                let path = format!("Keypad · page {:?} · key {}", page.id, slot + 1);
                match &page.slots[slot] {
                    None => tiles.push(base_tile(slot, "", "")),
                    Some(KeypadTile::Folder { page_id }) => {
                        if next_link.get(page.id.as_str()) == Some(&page_id.as_str()) {
                            let title = layout
                                .page(page_id)
                                .map_or("Next page", |child| child.name.as_str());
                            tiles.push(base_tile(slot, "next-page", title));
                        } else {
                            match layout.page(page_id) {
                                Some(_) if chain_ids.contains(page_id.as_str()) => {
                                    self.refuse(
                                        &path,
                                        "the folder's page is on the next-page chain but not linked from the page before it",
                                    );
                                    tiles.push(base_tile(slot, "", ""));
                                }
                                Some(child) if has_folder_children(child) => {
                                    self.refuse(
                                        &path,
                                        "the folder's page has folders of its own; the official format supports one folder level",
                                    );
                                    tiles.push(base_tile(slot, "", ""));
                                }
                                Some(child) => {
                                    let mut out = base_tile(slot, "new-folder", &child.name);
                                    out["folder"] = json!(self.child_tiles(child));
                                    tiles.push(out);
                                }
                                None => {
                                    self.refuse(
                                        &path,
                                        "the folder points at a page that does not exist",
                                    );
                                    tiles.push(base_tile(slot, "", ""));
                                }
                            }
                        }
                    }
                    Some(KeypadTile::Action {
                        label,
                        bindings,
                        faces: _,
                    }) => {
                        let mut out = base_tile(slot, "", label);
                        self.action_tile(&mut out, bindings, &path);
                        tiles.push(out);
                    }
                }
            }
            pages.push(json!(tiles));
        }
        let config = json!({
            KEYPAD_SERIAL: {
                "currentFolderIndex": 0,
                "currentPage": 0,
                "isNew": false,
                "pageList": [],
                "showContextMenu": false,
                "totalPage": chain.len(),
                "viewMode": "grid",
            }
        });
        (json!({KEYPAD_SERIAL: pages}), config)
    }

    /// Fills one action tile from its bindings (at most one press binding is
    /// representable; anything else refuses the export).
    fn action_tile(&mut self, out: &mut Value, bindings: &[KeypadBinding], path: &str) {
        match bindings {
            [] => {}
            [binding] => {
                if binding.gesture != Gesture::Pressed {
                    self.refuse(
                        path,
                        "only a key press can be exported; the official tile holds one action",
                    );
                } else if binding.serial_number.is_some() {
                    self.refuse(path, "a per-serial binding cannot be exported");
                } else if let Some((func, fields)) =
                    map_action(self, &binding.action, path, Place::Key, false)
                {
                    out["btnFunc"] = json!(func);
                    overlay(out, &fields);
                }
            }
            _ => {
                self.refuse(
                    path,
                    "the official tile holds one action; several bindings cannot be exported",
                );
            }
        }
    }

    /// The 15 tiles of a folder child page (a leaf): slot 0 is the Back key.
    fn child_tiles(&mut self, page: &KeypadPage) -> Vec<Value> {
        let mut tiles = Vec::with_capacity(KeypadLayout::KEY_COUNT);
        for slot in 0..KeypadLayout::KEY_COUNT {
            if slot == 0 {
                tiles.push(base_tile(0, "back-to-master", "Back"));
                continue;
            }
            let path = format!("Keypad · page {:?} · key {}", page.id, slot + 1);
            match &page.slots[slot] {
                None => tiles.push(base_tile(slot, "", "")),
                Some(KeypadTile::Folder { .. }) => {
                    self.refuse(
                        &path,
                        "folders inside folders are not representable in the official format",
                    );
                    tiles.push(base_tile(slot, "", ""));
                }
                Some(KeypadTile::Action {
                    label,
                    bindings,
                    faces: _,
                }) => {
                    let mut out = base_tile(slot, "", label);
                    self.action_tile(&mut out, bindings, &path);
                    tiles.push(out);
                }
            }
        }
        tiles
    }

    /// One rotation control (a knob, a roller, or a dial function) with its
    /// two sides. Both sides must map to the same official func, and a
    /// one-sided volume step cannot be represented (it would import back as
    /// a default step on the other side).
    fn rotation_control(
        &mut self,
        path: &str,
        label: &str,
        control: u8,
        bindings: &[SideBinding<'_>],
        sides: [(&str, Gesture); 2],
    ) -> Option<Value> {
        let mut mapped: HashMap<Gesture, (&'static str, Value)> = HashMap::new();
        for (side_key, gesture) in sides {
            let side_path = format!("{path} · {side_key}");
            let mut matches = bindings.iter().filter(|(g, _, _)| *g == gesture);
            let Some((_, serial, action)) = matches.next() else {
                continue;
            };
            if matches.next().is_some() {
                // `validate` lets an any-serial and a per-serial binding share
                // a selector; picking either one would silently drop the other.
                self.refuse(
                    &side_path,
                    "several bindings match this direction; the official format holds one action, so the export refuses rather than pick one",
                );
                continue;
            }
            if serial.is_some() {
                self.refuse(&side_path, "a per-serial binding cannot be exported");
                continue;
            }
            if let Some((func, fields)) = map_action(self, action, &side_path, Place::Rotate, false)
            {
                mapped.insert(gesture, (func, fields));
            }
        }
        for (gesture, _, _) in bindings {
            if !sides.iter().any(|(_, g)| g == gesture) {
                self.refuse(
                    path,
                    format!("the gesture {gesture:?} cannot be exported here"),
                );
            }
        }
        let funcs: HashSet<&'static str> = mapped.values().map(|(func, _)| *func).collect();
        if funcs.len() > 1 {
            self.refuse(
                path,
                "the two sides use different official actions, which one control cannot hold",
            );
            return None;
        }
        let (func, _) = mapped.values().next()?;
        let func = *func;
        if func == "volume-control" && mapped.len() < 2 {
            self.refuse(
                path,
                "a one-sided volume step cannot be represented; bind both sides or clear the control",
            );
            return None;
        }
        let mut node = json!({
            "id": control,
            "btnFunc": func,
            "btnName": label,
        });
        for (side_key, gesture) in sides {
            let mut side = base_side();
            if let Some((_, fields)) = mapped.get(&gesture) {
                overlay(&mut side, fields);
            }
            node[side_key] = side;
        }
        node["functionIndex"] = json!(0);
        let entry = node.clone();
        node["functionList"] = json!([entry]);
        Some(node)
    }

    fn flat_sides<'a>(
        &self,
        bindings: &'a [Binding],
        module: ServiceModule,
        control: u8,
    ) -> Vec<SideBinding<'a>> {
        bindings
            .iter()
            .filter(|b| b.module == module && b.control == control)
            .map(|b| (b.gesture, b.serial_number.as_deref(), &b.action))
            .collect()
    }

    /// `knobsList`: the three knobs, sides `right` (clockwise) and `left`
    /// (counter-clockwise). Absent when no knob binding exists.
    fn knobs_section(&mut self, bindings: &[Binding]) -> Option<Value> {
        let controls: [(&str, u8, &str); 3] = [
            ("rotateR", 0, "Knob 1"),
            ("rotateG", 1, "Knob 2"),
            ("rotateB", 2, "Knob 3"),
        ];
        let mut any = false;
        let mut section = json!({});
        for (key, control, name) in controls {
            let bound = self.flat_sides(bindings, ServiceModule::M003K, control);
            if bound.is_empty() {
                continue;
            }
            any = true;
            if let Some(node) = self.rotation_control(
                name,
                name,
                control,
                &bound,
                [
                    ("right", Gesture::Clockwise),
                    ("left", Gesture::CounterClockwise),
                ],
            ) {
                section[key] = node;
            }
        }
        any.then_some(json!({KNOB_SERIAL: section}))
    }

    /// `rollerBlock`: the two rollers, sides `up` and `down`. Absent when no
    /// roller binding exists.
    fn rollers_section(&mut self, bindings: &[Binding]) -> Option<Value> {
        let controls: [(&str, u8, &str); 2] =
            [("left", 0, "Left roller"), ("right", 1, "Right roller")];
        let mut any = false;
        let mut section = json!({});
        for (key, control, name) in controls {
            let bound = self.flat_sides(bindings, ServiceModule::M032LE, control);
            if bound.is_empty() {
                continue;
            }
            any = true;
            if let Some(node) = self.rotation_control(
                name,
                name,
                control,
                &bound,
                [("up", Gesture::Up), ("down", Gesture::Down)],
            ) {
                section[key] = node;
            }
        }
        any.then_some(json!({ROLLER_SERIAL: section}))
    }

    /// `dialEncoder`: the dial functions, or the single dial when the
    /// profile has none. Absent when the profile binds no dial. Both the
    /// flat-dial and the all-unbound-functions shapes re-import with a
    /// representation change; see the module docs.
    fn dial_section(&mut self, profile: &Profile) -> Option<Value> {
        let sides = [("right", Gesture::Right), ("left", Gesture::Left)];
        if let Some(functions) = &profile.dial_functions {
            let mut list = Vec::new();
            for (index, function) in functions.iter().enumerate() {
                let path = format!("Dial · function {}", index + 1);
                let bound: Vec<SideBinding<'_>> = function
                    .bindings
                    .iter()
                    .map(|b| (b.gesture, b.serial_number.as_deref(), &b.action))
                    .collect();
                if bound.is_empty() {
                    list.push(json!({"btnFunc": "", "btnName": function.name}));
                    continue;
                }
                if let Some(mut node) =
                    self.rotation_control(&path, &function.name, 0, &bound, sides)
                {
                    if let Some(object) = node.as_object_mut() {
                        object.remove("id");
                        object.remove("functionList");
                        object.remove("functionIndex");
                    }
                    list.push(node);
                }
            }
            if list.is_empty() {
                return None;
            }
            return Some(json!({
                DIAL_SERIAL: {
                    "functionList": list,
                    "functionIndex": 0,
                    "lcdDisplayMode": "Default",
                }
            }));
        }
        // No dial functions: the flat M131E bindings become the dial itself.
        let bound = self.flat_sides(&profile.bindings, ServiceModule::M131E, 0);
        if bound.is_empty() {
            return None;
        }
        let mut node = self
            .rotation_control("Dial", "Dial", 0, &bound, sides)
            .unwrap_or_else(|| json!({"id": 0, "btnFunc": "", "btnName": "Dial"}));
        node["functionList"] = json!([]);
        node["functionIndex"] = json!(0);
        node["lcdDisplayMode"] = json!("Default");
        Some(json!({DIAL_SERIAL: node}))
    }

    /// `sliders5List`: the five faders; only `volume_from_position` maps to
    /// the official fader `volume-control`. Absent when no fader is bound.
    fn faders_section(&mut self, bindings: &[Binding]) -> Option<Value> {
        let mut any = false;
        let mut section = json!({});
        for control in 0..5u8 {
            let name = format!("Fader {}", control + 1);
            let mut node = json!({
                "btnFunc": "",
                "btnName": name,
                "value": 100,
                "slider": {
                    "dropdownOption": 0,
                    "hotkey": {"key": [], "code": []},
                    "volumeAction": "volume-up",
                    "volumeRange": [-96, 0],
                    "streamlabsVolumeRange": [0, 100],
                },
            });
            for (gesture, serial, action) in
                self.flat_sides(bindings, ServiceModule::M005S, control)
            {
                if gesture != Gesture::PositionChanged {
                    self.refuse(
                        &name,
                        format!("the gesture {gesture:?} cannot be exported on a fader"),
                    );
                    continue;
                }
                if serial.is_some() {
                    self.refuse(&name, "a per-serial binding cannot be exported");
                    continue;
                }
                match action {
                    Action::VolumeFromPosition => {
                        any = true;
                        node["btnFunc"] = json!("volume-control");
                    }
                    other => {
                        self.refuse(
                            &name,
                            format!("`{}` has no official fader equivalent", other.type_name()),
                        );
                    }
                }
            }
            section[control.to_string()] = node;
        }
        any.then_some(json!({FADER_SERIAL: section}))
    }
}

/// The official JSON payload of `profile`. Fails with a per-item report when
/// anything bound has no official representation.
fn payload(profile: &Profile, profile_id: u64, base_serial: &str) -> Result<Value, String> {
    profile
        .validate()
        .map_err(|error| format!("the profile is invalid: {error}"))?;
    let Some(layout) = &profile.keypad else {
        return Err(
            "the profile has no keypad pages (schema 1); save it once in this app first".into(),
        );
    };
    let serial = clean_serial(base_serial)?;
    let mut ex = Exporter::default();
    let (keypad, keypad_config) = ex.keypad_section(layout);
    let knobs = ex.knobs_section(&profile.bindings);
    let rollers = ex.rollers_section(&profile.bindings);
    let dial = ex.dial_section(profile);
    let faders = ex.faders_section(&profile.bindings);
    ex.finish()?;
    let mut root = json!({
        "serialNumber": serial,
        "profileId": numeric_id(profile_id),
        "profileName": mapping::clean(&profile.name, 128),
        "keypad": keypad,
        "keypadBtnConfig": keypad_config,
        "colorPickerFavoriteColors": [],
        "touch46s": {},
        "touch50s": {},
        "deviceLightingEffect": {},
        "devices": {},
        "filtered": true,
    });
    if let Some(knobs) = knobs {
        root["knobsList"] = knobs;
    }
    if let Some(rollers) = rollers {
        root["rollerBlock"] = rollers;
    }
    if let Some(dial) = dial {
        root["dialEncoder"] = dial;
    }
    if let Some(faders) = faders {
        root["sliders5List"] = faders;
    }
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::super::{archive, json, tests as fixtures};
    use super::*;
    use cooltek_sdk_service::{DialFunction, MacroStep};

    fn u16_at(bytes: &[u8], at: usize) -> u16 {
        u16::from_le_bytes([bytes[at], bytes[at + 1]])
    }

    fn u32_at(bytes: &[u8], at: usize) -> u32 {
        u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
    }

    #[test]
    fn zip_writer_has_magic_crc_entry_name_and_round_trips_through_the_reader() {
        let data = br#"{"hello":"world"}"#;
        let zip = zip_entry("profile2_MHBSFAKE0001", data).unwrap();
        // Local file header magic, no flags, deflate method, CRC, sizes, name.
        assert_eq!(u32_at(&zip, 0), LOCAL);
        assert_eq!(u16_at(&zip, 6), 0);
        assert_eq!(u16_at(&zip, 8), DEFLATED);
        assert_eq!(u32_at(&zip, 14), crc32fast::hash(data));
        assert_eq!(u32_at(&zip, 22), data.len() as u32);
        let name_len = u16_at(&zip, 26) as usize;
        assert_eq!(&zip[30..30 + name_len], b"profile2_MHBSFAKE0001");
        // One central directory record before the EOCD.
        let eocd = zip.len() - 22;
        assert_eq!(u32_at(&zip, eocd), EOCD);
        let directory_offset = u32_at(&zip, eocd + 16) as usize;
        assert_eq!(u32_at(&zip, directory_offset), CENTRAL);
        assert_eq!(u32_at(&zip, directory_offset + 16), crc32fast::hash(data));
        assert_eq!(u16_at(&zip, eocd + 10), 1);
        // The importer's own reader accepts the archive and the JSON parses.
        let contents = archive::read(&zip).unwrap();
        assert_eq!(contents.profiles.len(), 1);
        assert_eq!(contents.profiles[0].json, data);
        assert_eq!(contents.profiles[0].entry_serial, "MHBSFAKE0001");
        let node = json::parse(&contents.profiles[0].json).unwrap();
        assert_eq!(node.get("hello").str(), Some("world"));
        // The export is deterministic.
        assert_eq!(zip_entry("profile2_MHBSFAKE0001", data).unwrap(), zip);
    }

    #[test]
    fn entry_name_follows_the_official_pattern_and_sanitizes_the_serial() {
        assert_eq!(entry_name(2, "MHBS-01 AA").unwrap(), "profile2_MHBS01AA");
        // At most nine digits, whatever the caller passes.
        assert_eq!(
            entry_name(u64::MAX, "MHBS01").unwrap(),
            "profile709551615_MHBS01"
        );
        let name = entry_name(1_234_567_890_123, "MHBS01").unwrap();
        let id = name
            .strip_prefix("profile")
            .unwrap()
            .split('_')
            .next()
            .unwrap();
        assert!(id.len() <= 9 && id.bytes().all(|b| b.is_ascii_digit()));
        assert!(entry_name(1, "---").is_err());
        assert!(entry_name(1, &"A".repeat(65)).is_err());
    }

    /// A minimal valid schema-5 profile with one keypad root page.
    fn profile_with(name: &str, slots: Vec<Option<KeypadTile>>, bindings: Vec<Binding>) -> Profile {
        let mut page = KeypadPage {
            id: KeypadLayout::ROOT_PAGE_ID.into(),
            name: "Root".into(),
            slots: vec![None; KeypadLayout::KEY_COUNT],
            artwork: Default::default(),
        };
        for (slot, tile) in slots.into_iter().enumerate() {
            if slot < KeypadLayout::KEY_COUNT {
                page.slots[slot] = tile;
            }
        }
        Profile {
            schema_version: Profile::CURRENT_SCHEMA,
            name: name.into(),
            bindings,
            keypad: Some(KeypadLayout { pages: vec![page] }),
            dial_functions: None,
            dial_display: None,
            screen_brightness: None,
            variables: Vec::new(),
        }
    }

    fn key_tile(label: &str, action: Action) -> Option<KeypadTile> {
        Some(KeypadTile::Action {
            label: label.into(),
            bindings: vec![KeypadBinding {
                gesture: Gesture::Pressed,
                serial_number: None,
                action,
            }],
            faces: Vec::new(),
        })
    }

    fn exported(profile: &Profile) -> Value {
        payload(profile, 7, fixtures::BASE_SERIAL).unwrap()
    }

    fn key_tile_of(root: &Value, slot: usize) -> &Value {
        &root["keypad"][KEYPAD_SERIAL][0][slot]
    }

    #[test]
    fn reverse_maps_every_action_family_on_a_key() {
        let cases: Vec<(Action, &str, Value)> = vec![
            (
                Action::Shortcut {
                    key: "g".into(),
                    modifiers: vec![Modifier::Control, Modifier::Shift],
                },
                "hot-key",
                json!({"hotKeySettingMode": "hotkey", "hotkey": {"key": ["Control", "Shift", "G"], "code": []}}),
            ),
            (
                Action::Shortcut {
                    key: "page_up".into(),
                    modifiers: vec![Modifier::Command],
                },
                "hot-key",
                json!({"hotkey": {"key": ["Win", "PageUp"], "code": []}}),
            ),
            (
                Action::OpenUrl {
                    url: "https://example.com/x".into(),
                },
                "web-url",
                json!({"url": "https://example.com/x"}),
            ),
            (
                Action::Text {
                    text: "hi".into(),
                    press_enter: true,
                },
                "text",
                json!({"content": "hi", "afterEnter": true}),
            ),
            (
                Action::Profile {
                    direction: ProfileDirection::Previous,
                },
                "profile",
                json!({"dropdownOption": 1}),
            ),
            (
                Action::Volume { delta: -5 },
                "volume-control",
                json!({"dropdownOption": 1, "volumeAction": "volume-down"}),
            ),
            (
                Action::ToggleMute,
                "volume-control",
                json!({"dropdownOption": 2, "volumeAction": "volume-mute"}),
            ),
            (
                Action::Media {
                    command: MediaCommand::NextTrack,
                },
                "media-track-control",
                json!({"dropdownOption": 3}),
            ),
            (
                Action::System {
                    command: SystemCommand::Redo,
                },
                "undo-redo",
                json!({"dropdownOption": 1}),
            ),
            (
                Action::System {
                    command: SystemCommand::Screenshot,
                },
                "screen-capture",
                json!({}),
            ),
            (
                Action::TwitchChatMessage {
                    message: "hey".into(),
                },
                "chat-message",
                json!({"twitchMessage": "hey"}),
            ),
            (
                Action::TwitchSlowMode {
                    op: TwitchModeOp::Toggle,
                    duration_seconds: 30,
                },
                "slow-chat",
                json!({"slowChatDuration": 30}),
            ),
            (
                Action::MultiAction {
                    actions: vec![
                        Action::Shortcut {
                            key: "x".into(),
                            modifiers: vec![Modifier::Command],
                        },
                        Action::OpenUrl {
                            url: "https://example.com".into(),
                        },
                    ],
                },
                "multi-tasking",
                json!({"actionList": [
                    {"action": "hot-key", "hotKeySettingMode": "hotkey", "hotkey": {"key": ["Win", "X"], "code": []}},
                    {"action": "web-url", "url": "https://example.com"},
                ]}),
            ),
        ];
        for (index, (action, func, fields)) in cases.into_iter().enumerate() {
            let profile = profile_with("Desk", vec![key_tile("K", action)], Vec::new());
            let root = exported(&profile);
            let tile = key_tile_of(&root, 0);
            assert_eq!(tile["btnFunc"].as_str(), Some(func), "case {index}");
            assert_eq!(tile["title"].as_str(), Some("K"), "case {index}");
            for (key, value) in fields.as_object().unwrap() {
                assert_eq!(&tile[key], value, "case {index} field {key}");
            }
        }
    }

    #[test]
    fn unmappable_actions_refuse_the_export_with_a_per_item_report() {
        let macro_step = MacroStep {
            key: "a".into(),
            modifiers: Vec::new(),
            delay_before_ms: 0,
            hold_ms: 10,
        };
        let cases: Vec<(Action, &str)> = vec![
            (
                Action::Timer {
                    seconds: 5,
                    label: None,
                    sound: None,
                },
                "timer",
            ),
            (
                Action::LaunchApp {
                    bundle_id: "com.apple.Safari".into(),
                },
                "launch_app",
            ),
            (
                Action::Macro {
                    steps: vec![macro_step],
                },
                "macro",
            ),
            (Action::ObsScene { scene: "S".into() }, "obs_scene"),
            (
                Action::Shortcut {
                    key: "keypad_1".into(),
                    modifiers: vec![],
                },
                "keypad_1",
            ),
            (
                Action::TwitchEmoteMode {
                    op: TwitchModeOp::On,
                },
                "only toggles",
            ),
            (Action::SetVolume { percent: 50 }, "set_volume"),
        ];
        for (action, needle) in cases {
            let profile = profile_with("Desk", vec![key_tile("K", action)], Vec::new());
            let error = payload(&profile, 7, fixtures::BASE_SERIAL).unwrap_err();
            assert!(error.contains("cannot be exported"), "{error}");
            assert!(error.contains("key 1"), "{error}");
            assert!(error.contains(needle), "{error}");
        }
        // A per-serial binding refuses too.
        let mut profile = profile_with("Desk", Vec::new(), Vec::new());
        profile.bindings.push(Binding {
            module: ServiceModule::M003K,
            control: 0,
            gesture: Gesture::Clockwise,
            serial_number: Some("MHKDFAKE0002".into()),
            action: Action::Volume { delta: 5 },
        });
        let error = payload(&profile, 7, fixtures::BASE_SERIAL).unwrap_err();
        assert!(error.contains("per-serial"), "{error}");
        // Mute on a rotating side refuses.
        let mut profile = profile_with("Desk", Vec::new(), Vec::new());
        profile.bindings.push(Binding {
            module: ServiceModule::M003K,
            control: 0,
            gesture: Gesture::Clockwise,
            serial_number: None,
            action: Action::ToggleMute,
        });
        profile.bindings.push(Binding {
            module: ServiceModule::M003K,
            control: 0,
            gesture: Gesture::CounterClockwise,
            serial_number: None,
            action: Action::Volume { delta: -5 },
        });
        let error = payload(&profile, 7, fixtures::BASE_SERIAL).unwrap_err();
        assert!(error.contains("mute on a rotating control"), "{error}");
    }

    #[test]
    fn a_volume_step_other_than_the_importers_step_refuses_the_export() {
        // Any magnitude other than the importer's fixed step cannot be
        // represented, whatever the place.
        for delta in [3, -3, 10, -10, 100] {
            let profile = profile_with(
                "Desk",
                vec![key_tile("V", Action::Volume { delta })],
                Vec::new(),
            );
            let error = payload(&profile, 7, fixtures::BASE_SERIAL).unwrap_err();
            assert!(error.contains("cannot be exported"), "{error}");
            assert!(error.contains("key 1"), "{error}");
            assert!(error.contains(&format!("this {delta}% step")), "{error}");
            assert!(
                error.contains(&format!("as {}%", mapping::VOLUME_STEP)),
                "{error}"
            );
        }
        for delta in [mapping::VOLUME_STEP, -mapping::VOLUME_STEP] {
            let profile = profile_with(
                "Desk",
                vec![key_tile("V", Action::Volume { delta })],
                Vec::new(),
            );
            let root = exported(&profile);
            assert_eq!(
                key_tile_of(&root, 0)["volumeAction"].as_str(),
                Some(if delta > 0 {
                    "volume-up"
                } else {
                    "volume-down"
                })
            );
        }
    }

    #[test]
    fn several_bindings_on_one_rotation_direction_refuse_the_export() {
        // `validate` lets an any-serial and a per-serial binding share a
        // selector; neither may be silently picked over the other.
        for order in [0, 1] {
            let any_serial = Binding {
                module: ServiceModule::M003K,
                control: 0,
                gesture: Gesture::Clockwise,
                serial_number: None,
                action: Action::Volume { delta: 5 },
            };
            let per_serial = Binding {
                module: ServiceModule::M003K,
                control: 0,
                gesture: Gesture::Clockwise,
                serial_number: Some("MHKDFAKE0099".into()),
                action: Action::Volume { delta: 5 },
            };
            let mut bindings = vec![any_serial, per_serial];
            if order == 1 {
                bindings.reverse();
            }
            bindings.push(Binding {
                module: ServiceModule::M003K,
                control: 0,
                gesture: Gesture::CounterClockwise,
                serial_number: None,
                action: Action::Volume { delta: -5 },
            });
            let profile = profile_with("Desk", Vec::new(), bindings);
            let error = payload(&profile, 7, fixtures::BASE_SERIAL).unwrap_err();
            assert!(error.contains("cannot be exported"), "{error}");
            assert!(error.contains("Knob 1 · right"), "{error}");
            assert!(
                error.contains("several bindings match this direction"),
                "{error}"
            );
        }
    }

    #[test]
    fn knob_roller_dial_and_fader_sections_map_their_sides() {
        let mut profile = profile_with("Desk", Vec::new(), Vec::new());
        profile.bindings = vec![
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
            Binding {
                module: ServiceModule::M032LE,
                control: 1,
                gesture: Gesture::Up,
                serial_number: None,
                action: Action::Shortcut {
                    key: "page_up".into(),
                    modifiers: Vec::new(),
                },
            },
            Binding {
                module: ServiceModule::M032LE,
                control: 1,
                gesture: Gesture::Down,
                serial_number: None,
                action: Action::Shortcut {
                    key: "page_down".into(),
                    modifiers: Vec::new(),
                },
            },
            Binding {
                module: ServiceModule::M005S,
                control: 2,
                gesture: Gesture::PositionChanged,
                serial_number: None,
                action: Action::VolumeFromPosition,
            },
        ];
        profile.dial_functions = Some(vec![DialFunction {
            name: "Vol".into(),
            bindings: vec![
                cooltek_sdk_service::DialBinding {
                    gesture: Gesture::Right,
                    serial_number: None,
                    action: Action::Volume { delta: 5 },
                },
                cooltek_sdk_service::DialBinding {
                    gesture: Gesture::Left,
                    serial_number: None,
                    action: Action::Volume { delta: -5 },
                },
            ],
        }]);
        let root = exported(&profile);
        let knob = &root["knobsList"][KNOB_SERIAL]["rotateR"];
        assert_eq!(knob["btnFunc"].as_str(), Some("volume-control"));
        assert_eq!(knob["right"]["volumeAction"].as_str(), Some("volume-up"));
        assert_eq!(knob["left"]["volumeAction"].as_str(), Some("volume-down"));
        let roller = &root["rollerBlock"][ROLLER_SERIAL]["right"];
        assert_eq!(roller["btnFunc"].as_str(), Some("hot-key"));
        assert_eq!(roller["up"]["hotkey"]["key"][0].as_str(), Some("PageUp"));
        assert_eq!(
            roller["down"]["hotkey"]["key"][0].as_str(),
            Some("PageDown")
        );
        let dial = &root["dialEncoder"][DIAL_SERIAL]["functionList"][0];
        assert_eq!(dial["btnFunc"].as_str(), Some("volume-control"));
        assert_eq!(dial["btnName"].as_str(), Some("Vol"));
        assert_eq!(root["dialEncoder"][DIAL_SERIAL]["functionIndex"], json!(0));
        let fader = &root["sliders5List"][FADER_SERIAL]["2"];
        assert_eq!(fader["btnFunc"].as_str(), Some("volume-control"));
        assert_eq!(
            root["sliders5List"][FADER_SERIAL]["0"]["btnFunc"].as_str(),
            Some("")
        );
        // Top-level shape.
        assert_eq!(root["serialNumber"].as_str(), Some(fixtures::BASE_SERIAL));
        assert_eq!(root["profileId"], json!(7));
        assert_eq!(root["profileName"].as_str(), Some("Desk"));
        assert_eq!(root["filtered"], json!(true));
        assert_eq!(
            root["keypadBtnConfig"][KEYPAD_SERIAL]["totalPage"],
            json!(1)
        );
    }

    #[test]
    fn folder_tiles_become_new_folder_with_a_back_key_on_slot_zero() {
        let mut child = KeypadPage {
            id: "root_key3".into(),
            name: "Tools".into(),
            slots: vec![None; KeypadLayout::KEY_COUNT],
            artwork: Default::default(),
        };
        child.slots[1] = key_tile(
            "P",
            Action::Profile {
                direction: ProfileDirection::Previous,
            },
        );
        let mut root_page = KeypadPage {
            id: KeypadLayout::ROOT_PAGE_ID.into(),
            name: "Root".into(),
            slots: vec![None; KeypadLayout::KEY_COUNT],
            artwork: Default::default(),
        };
        root_page.slots[2] = Some(KeypadTile::Folder {
            page_id: "root_key3".into(),
        });
        let mut profile = profile_with("Desk", Vec::new(), Vec::new());
        profile.keypad = Some(KeypadLayout {
            pages: vec![root_page, child],
        });
        let root = exported(&profile);
        let tile = key_tile_of(&root, 2);
        assert_eq!(tile["btnFunc"].as_str(), Some("new-folder"));
        assert_eq!(tile["title"].as_str(), Some("Tools"));
        let folder = &tile["folder"];
        assert_eq!(folder.as_array().unwrap().len(), 15);
        assert_eq!(folder[0]["btnFunc"].as_str(), Some("back-to-master"));
        assert_eq!(folder[1]["btnFunc"].as_str(), Some("profile"));
        assert_eq!(folder[1]["dropdownOption"], json!(1));
    }

    /// A synthetic official file with only mappable actions, imported,
    /// exported and imported again: the profiles must match structurally.
    #[test]
    fn export_import_round_trip_preserves_the_profile() {
        let fixture = fixtures::mhz(&roundtrip_fixture());
        let first = super::super::convert(&fixture).unwrap();
        assert_eq!(first.len(), 1);
        let bytes = build(&first[0].profile, 2, fixtures::BASE_SERIAL).unwrap();
        // The archive reads back through the importer's own reader.
        let contents = archive::read(&bytes).unwrap();
        assert_eq!(contents.profiles.len(), 1);
        assert_eq!(contents.profiles[0].entry_serial, fixtures::BASE_SERIAL);
        let second = super::super::convert(&bytes).unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(canonical(&first[0].profile), canonical(&second[0].profile));
    }

    /// Page ids are not part of the official format, so the round trip is
    /// compared structurally: pages keyed by name, folder tiles resolved to
    /// the child page's name.
    fn canonical(profile: &Profile) -> Value {
        let layout = profile.keypad.as_ref().unwrap();
        let by_id: HashMap<&str, &KeypadPage> = layout
            .pages
            .iter()
            .map(|page| (page.id.as_str(), page))
            .collect();
        let mut pages = Vec::new();
        for page in &layout.pages {
            let mut slots = Vec::new();
            for tile in &page.slots {
                slots.push(match tile {
                    None => Value::Null,
                    Some(KeypadTile::Folder { page_id }) => json!({
                        "folder": by_id.get(page_id.as_str()).map_or(&page.name, |p| &p.name),
                    }),
                    Some(KeypadTile::Action {
                        label, bindings, ..
                    }) => json!({
                        "label": label,
                        "bindings": bindings,
                    }),
                });
            }
            pages.push(json!({"name": page.name, "slots": slots}));
        }
        pages.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        json!({
            "name": profile.name,
            "bindings": profile.bindings,
            "dial_functions": profile.dial_functions,
            "pages": pages,
        })
    }

    /// Flat dial bindings export as the official single-dial shape (an empty
    /// `functionList`); our importer reads that back as one dial function
    /// with the same side actions. The representation change is documented in
    /// the module docs; nothing bound is lost.
    #[test]
    fn flat_dial_bindings_reimport_as_one_dial_function() {
        let profile = profile_with(
            "Desk",
            vec![key_tile(
                "K",
                Action::Text {
                    text: "hi".into(),
                    press_enter: false,
                },
            )],
            vec![
                Binding {
                    module: ServiceModule::M131E,
                    control: 0,
                    gesture: Gesture::Right,
                    serial_number: None,
                    action: Action::Volume { delta: 5 },
                },
                Binding {
                    module: ServiceModule::M131E,
                    control: 0,
                    gesture: Gesture::Left,
                    serial_number: None,
                    action: Action::Volume { delta: -5 },
                },
            ],
        );
        let bytes = build(&profile, 2, fixtures::BASE_SERIAL).unwrap();
        let second = super::super::convert(&bytes).unwrap();
        assert_eq!(second.len(), 1);
        let round = &second[0].profile;
        // The flat dial bindings became one function with the same sides.
        assert!(round.bindings.is_empty());
        let functions = round.dial_functions.as_ref().unwrap();
        assert_eq!(functions.len(), 1);
        assert_eq!(functions[0].name, "Dial");
        assert_eq!(functions[0].bindings.len(), 2);
        assert_eq!(functions[0].bindings[0].gesture, Gesture::Right);
        assert_eq!(functions[0].bindings[0].action, Action::Volume { delta: 5 });
        assert_eq!(functions[0].bindings[1].gesture, Gesture::Left);
        assert_eq!(
            functions[0].bindings[1].action,
            Action::Volume { delta: -5 }
        );
        // Everything else round-trips exactly.
        assert_eq!(canonical(&profile)["pages"], canonical(round)["pages"]);
        assert_eq!(round.name, "Desk");
    }

    /// Dial functions that are all unbound export as named empty functions;
    /// our importer drops a function list in which no function has
    /// bindings, so they re-import as no dial functions at all. The
    /// representation change is documented in the module docs; nothing bound
    /// exists to lose.
    #[test]
    fn all_unbound_dial_functions_reimport_as_no_dial_functions() {
        let mut profile = profile_with(
            "Desk",
            vec![key_tile(
                "K",
                Action::Text {
                    text: "hi".into(),
                    press_enter: false,
                },
            )],
            Vec::new(),
        );
        profile.dial_functions = Some(vec![
            DialFunction {
                name: "Empty".into(),
                bindings: Vec::new(),
            },
            DialFunction {
                name: "Also empty".into(),
                bindings: Vec::new(),
            },
        ]);
        let bytes = build(&profile, 2, fixtures::BASE_SERIAL).unwrap();
        let second = super::super::convert(&bytes).unwrap();
        assert_eq!(second.len(), 1);
        let round = &second[0].profile;
        assert!(round.dial_functions.is_none());
        assert!(round.bindings.is_empty());
        // Everything else round-trips exactly.
        assert_eq!(canonical(&profile)["pages"], canonical(round)["pages"]);
        assert_eq!(round.name, "Desk");
    }

    fn roundtrip_fixture() -> Value {
        let root = fixtures::page(vec![
            fixtures::tile(
                0,
                "hot-key",
                json!({"title": "Copy", "hotkey": {"key": ["Control", "C"], "code": []}}),
            ),
            fixtures::tile(
                2,
                "web-url",
                json!({"title": "Web", "url": "https://example.com/x"}),
            ),
            fixtures::tile(
                3,
                "text",
                json!({"title": "Hi", "content": "hello", "afterEnter": false}),
            ),
            fixtures::tile(
                4,
                "multi-tasking",
                json!({"title": "Seq", "actionList": [
                    {"action": "hot-key", "hotkey": {"key": ["Win", "X"], "code": []}},
                    {"action": "hot-key", "hotkey": {"key": ["U"], "code": []}},
                ]}),
            ),
            fixtures::tile(5, "profile", json!({"title": "Next", "dropdownOption": 0})),
            fixtures::tile(
                6,
                "volume-control",
                json!({"title": "Vol", "dropdownOption": 1, "volumeAction": "volume-down"}),
            ),
            fixtures::tile(
                7,
                "volume-control",
                json!({"title": "Mute", "dropdownOption": 2, "volumeAction": "volume-mute"}),
            ),
            fixtures::tile(
                8,
                "media-track-control",
                json!({"title": "Next track", "dropdownOption": 3}),
            ),
            fixtures::tile(
                9,
                "undo-redo",
                json!({"title": "Redo", "dropdownOption": 1}),
            ),
            fixtures::tile(10, "screen-capture", json!({"title": "Shot"})),
            fixtures::tile(
                11,
                "chat-message",
                json!({"title": "Chat", "twitchMessage": "hey chat"}),
            ),
            fixtures::tile(
                13,
                "new-folder",
                json!({"title": "Tools", "folder": [
                    {"id": 0, "btnFunc": ""},
                    {"id": 1, "btnFunc": "profile", "dropdownOption": 1},
                ]}),
            ),
            fixtures::tile(14, "next-page", json!({"title": "Page 2"})),
        ]);
        let second = fixtures::page(vec![fixtures::tile(
            1,
            "text",
            json!({"content": "page two"}),
        )]);
        json!({
            "serialNumber": fixtures::BASE_SERIAL,
            "profileId": 2,
            "profileName": "Desk",
            "keypad": { fixtures::KEYPAD_SERIAL: [root, second] },
            "knobsList": { "MHKBFAKE0003": {
                "rotateR": {"id": 0, "btnFunc": "volume-control", "btnName": "Knob 1",
                    "right": {"dropdownOption": 0, "volumeAction": "volume-up", "hotkey": {"key": [], "code": []}},
                    "left": {"dropdownOption": 1, "volumeAction": "volume-down", "hotkey": {"key": [], "code": []}}},
                "rotateG": {"id": 1, "btnFunc": "hot-key", "btnName": "Knob 2",
                    "right": {"hotkey": {"key": ["Control", "G"], "code": []}},
                    "left": {"hotkey": {"key": ["Shift", "G"], "code": []}}},
            }},
            "rollerBlock": { "MHRRFAKE0005": {
                "left": {"btnFunc": "hot-key", "btnName": "Left",
                    "up": {"hotkey": {"key": ["PageUp"], "code": []}},
                    "down": {"hotkey": {"key": ["PageDown"], "code": []}}},
            }},
            "dialEncoder": { "MHDDFAKE0004": {
                "functionList": [
                    {"btnFunc": "volume-control", "btnName": "Vol",
                        "right": {"volumeAction": "volume-up"}, "left": {"volumeAction": "volume-down"}},
                ],
                "functionIndex": 0,
            }},
            "sliders5List": { "MHFDFAKE0006": {
                "0": {"btnFunc": "volume-control"},
                "1": {"btnFunc": ""},
            }},
        })
    }
}
