//! MasterHUB input bindings and action dispatch independent of device access.
//!
//! Profiles and input sessions are pure and can be exercised with recorded or
//! synthetic reports. Device selection, transport lifecycle, and deciding when
//! to execute actions belong to the calling service.

#![deny(missing_docs)]

mod binding;
mod dial;
mod input;
mod key_artwork;
mod keypad;

mod profile;
mod timer;
mod variables;

pub mod discord;
pub mod display_sync;
pub mod host;
pub mod macos;
pub mod obs;
pub mod plugin;
pub mod streamlabs;
pub mod twitch;

pub use binding::{
    ActionDispatcher, BindingEngine, DeviceContext, DryRunDispatcher, ServiceState, TimerAlerter,
};
pub use dial::{
    DialAnimation, DialAnimationFrame, DialBinding, DialDisplay, DialDisplayContent, DialFit,
    DialFunction, DialFunctionNavigation, DialSource,
};
pub use input::{InputEvent, InputSession, InputUpdate, InputValue};
pub use key_artwork::{KeyArtwork, KeyArtworkDesign, KeyArtworkFrame, KeyArtworkTextAlign};
pub use keypad::{
    KeyFace, KeypadBinding, KeypadLayout, KeypadNavigation, KeypadPage, KeypadResolution,
    KeypadTile, ProfileResolution, ProfileSession,
};
pub use macos::{MacOsDispatcher, key_for_virtual_code, kill_running_programs, virtual_key_code};
pub use plugin::{PluginBridge, PluginInput, PluginKey, PluginUse, PluginUseKind, PluginValue};
pub use profile::{
    Action, Binding, Condition, Gesture, MacroStep, MediaCommand, Modifier, ObsConfirm, ObsMediaOp,
    ObsMuteOp, ObsOutputOp, ObsRecordOp, ObsReplayBufferOp, ObsSwitchOp, Profile, ProfileDirection,
    ScreenBrightness, ServiceModule, StreamlabsAudioOp, StreamlabsVisibilityOp, SystemCommand,
    TerminalApp, TimerSound, TwitchModeOp, Variable, VariableKind, VariableValue,
    is_invisible_text_character, validate_variable_name, variable_references,
};
pub use timer::{
    Confirmation, RunningTimer, TimerAlert, TimerKey, TimerTable, TimerToggle, format_duration,
};
pub use variables::SharedVariables;
