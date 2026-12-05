//! The control channel of a running `masterhub-service`.
//!
//! A supervising process that holds the service's stdin open (`--exit-on-stdin-eof`) may also send it JSON lines
//! there, as `--control` allows. Each line is one request with an `id`; the service answers with one
//! `control_result` record on its stdout, in the same JSONL stream as its other records. The service owns the
//! module's HID interface for the whole run, so this is how anything else gets to the module while a run holds it.
//!
//! Requests:
//!
//! - `{"id":3,"type":"mode","execute":true}` switches the run between executing its actions (Live) and only
//!   logging them (Test), from the next action on. Nothing restarts: a countdown already running keeps running, and
//!   its alert follows the mode it expires in. Refused where actions cannot execute (not macOS).
//!
//! - `{"id":4,"type":"profile","profile":{...}}` replaces the run's bindings with a new profile, from the next input
//!   report on, with the same checks as a start. Refused when the run draws on the module (display sync), which takes a
//!   new profile by restarting; the dial's current function and a keypad's folder start again at the first.
//!
//! - `{"id":5,"type":"key_image","key":4,"jpeg":"<base64>"}` draws one 72×72 baseline JPEG on one key of an M4315
//!   keypad, through the handle the run holds. Accepted only by a run that has the module in software mode and draws
//!   nothing itself (no display sync), such as the one a demo starts; any other run refuses it, so a profile's own
//!   key artwork is never overwritten. The image is checked as the SDK checks every key image before anything is written.
//! - `{"id":16,"type":"dial_image","jpeg":"<base64>"}` draws one 240×240 baseline JPEG (at most 40 KiB) on the M131E
//!   dial's screen, on the same terms: only a run that holds the dial in software mode and draws nothing itself, such
//!   as a demo's.
//!
//! Lighting, only for modules with per-LED lighting (the knobs and the faders):
//!
//! - `{"id":1,"type":"led_look","led":null,"colour":[255,0,0],"mode":1,"brightness":100}` writes one look to one
//!   LED (`led` a number) or to every LED (`null`), as the official app does.
//! - `{"id":2,"type":"led_state"}` reads what the module reports about its LEDs.
//!
//! The dial's lighting, only for a run that holds an M131E dial in software mode:
//!
//! - `{"id":6,"type":"dial_look","backlight":60}` sets the dial's backlight (0 to 100) through the run's handle. The
//!   run already holds the dial in software mode, so nothing else is sent. There is no colour: the dial's solid
//!   colour is a fill of the whole screen, which would wipe the picture the run draws.
//!
//! Variables, for a run whose profile declares them:
//!
//! - `{"id":7,"type":"set_variable","name":"agent_state","value":"waiting"}` sets one declared variable. The value is
//!   written as in a profile (`true`, `3`, `"text"`) and must match the variable's kind; numbers are clamped.
//! - `{"id":8,"type":"get_variables"}` answers `variables` (`[{"name":..,"value":..}]`, in declaration order) and
//!   `version`, a counter that grows with every change.
//!
//! Plugins, for a run started with `--plugin-host`:
//!
//! - `{"id":9,"type":"plugin_result","request":12,"ok":false,"error":"the light is offline"}` answers the
//!   `plugin_invoke` or `plugin_check` record the run wrote with `"request":12`; the press waiting for it fails with
//!   `error` unless `ok`. A check's answer carries `"value":true` or `false`; without a boolean `value` the check
//!   fails, and an invoke ignores it. A request nobody waits for any more (it timed out) is refused.
//!
//! Plugin key images, for a run started with `--plugin-host` that draws an M4315 keypad's pages or the M131E dial
//! screen (display sync):
//!
//! - `{"id":10,"type":"plugin_image","page":"root","slot":3,"jpeg":"<base64>"}` keeps one 72×72 baseline JPEG (at most
//!   32 KiB) as the picture of the key in `slot` of `page`, for the rest of the run, and redraws it if its page is on
//!   screen. Refused for a key whose first binding that applies to this unit's serial does not run a plugin
//!   action directly, for a bad picture, and once the run is ending.
//! - `{"id":11,"type":"plugin_image_clear","page":"root","slot":3}` forgets one key's picture, `"plugin":"com.x.y"`
//!   every picture of one plugin, and neither every picture. The keys show their own face again.
//! - On the dial, `page` names the dial function (`"function:2"`, or `"dial"` for a profile without dial functions),
//!   `slot` is 0, and the picture is a 240×240 baseline JPEG of at most 40 KiB, shown instead of the dial's own face
//!   while that function is current.
//! - `{"id":14,"type":"obs_disable"}` and `{"id":15,"type":"streamlabs_disable"}` stop a run started with OBS or Streamlabs from contacting it again (the app turned it off); later `obs_*` or `streamlabs_*` actions and OBS conditions fail without connecting.
//! - `{"id":13,"type":"twitch_disable"}` stops a run started with Twitch from sending anything more to Twitch (the app turned Twitch off or signed out); later `twitch_*` actions fail without any request.
//! - `{"id":12,"type":"twitch_token","access_token":"<token>"}` replaces the access token of a run started with
//!   `--twitch-token-stdin`, after the supervisor (the only one that refreshes) renewed it. The token is never echoed.
//!
//! A line that is not a valid request is answered with `ok: false` and no `id`. End of stdin still ends the run.

use cooltek_sdk_masterhub::{
    ReportTransport,
    lighting::{LedLook, LedModule, read_led_state, write_led_lighting},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::{self, Write},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

/// Replaces the run's profile: checks it as a start does, then hands it to the input loop.
pub type ProfileSwap = Box<dyn Fn(&Value) -> Result<(), String> + Send>;

/// What the supervisor may change about a run besides lighting.
#[derive(Default)]
pub struct Hooks {
    /// The mode switch, when the run has one.
    pub mode: Option<RunMode>,
    /// The profile swap, when the run takes one.
    pub profile: Option<ProfileSwap>,
    /// Whether the run accepts `key_image`: an M4315 in software mode that draws nothing of its own.
    pub key_images: bool,
    /// Whether the run accepts `dial_image`: an M131E in software mode that draws nothing of its own.
    pub dial_images: bool,
    /// Whether the run accepts `dial_look`: an M131E held in software mode.
    pub dial_lighting: bool,
    /// The run's variables, read and set by `get_variables` and `set_variable`.
    pub variables: Option<cooltek_sdk_service::SharedVariables>,
    /// The run's plugin bridge, which `plugin_result` answers.
    pub plugins: Option<cooltek_sdk_service::PluginBridge>,
    /// The keys plugins draw, for `plugin_image` and `plugin_image_clear`: a keypad run that draws its pages, or a dial
    /// run that draws its screen.
    pub plugin_images: Option<crate::plugin_image::PluginKeys>,
    /// The run's OBS client, which `obs_disable` stops.
    pub obs: Option<cooltek_sdk_service::obs::ObsClient>,
    /// The run's Streamlabs client, which `streamlabs_disable` stops.
    pub streamlabs: Option<cooltek_sdk_service::streamlabs::StreamlabsClient>,
    /// The run's Twitch client, whose access token `twitch_token` replaces.
    pub twitch: Option<cooltek_sdk_service::twitch::TwitchClient>,
    /// The key report length, read from the module's descriptor with the first key image only.
    #[doc(hidden)]
    pub key_report_length: OnceLock<usize>,
}

/// The run's execute flag, which the dispatcher reads for every action, and whether this platform can execute.
#[derive(Clone)]
pub struct RunMode {
    /// True while the run executes its actions.
    pub execute: Arc<AtomicBool>,
    /// False where actions cannot execute at all; a switch to Live is then refused.
    pub can_execute: bool,
}

#[derive(Deserialize)]
struct Envelope {
    id: u64,
    #[serde(flatten)]
    request: Request,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Request {
    LedLook {
        led: Option<u8>,
        colour: [u8; 3],
        mode: u8,
        brightness: u8,
    },
    LedState,
    Mode {
        execute: bool,
    },
    Profile {
        profile: Value,
    },
    KeyImage {
        key: u8,
        jpeg: String,
    },
    DialLook {
        backlight: u8,
    },
    DialImage {
        jpeg: String,
    },
    SetVariable {
        name: String,
        // Read as a plain value first, so a value of no variable kind is answered with the request's id.
        value: Value,
    },
    GetVariables,
    PluginImage {
        page: String,
        slot: u8,
        jpeg: String,
    },
    PluginImageClear {
        #[serde(default)]
        page: Option<String>,
        #[serde(default)]
        slot: Option<u8>,
        #[serde(default)]
        plugin: Option<String>,
    },
    TwitchToken {
        access_token: String,
    },
    TwitchDisable,
    ObsDisable,
    StreamlabsDisable,
    PluginResult {
        request: u64,
        ok: bool,
        #[serde(default)]
        error: Option<String>,
        // Read as a plain value, so a value that is not a boolean fails the check that waits for it instead of
        // leaving the line unread.
        #[serde(default)]
        value: Option<Value>,
    },
}

/// Why a run refuses plugin images: it does not draw an M4315 keypad's pages, or hosts no plugins.
const NO_PLUGIN_IMAGES: &str = "this run does not draw its keys for plugins (it needs display sync of an M4315 keypad page profile, or of the M131E dial, and a plugin host)";

/// The largest key image accepted, well under the 64 KiB a control line may carry once encoded.
const MAX_KEY_IMAGE: usize = 40 * 1024;

/// The largest dial image accepted, as for a plugin's dial picture.
const MAX_DIAL_IMAGE: usize = 40 * 1024;

fn draw_dial<T: ReportTransport + ?Sized>(
    transport: &T,
    length: &OnceLock<usize>,
    jpeg: &str,
) -> Result<u128, String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let jpeg = STANDARD
        .decode(jpeg)
        .map_err(|_| "the dial image is not valid base64".to_string())?;
    if jpeg.len() > MAX_DIAL_IMAGE {
        return Err("the dial image is too large".into());
    }
    let length = match length.get() {
        Some(length) => *length,
        None => {
            let read = cooltek_sdk_masterhub::output_report_length(transport, 0x02)
                .map_err(|error| error.to_string())?;
            *length.get_or_init(|| read)
        }
    };
    let started = std::time::Instant::now();
    cooltek_sdk_masterhub::dial::display_jpeg(transport, &jpeg, length)
        .map_err(|error| error.to_string())?;
    Ok(started.elapsed().as_micros())
}

fn draw_key<T: ReportTransport + ?Sized>(
    transport: &T,
    length: &OnceLock<usize>,
    key: u8,
    jpeg: &str,
) -> Result<u128, String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let jpeg = STANDARD
        .decode(jpeg)
        .map_err(|_| "the key image is not valid base64".to_string())?;
    if jpeg.len() > MAX_KEY_IMAGE {
        return Err("the key image is too large".into());
    }
    let length = match length.get() {
        Some(length) => *length,
        None => {
            let read = cooltek_sdk_masterhub::output_report_length(transport, 0x02)
                .map_err(|error| error.to_string())?;
            *length.get_or_init(|| read)
        }
    };
    // Only the device write is timed: what the module needs for one image, without the request or the decode.
    let started = std::time::Instant::now();
    cooltek_sdk_masterhub::keypad::display_jpeg(transport, key, &jpeg, length)
        .map_err(|error| error.to_string())?;
    Ok(started.elapsed().as_micros())
}

// The backlight is checked before anything is written, as the app's own dial write does.
fn set_dial_backlight<T: ReportTransport + ?Sized>(
    transport: &T,
    backlight: u8,
) -> Result<(), String> {
    cooltek_sdk_masterhub::dial::backlight_report(backlight)
        .map_err(|error| format!("the backlight must be between 0 and 100: {error}"))?;
    cooltek_sdk_masterhub::dial::set_backlight(transport, backlight)
        .map_err(|error| format!("could not set the dial backlight: {error}"))
}

/// Answers one control line: the `control_result` record to write.
pub fn answer<T: ReportTransport + ?Sized>(
    transport: &T,
    module: Option<LedModule>,
    hooks: &Hooks,
    line: &str,
) -> Value {
    let Ok(envelope) = serde_json::from_str::<Envelope>(line) else {
        return json!({"type":"control_result","id":null,"ok":false,"error":"the control message was not understood"});
    };
    let id = envelope.id;
    let outcome = match (envelope.request, module) {
        (Request::Profile { profile }, _) => match &hooks.profile {
            Some(swap) => swap(&profile).map(|()| json!({})),
            None => Err("this run cannot change its profile".to_string()),
        },
        (Request::Mode { execute }, _) => match hooks.mode.as_ref() {
            None => Err("this run cannot change its mode".to_string()),
            Some(_) if !execute => Ok(()),
            Some(mode) if mode.can_execute => Ok(()),
            Some(_) => Err("executing actions is supported only on macOS".to_string()),
        }
        .map(|()| {
            if let Some(mode) = hooks.mode.as_ref() {
                mode.execute.store(execute, Ordering::SeqCst);
            }
            json!({"execute": execute})
        }),
        (Request::KeyImage { key, jpeg }, _) => {
            if hooks.key_images {
                draw_key(transport, &hooks.key_report_length, key, &jpeg)
                    .map(|micros| json!({"write_micros": micros}))
            } else {
                Err("this run does not take key images".to_string())
            }
        }
        (Request::DialImage { jpeg }, _) => {
            if hooks.dial_images {
                draw_dial(transport, &hooks.key_report_length, &jpeg)
                    .map(|micros| json!({"write_micros": micros}))
            } else {
                Err("this run does not take dial images".to_string())
            }
        }
        (Request::DialLook { backlight }, _) => {
            if hooks.dial_lighting {
                set_dial_backlight(transport, backlight).map(|()| json!({}))
            } else {
                Err("this run does not take dial lighting".to_string())
            }
        }
        (Request::SetVariable { name, value }, _) => match &hooks.variables {
            Some(variables) => serde_json::from_value::<cooltek_sdk_service::VariableValue>(value)
                .map_err(|_| "a variable value is true or false, a whole number, or text".to_string())
                .and_then(|value| variables.set(&name, value))
                .map(|()| json!({"name": name, "value": variables.get(&name), "version": variables.version()})),
            None => Err("this run has no variables".to_string()),
        },
        (Request::GetVariables, _) => match &hooks.variables {
            Some(variables) => Ok(json!({
                "variables": variables
                    .values()
                    .into_iter()
                    .map(|(name, value)| json!({"name": name, "value": value}))
                    .collect::<Vec<_>>(),
                "version": variables.version(),
            })),
            None => Err("this run has no variables".to_string()),
        },
        (Request::PluginImage { page, slot, jpeg }, _) => match &hooks.plugin_images {
            Some(keys) => keys.set_image(&page, slot, &jpeg).map(|()| json!({})),
            None => Err(NO_PLUGIN_IMAGES.to_string()),
        },
        (Request::PluginImageClear { page, slot, plugin }, _) => match &hooks.plugin_images {
            Some(keys) => keys
                .clear(page.as_deref(), slot, plugin.as_deref())
                .map(|()| json!({})),
            None => Err(NO_PLUGIN_IMAGES.to_string()),
        },
        (
            Request::PluginResult {
                request,
                ok,
                error,
                value,
            },
            _,
        ) => match &hooks.plugins {
            Some(plugins) => {
                let answer = if ok {
                    Ok(value.as_ref().and_then(Value::as_bool))
                } else {
                    Err(error.unwrap_or_else(|| "the plugin reported a failure".into()))
                };
                plugins.complete(request, answer).map(|()| json!({}))
            }
            None => Err("this run has no plugin host".to_string()),
        },
        // The token is never echoed, in the answer or an error.
        (Request::TwitchToken { access_token }, _) => match &hooks.twitch {
            Some(twitch) => cooltek_sdk_service::twitch::TwitchToken::new(access_token)
                .and_then(|token| twitch.set_access_token(token))
                .map(|()| json!({})),
            None => Err("this run has no Twitch sign-in".to_string()),
        },
        (Request::ObsDisable, _) => match &hooks.obs {
            Some(obs) => {
                obs.disable();
                Ok(json!({}))
            }
            None => Err("this run has no OBS connection".to_string()),
        },
        (Request::StreamlabsDisable, _) => match &hooks.streamlabs {
            Some(streamlabs) => {
                streamlabs.disable();
                Ok(json!({}))
            }
            None => Err("this run has no Streamlabs connection".to_string()),
        },
        (Request::TwitchDisable, _) => match &hooks.twitch {
            Some(twitch) => {
                twitch.disable();
                Ok(json!({}))
            }
            None => Err("this run has no Twitch sign-in".to_string()),
        },
        (_, None) => Err("this module has no per-LED lighting".to_string()),
        (
            Request::LedLook {
                led,
                colour,
                mode,
                brightness,
            },
            Some(module),
        ) => write_led_lighting(
            transport,
            module,
            led,
            LedLook {
                colour,
                mode,
                brightness,
            },
        )
        .map(|()| json!({})),
        (Request::LedState, Some(module)) => read_led_state(transport, module)
            .map(|state| json!({"brightness":state.brightness,"modes":state.modes})),
    };
    match outcome {
        Ok(Value::Object(mut result)) => {
            result.insert("type".into(), json!("control_result"));
            result.insert("id".into(), json!(id));
            result.insert("ok".into(), json!(true));
            Value::Object(result)
        }
        Ok(_) => unreachable!("results are objects"),
        Err(error) => json!({"type":"control_result","id":id,"ok":false,"error":error}),
    }
}

/// A writer several threads can hold clones of: each clone buffers its own bytes and passes only complete lines on,
/// one at a time, so records from different threads never interleave inside a line.
pub struct SharedRecords<W> {
    inner: Arc<Mutex<W>>,
    pending: Vec<u8>,
}

impl<W: Write> SharedRecords<W> {
    /// Wraps `writer`; clone the result for each thread that writes.
    pub fn new(writer: W) -> Self {
        Self {
            inner: Arc::new(Mutex::new(writer)),
            pending: Vec::new(),
        }
    }
}

impl<W> Clone for SharedRecords<W> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
            pending: Vec::new(),
        }
    }
}

impl<W: Write> Write for SharedRecords<W> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.pending.extend_from_slice(buffer);
        while let Some(end) = self.pending.iter().position(|&byte| byte == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=end).collect();
            let mut inner = self
                .inner
                .lock()
                .map_err(|_| io::Error::other("the record writer is unavailable"))?;
            inner.write_all(&line)?;
            inner.flush()?;
        }
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The handler for the stdin watchdog: answers each control line on `out`.
pub fn serve<T, W>(
    transport: T,
    module: Option<LedModule>,
    hooks: Hooks,
    mut out: SharedRecords<W>,
) -> impl FnMut(&str) + Send + 'static
where
    T: ReportTransport + Send + 'static,
    W: Write + Send + 'static,
{
    move |line| {
        let record = answer(&transport, module, &hooks, line);
        // A failed write only loses the answer; the run goes on.
        let _ = writeln!(out, "{record}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cooltek_sdk_masterhub::hidapi::HidResult;
    use std::cell::RefCell;

    struct Fake {
        writes: RefCell<Vec<Vec<u8>>>,
        features: RefCell<Vec<Vec<u8>>>,
    }

    impl ReportTransport for Fake {
        fn read_timeout(&self, _: &mut [u8], _: i32) -> HidResult<usize> {
            Ok(0)
        }
        fn get_feature_report(&self, buffer: &mut [u8]) -> HidResult<usize> {
            let id = buffer[0];
            buffer[1] = 3;
            for byte in &mut buffer[2..5] {
                *byte = if id == 0x32 { 100 } else { 9 };
            }
            Ok(32)
        }
        fn send_feature_report(&self, data: &[u8]) -> HidResult<()> {
            self.features.borrow_mut().push(data.to_vec());
            Ok(())
        }
        fn write_output(&self, data: &[u8]) -> HidResult<usize> {
            self.writes.borrow_mut().push(data.to_vec());
            Ok(data.len())
        }
        fn get_report_descriptor(&self, buffer: &mut [u8]) -> HidResult<usize> {
            // Output report 2 with 63 payload bytes, as the knob and fader modules declare.
            const DESCRIPTOR: [u8; 17] = [
                0x05, 0x0c, 0x09, 0x01, 0xa1, 0x01, 0x75, 0x08, 0x96, 0x3f, 0x00, 0x85, 0x02, 0x91,
                0x02, 0xc0, 0x00,
            ];
            buffer[..DESCRIPTOR.len()].copy_from_slice(&DESCRIPTOR);
            Ok(DESCRIPTOR.len())
        }
    }

    fn fake() -> Fake {
        Fake {
            writes: RefCell::new(Vec::new()),
            features: RefCell::new(Vec::new()),
        }
    }

    #[test]
    fn a_twitch_token_replaces_the_runs_token_and_is_never_echoed() {
        use cooltek_sdk_service::twitch::{TwitchClient, TwitchClientId, TwitchToken};
        let client = TwitchClient::new(
            TwitchClientId::new("abcdefghijklmnopqrstuvwxyz0123".into()).unwrap(),
            TwitchToken::new("old0token".into()).unwrap(),
            TwitchToken::new("oldr3fresh".into()).unwrap(),
        );
        let hooks = Hooks {
            twitch: Some(client),
            ..Hooks::default()
        };
        let line = r#"{"id":4,"type":"twitch_token","access_token":"new0s3cret"}"#;
        let result = answer(&fake(), None, &hooks, line);
        assert_eq!(result, json!({"type":"control_result","id":4,"ok":true}));
        let bad = answer(
            &fake(),
            None,
            &hooks,
            r#"{"id":5,"type":"twitch_token","access_token":"has space s3cret"}"#,
        );
        assert_eq!(bad["ok"], false);
        assert!(!bad.to_string().contains("s3cret"), "{bad}");
        let without = answer(&fake(), None, &Hooks::default(), line);
        assert_eq!(without["ok"], false);
        assert!(!without.to_string().contains("s3cret"));
    }

    #[test]
    fn a_twitch_disable_stops_the_runs_client_from_sending() {
        use cooltek_sdk_service::twitch::{TwitchClient, TwitchClientId, TwitchToken};
        let client = TwitchClient::new(
            TwitchClientId::new("abcdefghijklmnopqrstuvwxyz0123".into()).unwrap(),
            TwitchToken::new("old0token".into()).unwrap(),
            TwitchToken::new("oldr3fresh".into()).unwrap(),
        );
        let hooks = Hooks {
            twitch: Some(client.clone()),
            ..Hooks::default()
        };
        assert!(!client.is_disabled());
        let line = r#"{"id":6,"type":"twitch_disable"}"#;
        let result = answer(&fake(), None, &hooks, line);
        assert_eq!(result, json!({"type":"control_result","id":6,"ok":true}));
        assert!(client.is_disabled());
        let without = answer(&fake(), None, &Hooks::default(), line);
        assert_eq!(without["ok"], false);
    }

    #[test]
    fn obs_and_streamlabs_disable_stop_the_runs_clients() {
        use cooltek_sdk_service::{
            obs::{ObsClient, ObsEndpoint},
            streamlabs::{StreamlabsClient, StreamlabsEndpoint, StreamlabsToken},
        };
        let obs = ObsClient::new(ObsEndpoint::parse("127.0.0.1:4455").unwrap(), None);
        let streamlabs = StreamlabsClient::new(
            StreamlabsEndpoint::parse("127.0.0.1:59650").unwrap(),
            StreamlabsToken::new("t0ken".into()).unwrap(),
        );
        let hooks = Hooks {
            obs: Some(obs.clone()),
            streamlabs: Some(streamlabs.clone()),
            ..Hooks::default()
        };
        for (id, kind) in [(7, "obs_disable"), (8, "streamlabs_disable")] {
            let line = format!(r#"{{"id":{id},"type":"{kind}"}}"#);
            let result = answer(&fake(), None, &hooks, &line);
            assert_eq!(result, json!({"type":"control_result","id":id,"ok":true}));
            let without = answer(&fake(), None, &Hooks::default(), &line);
            assert_eq!(without["ok"], false);
        }
        assert!(obs.is_disabled());
        assert!(streamlabs.is_disabled());
    }

    #[test]
    fn a_look_for_one_led_is_written_as_colour_effect_brightness() {
        let device = fake();
        let line =
            r#"{"id":7,"type":"led_look","led":1,"colour":[255,0,0],"mode":9,"brightness":80}"#;
        let result = answer(&device, Some(LedModule::Knob), &Hooks::default(), line);
        assert_eq!(result["type"], "control_result");
        assert_eq!(result["id"], 7);
        assert_eq!(result["ok"], true);
        assert_eq!(device.writes.borrow().len(), 3);
    }

    #[test]
    fn a_dial_look_writes_only_the_backlight_and_only_for_a_dial_run() {
        let line = r#"{"id":8,"type":"dial_look","backlight":60}"#;
        let device = fake();
        let hooks = Hooks {
            dial_lighting: true,
            ..Hooks::default()
        };
        let result = answer(&device, None, &hooks, line);
        assert_eq!(result["ok"], true);
        assert_eq!(result["id"], 8);
        // The backlight alone: software mode is already held, and a colour would wipe the picture.
        assert_eq!(device.features.borrow().len(), 1);
        let other = fake();
        let refused = answer(&other, None, &Hooks::default(), line);
        assert_eq!(refused["ok"], false);
        assert!(other.features.borrow().is_empty());
    }

    #[test]
    fn a_dial_look_with_a_backlight_over_100_writes_nothing() {
        let device = fake();
        let hooks = Hooks {
            dial_lighting: true,
            ..Hooks::default()
        };
        let result = answer(
            &device,
            None,
            &hooks,
            r#"{"id":9,"type":"dial_look","backlight":101}"#,
        );
        assert_eq!(result["ok"], false);
        assert!(device.features.borrow().is_empty());
    }

    #[test]
    fn every_led_is_written_when_none_is_named() {
        let device = fake();
        let line =
            r#"{"id":1,"type":"led_look","led":null,"colour":[0,255,0],"mode":1,"brightness":100}"#;
        assert_eq!(
            answer(&device, Some(LedModule::Knob), &Hooks::default(), line)["ok"],
            true
        );
        assert_eq!(device.writes.borrow().len(), 9);
    }

    #[test]
    fn the_modules_own_report_is_read_back() {
        let result = answer(
            &fake(),
            Some(LedModule::Knob),
            &Hooks::default(),
            r#"{"id":3,"type":"led_state"}"#,
        );
        assert_eq!(result["ok"], true);
        assert_eq!(result["brightness"], json!([100, 100, 100]));
        assert_eq!(result["modes"], json!([9, 9, 9]));
    }

    #[test]
    fn bad_values_and_unlit_modules_are_refused_without_writing() {
        let device = fake();
        let too_bright =
            r#"{"id":4,"type":"led_look","led":0,"colour":[1,2,3],"mode":1,"brightness":101}"#;
        let refused = answer(
            &device,
            Some(LedModule::Knob),
            &Hooks::default(),
            too_bright,
        );
        assert_eq!(refused["ok"], false);
        assert_eq!(refused["id"], 4);
        let no_leds = r#"{"id":5,"type":"led_state"}"#;
        assert_eq!(
            answer(&device, None, &Hooks::default(), no_leds)["ok"],
            false
        );
        let missing =
            r#"{"id":6,"type":"led_look","led":9,"colour":[1,2,3],"mode":1,"brightness":5}"#;
        assert_eq!(
            answer(&device, Some(LedModule::Knob), &Hooks::default(), missing)["ok"],
            false
        );
        assert!(device.writes.borrow().is_empty());
    }

    fn with_mode(execute: &Arc<AtomicBool>, can_execute: bool) -> Hooks {
        Hooks {
            mode: Some(RunMode {
                execute: Arc::clone(execute),
                can_execute,
            }),
            profile: None,
            ..Hooks::default()
        }
    }

    #[test]
    fn the_mode_switches_in_place_and_live_is_refused_where_actions_cannot_run() {
        let execute = Arc::new(AtomicBool::new(false));
        let hooks = with_mode(&execute, true);
        let on = answer(
            &fake(),
            None,
            &hooks,
            r#"{"id":1,"type":"mode","execute":true}"#,
        );
        assert_eq!(
            (on["ok"].as_bool(), on["execute"].as_bool()),
            (Some(true), Some(true))
        );
        assert!(execute.load(Ordering::SeqCst));
        let off = answer(
            &fake(),
            None,
            &hooks,
            r#"{"id":2,"type":"mode","execute":false}"#,
        );
        assert_eq!(off["ok"], true);
        assert!(!execute.load(Ordering::SeqCst));

        let elsewhere = with_mode(&execute, false);
        let refused = answer(
            &fake(),
            None,
            &elsewhere,
            r#"{"id":3,"type":"mode","execute":true}"#,
        );
        assert_eq!(refused["ok"], false);
        assert!(!execute.load(Ordering::SeqCst));
        // Test is always allowed, and a run without a switchable mode says so.
        let test = answer(
            &fake(),
            None,
            &elsewhere,
            r#"{"id":4,"type":"mode","execute":false}"#,
        );
        assert_eq!(test["ok"], true);
        let none = answer(
            &fake(),
            None,
            &Hooks::default(),
            r#"{"id":5,"type":"mode","execute":false}"#,
        );
        assert_eq!(none["ok"], false);
    }

    #[test]
    fn a_profile_is_handed_to_the_swap_and_its_refusal_is_the_answer() {
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let recorder = Arc::clone(&seen);
        let hooks = Hooks {
            mode: None,
            key_images: false,
            profile: Some(Box::new(move |profile: &Value| {
                recorder.lock().unwrap().push(profile.to_string());
                if profile["name"] == "bad" {
                    Err("the profile is not valid".to_string())
                } else {
                    Ok(())
                }
            })),
            ..Hooks::default()
        };
        let good = answer(
            &fake(),
            None,
            &hooks,
            r#"{"id":1,"type":"profile","profile":{"name":"ok"}}"#,
        );
        assert_eq!(good["ok"], true);
        let bad = answer(
            &fake(),
            None,
            &hooks,
            r#"{"id":2,"type":"profile","profile":{"name":"bad"}}"#,
        );
        assert_eq!(
            (bad["ok"].as_bool(), bad["error"].as_str()),
            (Some(false), Some("the profile is not valid"))
        );
        assert_eq!(seen.lock().unwrap().len(), 2);
        let without = answer(
            &fake(),
            None,
            &Hooks::default(),
            r#"{"id":3,"type":"profile","profile":{}}"#,
        );
        assert_eq!(without["ok"], false);
    }

    #[test]
    fn variables_are_set_and_read_only_as_declared() {
        use cooltek_sdk_service::{SharedVariables, Variable, VariableValue};
        let variables = SharedVariables::new();
        variables.declare(&[
            Variable {
                name: "agent_state".into(),
                value: VariableValue::Text("idle".into()),
            },
            Variable {
                name: "busy".into(),
                value: VariableValue::Bool(false),
            },
        ]);
        let hooks = Hooks {
            variables: Some(variables.clone()),
            ..Hooks::default()
        };
        let set = answer(
            &fake(),
            None,
            &hooks,
            r#"{"id":1,"type":"set_variable","name":"agent_state","value":"waiting"}"#,
        );
        assert_eq!(set["ok"], true, "{set}");
        assert_eq!(set["value"], "waiting");
        assert_eq!(
            variables.get("agent_state"),
            Some(VariableValue::Text("waiting".into()))
        );
        let read = answer(&fake(), None, &hooks, r#"{"id":2,"type":"get_variables"}"#);
        assert_eq!(read["ok"], true);
        assert_eq!(
            read["variables"],
            json!([{"name":"agent_state","value":"waiting"},{"name":"busy","value":false}])
        );
        assert_eq!(read["version"], variables.version());
        for (id, line) in [
            (
                3,
                r#"{"id":3,"type":"set_variable","name":"busy","value":"yes"}"#,
            ),
            (
                4,
                r#"{"id":4,"type":"set_variable","name":"nope","value":true}"#,
            ),
            (
                5,
                r#"{"id":5,"type":"set_variable","name":"busy","value":{"a":1}}"#,
            ),
        ] {
            let refused = answer(&fake(), None, &hooks, line);
            assert_eq!(
                (refused["ok"].as_bool(), refused["id"].as_u64()),
                (Some(false), Some(id)),
                "{line}"
            );
        }
        assert_eq!(variables.get("busy"), Some(VariableValue::Bool(false)));
        let without = answer(
            &fake(),
            None,
            &Hooks::default(),
            r#"{"id":6,"type":"get_variables"}"#,
        );
        assert_eq!(without["ok"], false);
    }

    #[test]
    fn a_plugin_result_reaches_the_press_waiting_for_it() {
        let fake = fake();
        let none = Hooks::default();
        let refused = answer(
            &fake,
            None,
            &none,
            r#"{"id":1,"type":"plugin_result","request":1,"ok":true}"#,
        );
        assert_eq!(refused["error"], "this run has no plugin host");

        let (sent_tx, sent_rx) = std::sync::mpsc::channel::<Value>();
        let sent_tx = Mutex::new(sent_tx);
        let bridge = cooltek_sdk_service::PluginBridge::new(Box::new(move |record| {
            sent_tx.lock().unwrap().send(record.clone()).unwrap();
            Ok(())
        }));
        let hooks = Hooks {
            plugins: Some(bridge.clone()),
            ..Default::default()
        };
        let press = std::thread::spawn(move || {
            bridge.invoke(
                "com.x.y",
                "1.0.0",
                "toggle",
                &Default::default(),
                &[],
                None,
                std::time::Duration::from_secs(5),
                None,
            )
        });
        let request = sent_rx.recv().unwrap()["request"].as_u64().unwrap();
        let line = format!(
            r#"{{"id":2,"type":"plugin_result","request":{request},"ok":false,"error":"offline"}}"#
        );
        assert_eq!(answer(&fake, None, &hooks, &line)["ok"], true);
        assert_eq!(press.join().unwrap(), Err("offline".into()));
        let late = answer(&fake, None, &hooks, &line);
        assert_eq!(late["ok"], false);
        assert_eq!(late["id"], 2);
    }

    #[test]
    fn a_plugin_results_value_answers_the_check_waiting_for_it() {
        let fake = fake();
        let (sent_tx, sent_rx) = std::sync::mpsc::channel::<Value>();
        let sent_tx = Mutex::new(sent_tx);
        let bridge = cooltek_sdk_service::PluginBridge::new(Box::new(move |record| {
            sent_tx.lock().unwrap().send(record.clone()).unwrap();
            Ok(())
        }));
        let hooks = Hooks {
            plugins: Some(bridge.clone()),
            ..Default::default()
        };
        for (fields, expected) in [
            (r#""ok":true,"value":true"#, Ok(true)),
            (r#""ok":true,"value":false"#, Ok(false)),
            (
                r#""ok":true"#,
                Err("the plugin answered a check without true or false".to_string()),
            ),
            (
                r#""ok":true,"value":"yes""#,
                Err("the plugin answered a check without true or false".to_string()),
            ),
            (
                r#""ok":false,"value":true,"error":"offline""#,
                Err("offline".to_string()),
            ),
        ] {
            let checking = bridge.clone();
            let press = std::thread::spawn(move || {
                checking.check(
                    "com.x.y",
                    "1.0.0",
                    "is_on",
                    &Default::default(),
                    &[],
                    None,
                    std::time::Duration::from_secs(5),
                    None,
                )
            });
            let record = sent_rx.recv().unwrap();
            assert_eq!(record["type"], "plugin_check");
            let request = record["request"].as_u64().unwrap();
            let line = format!(r#"{{"id":3,"type":"plugin_result","request":{request},{fields}}}"#);
            assert_eq!(answer(&fake, None, &hooks, &line)["ok"], true, "{fields}");
            assert_eq!(press.join().unwrap(), expected, "{fields}");
        }
    }

    #[test]
    fn an_unreadable_line_is_answered_without_an_id() {
        for line in [
            "",
            "not json",
            r#"{"type":"led_state"}"#,
            r#"{"id":1,"type":"nope"}"#,
        ] {
            let result = answer(&fake(), Some(LedModule::Knob), &Hooks::default(), line);
            assert_eq!(result["ok"], false, "{line}");
            assert_eq!(result["id"], Value::Null, "{line}");
        }
    }

    #[test]
    fn records_from_two_writers_never_interleave_inside_a_line() {
        let sink = Arc::new(Mutex::new(Vec::<u8>::new()));
        struct Out(Arc<Mutex<Vec<u8>>>);
        impl Write for Out {
            fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buffer);
                Ok(buffer.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut first = SharedRecords::new(Out(Arc::clone(&sink)));
        let mut second = first.clone();
        // The first writer's record arrives in two pieces with the second's whole record in between.
        first.write_all(b"{\"a\":").unwrap();
        second.write_all(b"{\"b\":2}\n").unwrap();
        first.write_all(b"1}\n").unwrap();
        let text = String::from_utf8(sink.lock().unwrap().clone()).unwrap();
        assert_eq!(text, "{\"b\":2}\n{\"a\":1}\n");
    }

    fn key_jpeg(side: u32) -> String {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 80)
            .encode(
                &vec![200; (side * side * 3) as usize],
                side,
                side,
                image::ExtendedColorType::Rgb8,
            )
            .unwrap();
        STANDARD.encode(bytes)
    }

    #[test]
    fn a_key_image_is_drawn_only_by_a_run_that_takes_them() {
        let device = fake();
        let line = format!(
            r#"{{"id":8,"type":"key_image","key":4,"jpeg":"{}"}}"#,
            key_jpeg(72)
        );
        let refused = answer(&device, None, &Hooks::default(), &line);
        assert_eq!(refused["ok"], false);
        assert_eq!(refused["id"], 8);
        assert!(device.writes.borrow().is_empty());
        let hooks = Hooks {
            key_images: true,
            ..Hooks::default()
        };
        let drawn = answer(&device, None, &hooks, &line);
        assert_eq!(drawn["ok"], true, "{drawn}");
        assert!(drawn["write_micros"].is_u64());
        assert!(!device.writes.borrow().is_empty());
        // The key index sits in the packet header after the report id and command.
        assert!(
            device
                .writes
                .borrow()
                .iter()
                .all(|report| report[0] == 0x02 && report[6] == 4)
        );
    }

    #[test]
    fn a_dial_image_is_drawn_only_by_a_run_that_takes_them() {
        let device = fake();
        let line = format!(
            r#"{{"id":9,"type":"dial_image","jpeg":"{}"}}"#,
            key_jpeg(240)
        );
        let refused = answer(&device, None, &Hooks::default(), &line);
        assert_eq!(refused["ok"], false);
        assert_eq!(refused["id"], 9);
        assert!(device.writes.borrow().is_empty());
        let hooks = Hooks {
            dial_images: true,
            ..Hooks::default()
        };
        let drawn = answer(&device, None, &hooks, &line);
        assert_eq!(drawn["ok"], true, "{drawn}");
        assert!(!device.writes.borrow().is_empty());
        let bad = answer(
            &device,
            None,
            &hooks,
            r#"{"id":10,"type":"dial_image","jpeg":"not base64!"}"#,
        );
        assert_eq!(bad["ok"], false);
    }

    #[test]
    fn a_bad_key_image_is_refused_before_anything_is_written() {
        let device = fake();
        let hooks = Hooks {
            key_images: true,
            ..Hooks::default()
        };
        for line in [
            r#"{"id":1,"type":"key_image","key":0,"jpeg":"not base64!"}"#.to_string(),
            r#"{"id":2,"type":"key_image","key":0,"jpeg":"AAAA"}"#.to_string(),
            format!(
                r#"{{"id":3,"type":"key_image","key":0,"jpeg":"{}"}}"#,
                key_jpeg(64)
            ),
            format!(
                r#"{{"id":4,"type":"key_image","key":15,"jpeg":"{}"}}"#,
                key_jpeg(72)
            ),
        ] {
            assert_eq!(answer(&device, None, &hooks, &line)["ok"], false, "{line}");
        }
        assert!(device.writes.borrow().is_empty());
    }

    #[test]
    fn plugin_images_are_kept_for_a_plugins_keys_and_cleared_on_request() {
        let device = fake();
        let refused = answer(
            &device,
            None,
            &Hooks::default(),
            &format!(
                r#"{{"id":1,"type":"plugin_image","page":"root","slot":3,"jpeg":"{}"}}"#,
                key_jpeg(72)
            ),
        );
        assert_eq!(refused["ok"], false);
        assert_eq!(refused["error"], NO_PLUGIN_IMAGES);
        let cleared = answer(
            &device,
            None,
            &Hooks::default(),
            r#"{"id":2,"type":"plugin_image_clear"}"#,
        );
        assert_eq!(cleared["error"], NO_PLUGIN_IMAGES);

        let mut root = vec![Value::Null; 15];
        root[3] = json!({"type": "action", "label": "Now", "bindings": [{"gesture": "pressed", "action":
            {"type": "plugin", "plugin": "com.x.y", "min_version": "1.0.0", "action": "now", "params": {}}}]});
        root[4] = json!({"type": "action", "label": "Mute", "bindings": [{"gesture": "pressed", "action": {"type": "toggle_mute"}}]});
        let profile = cooltek_sdk_service::Profile::from_json(
            json!({"schema_version": 2, "name": "P", "bindings": [],
                "keypad": {"pages": [{"id": "root", "name": "Keys", "slots": root}]}})
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        let table = crate::plugin_image::PluginImageTable::default();
        let keys = crate::plugin_image::PluginKeys::new(
            &profile,
            cooltek_sdk_service::DeviceContext {
                module: cooltek_sdk_service::ServiceModule::M4315,
                serial_number: None,
            },
            table.clone(),
            cooltek_sdk_service::PluginBridge::new(Box::new(|_| Ok(()))),
            cooltek_sdk_service::SharedVariables::new(),
        )
        .unwrap();
        let hooks = Hooks {
            plugin_images: Some(keys),
            ..Hooks::default()
        };
        let ask = |line: &str| answer(&device, None, &hooks, line);
        let image = |id: u64, page: &str, slot: u8, jpeg: &str| {
            ask(&format!(
                r#"{{"id":{id},"type":"plugin_image","page":"{page}","slot":{slot},"jpeg":"{jpeg}"}}"#
            ))
        };
        let ok = image(3, "root", 3, &key_jpeg(72));
        assert_eq!(ok, json!({"type": "control_result", "id": 3, "ok": true}));
        assert!(table.get("root", 3).is_some());
        for (id, page, slot, jpeg, error) in [
            (
                4,
                "gone",
                3,
                key_jpeg(72),
                "the profile has no keypad page \"gone\"",
            ),
            (
                5,
                "root",
                15,
                key_jpeg(72),
                "slot 15 is not a key: keys are 0 to 14",
            ),
            (
                6,
                "root",
                4,
                key_jpeg(72),
                "key 4 on page \"root\" is not drawn by a plugin",
            ),
            (
                7,
                "root",
                3,
                key_jpeg(64),
                "the plugin image is not a key image",
            ),
            (
                8,
                "root",
                3,
                "not base64!".into(),
                "the plugin image is not valid base64",
            ),
        ] {
            let refused = image(id, page, slot, &jpeg);
            assert_eq!(refused["ok"], false);
            assert_eq!(refused["id"], id);
            assert!(
                refused["error"].as_str().unwrap().starts_with(error),
                "{refused}"
            );
        }
        // Nothing the plugin drew was written past the display: the device saw no report.
        assert!(device.writes.borrow().is_empty());
        for line in [
            r#"{"id":9,"type":"plugin_image_clear","page":"root","slot":3}"#,
            r#"{"id":10,"type":"plugin_image_clear","plugin":"com.x.y"}"#,
            r#"{"id":11,"type":"plugin_image_clear"}"#,
        ] {
            image(3, "root", 3, &key_jpeg(72));
            assert_eq!(ask(line)["ok"], true, "{line}");
            assert!(table.get("root", 3).is_none(), "{line}");
        }
        let half = ask(r#"{"id":12,"type":"plugin_image_clear","page":"root"}"#);
        assert_eq!(half["ok"], false);
        assert_eq!(half["id"], 12);
    }
}
