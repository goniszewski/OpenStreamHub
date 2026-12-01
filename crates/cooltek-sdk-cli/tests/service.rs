use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

use serde_json::{Value, json};

static NEXT_FILE: AtomicU64 = AtomicU64::new(0);

fn run(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_masterhub-service"))
        .args(arguments)
        .output()
        .unwrap()
}

fn example_profile() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/profiles/macos.json")
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn replay(path: &Path) -> Output {
    run(&[
        "replay",
        "--profile",
        example_profile().to_str().unwrap(),
        path.to_str().unwrap(),
    ])
}

fn output_records(output: &Output) -> Vec<Value> {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn planned_actions(records: &[Value]) -> Vec<Value> {
    records
        .iter()
        .filter(|record| record["type"] == "event" && record["status"] == "planned")
        .map(|record| record["action"].clone())
        .collect()
}

struct TempFile(PathBuf);

impl TempFile {
    fn new(text: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "masterhub-service-test-{}-{}.json",
            std::process::id(),
            NEXT_FILE.fetch_add(1, Ordering::Relaxed),
        ));
        fs::write(&path, text).unwrap();
        Self(path)
    }

    fn records(records: &[Value]) -> Self {
        Self::new(
            &records
                .iter()
                .map(|record| serde_json::to_string(record).unwrap() + "\n")
                .collect::<String>(),
        )
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn capture_records(name: &str) -> Vec<Value> {
    fs::read_to_string(fixture(name))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn assert_failure(output: &Output, expected: &str) {
    assert!(!output.status.success(), "unexpected success: {output:?}");
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains(expected),
        "expected {expected:?}, got {error}"
    );
    assert!(!error.contains("panicked"));
}

#[test]
fn validates_example_profile_without_starting_a_service() {
    let output = run(&["validate", example_profile().to_str().unwrap()]);
    assert!(output.status.success(), "{output:?}");
    let records = output_records(&output);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["type"], "profile_valid");
    assert_eq!(records[0]["name"], "macOS controls");
    assert_eq!(records[0]["binding_count"], 9);
}

#[test]
fn nested_keypad_profile_validates_and_replay_keeps_navigation_releases_on_the_origin_page() {
    let profile =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/profiles/keypad-folders.json");
    let validated = run(&["validate", profile.to_str().unwrap()]);
    assert!(validated.status.success(), "{validated:?}");
    let summary = output_records(&validated);
    assert_eq!(summary[0]["schema_version"], 2);
    assert_eq!(summary[0]["binding_count"], 5);

    let original = capture_records("m4315-software-derived-synthetic.jsonl");
    let mut records = vec![original[0].clone()];
    // Root key 2 opens Development; its key 2 opens Git tools. Releasing
    // either folder must not run Git tools' release action at the same slot.
    // Key 3 executes its own release action, then key 1 goes Back twice.
    for (index, control) in [
        Some(1),
        None,
        Some(1),
        None,
        Some(2),
        None,
        Some(0),
        None,
        Some(0),
        None,
    ]
    .into_iter()
    .enumerate()
    {
        let mut raw = vec![1, 0x34, 17, 0, 2, 15];
        let mut states = [0u8; 15];
        if let Some(control) = control {
            states[control] = 1;
        }
        raw.extend_from_slice(&states);
        let hex: String = raw.iter().map(|byte| format!("{byte:02x}")).collect();
        records.push(json!({"type":"report","timestamp_micros":(index + 1) * 1000,"raw_hex":hex}));
    }
    records.push(
        json!({"type":"end","timestamp_micros":10001,"report_count":10,"reason":"max_reports"}),
    );
    let capture = TempFile::records(&records);
    let output = run(&[
        "replay",
        "--profile",
        profile.to_str().unwrap(),
        capture.0.to_str().unwrap(),
    ]);
    assert!(output.status.success(), "{output:?}");
    let rows = output_records(&output);
    assert_eq!(
        planned_actions(&rows),
        vec![json!({"type":"shortcut","key":"t","modifiers":["command"]})]
    );
    let depths: Vec<u64> = rows
        .iter()
        .filter(|row| row["status"] == "navigation")
        .map(|row| row["navigation"]["depth"].as_u64().unwrap())
        .collect();
    assert_eq!(depths, [1, 2, 1, 0]);
    let ending = rows.last().unwrap();
    assert_eq!(ending["event_count"], 10);
    assert_eq!(ending["action_count"], 1);
    assert_eq!(ending["execution"], "dry_run");
}

#[test]
fn replay_runs_timers_on_capture_time_and_cancels_the_rest_at_the_end() {
    let profile = TempFile::new(
        r#"{"schema_version":1,"name":"Timers","bindings":[
            {"module":"m4315","control":0,"gesture":"pressed","action":{"type":"timer","seconds":2,"label":"secret tea","sound":"hero"}},
            {"module":"m4315","control":1,"gesture":"pressed","action":{"type":"timer","seconds":60}}
        ]}"#,
    );
    let original = capture_records("m4315-software-derived-synthetic.jsonl");
    let mut records = vec![original[0].clone()];
    // Key 1 starts (0.1 s), key 2 starts (0.2 s), key 2 cancels (0.3 s),
    // key 2 starts again (0.4 s); key 1's timer expires before the 3 s report.
    for (micros, control) in [
        (100_000, Some(0)),
        (150_000, None),
        (200_000, Some(1)),
        (250_000, None),
        (300_000, Some(1)),
        (350_000, None),
        (400_000, Some(1)),
        (450_000, None),
        (3_000_000, None),
    ] {
        let mut raw = vec![1, 0x34, 17, 0, 2, 15];
        let mut states = [0u8; 15];
        if let Some(control) = control {
            states[control] = 1;
        }
        raw.extend_from_slice(&states);
        let hex: String = raw.iter().map(|byte| format!("{byte:02x}")).collect();
        records.push(json!({"type":"report","timestamp_micros":micros,"raw_hex":hex}));
    }
    records.push(
        json!({"type":"end","timestamp_micros":3_000_001,"report_count":9,"reason":"max_reports"}),
    );
    let capture = TempFile::records(&records);
    let output = run(&[
        "replay",
        "--profile",
        profile.0.to_str().unwrap(),
        capture.0.to_str().unwrap(),
    ]);
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("secret tea"), "labels are never logged");
    let rows = output_records(&output);
    let timers: Vec<_> = rows
        .iter()
        .filter(|row| row["type"].as_str().unwrap().starts_with("timer_"))
        .map(|row| {
            (
                row["type"].as_str().unwrap().to_owned(),
                row["timer"]["control"].as_u64().unwrap(),
                row["reason"].as_str().unwrap_or("").to_owned(),
            )
        })
        .collect();
    let expected: Vec<(String, u64, String)> = [
        ("timer_started", 0, ""),
        ("timer_started", 1, ""),
        ("timer_cancelled", 1, "pressed_again"),
        ("timer_started", 1, ""),
        ("timer_expired", 0, ""),
        ("timer_cancelled", 1, "session_end"),
    ]
    .into_iter()
    .map(|(kind, control, reason)| (kind.to_owned(), control, reason.to_owned()))
    .collect();
    assert_eq!(timers, expected);
    // The expiry is logged before the 3 s report that reached its deadline.
    let expired = rows
        .iter()
        .position(|row| row["type"] == "timer_expired")
        .unwrap();
    assert_eq!(rows[expired + 1]["type"], "report");
    assert_eq!(rows[expired + 1]["timestamp_micros"], 3_000_000);
    assert!(!rows.iter().any(|row| row["type"] == "timer_alert_failed"));
    let ending = rows.last().unwrap();
    assert_eq!(ending["type"], "service_end");
    assert_eq!(ending["execution"], "dry_run");
    assert_eq!(ending["action_count"], 4);
    assert_eq!(ending["incomplete_action_count"], 0);
    assert_eq!(ending["timer_started_count"], 3);
    assert_eq!(ending["timer_cancelled_count"], 2);
    assert_eq!(ending["timer_expired_count"], 1);
}

#[test]
fn all_new_modules_replay_offline_and_log_concrete_actions_under_both_pid_generations() {
    let profile =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/profiles/all-modules.json");
    for (name, aliases, expected_events, expected_actions) in [
        (
            "m4315-software-derived-synthetic.jsonl",
            [0x01fe, 0x9997],
            6,
            vec![
                json!({"type":"toggle_mute"}),
                json!({"type":"shortcut","key":"k","modifiers":["command"]}),
            ],
        ),
        (
            "m005s-software-derived-synthetic.jsonl",
            [0x0200, 0x9991],
            7,
            vec![
                json!({"type":"set_volume","percent":0}),
                json!({"type":"set_volume","percent":60}),
                json!({"type":"set_volume","percent":100}),
            ],
        ),
        (
            "m032le-software-derived-synthetic.jsonl",
            [0x0204, 0x9995],
            5,
            vec![
                json!({"type":"volume","delta":5}),
                json!({"type":"shortcut","key":"v","modifiers":["command"]}),
                json!({"type":"volume","delta":5}),
                json!({"type":"shortcut","key":"v","modifiers":["command"]}),
                json!({"type":"shortcut","key":"c","modifiers":["command"]}),
            ],
        ),
    ] {
        for product_id in aliases {
            let mut source = capture_records(name);
            source[0]["identity"]["product_id"] = json!(product_id);
            source[0]["identity"]["module"] = json!("M131E"); // VID/PID controls routing.
            let capture = TempFile::records(&source);
            let output = run(&[
                "replay",
                "--profile",
                profile.to_str().unwrap(),
                capture.0.to_str().unwrap(),
            ]);
            assert!(
                output.status.success(),
                "{name}, PID {product_id:x}: {output:?}"
            );
            let rows = output_records(&output);
            assert_eq!(planned_actions(&rows), expected_actions);
            assert_eq!(rows.last().unwrap()["event_count"], expected_events);
            assert_eq!(rows.last().unwrap()["action_count"], expected_actions.len());
            assert_eq!(
                rows.iter()
                    .filter(|row| row["status"] == "parse_error")
                    .count(),
                2
            );
            assert_eq!(
                rows.iter().filter(|row| row["status"] == "unknown").count(),
                1
            );
            assert!(!rows.iter().any(|row| row["type"] == "action_executed"));
        }
    }
}

#[test]
fn knob_replay_plans_actions_and_deduplicates_press_snapshots() {
    let output = replay(&fixture("m003k-synthetic.jsonl"));
    assert!(output.status.success(), "{output:?}");
    let records = output_records(&output);
    assert_eq!(records[0]["execution"], "dry_run");
    assert_eq!(
        planned_actions(&records),
        vec![
            json!({"type":"volume", "delta":5}),
            json!({"type":"toggle_mute"}),
            json!({"type":"shortcut", "key":"v", "modifiers":["command"]}),
        ],
    );
    assert_eq!(
        records
            .iter()
            .filter(|record| record["type"] == "report")
            .count(),
        7,
    );
    assert_eq!(
        records
            .iter()
            .filter(|record| record["status"] == "parse_error")
            .count(),
        2,
    );
    assert_eq!(
        records
            .iter()
            .filter(|record| record["status"] == "unknown")
            .count(),
        1,
    );
    let end = records.last().unwrap();
    assert_eq!(end["type"], "service_end");
    assert_eq!(end["action_count"], 3);
    assert_eq!(end["event_count"], 6);
    // Replay shares the live footer shape, including the detailed counters.
    assert_eq!(end["schema_version"], 1);
    assert_eq!(end["reason"], "capture_complete");
    assert_eq!(end["processed_report_count"], end["report_count"]);
    assert_eq!(end["discarded_report_count"], 0);
    assert_eq!(end["decoded_event_count"], 6);
    assert_eq!(end["discarded_event_count"], 0);
    assert_eq!(end["incomplete_action_count"], 0);
    assert!(
        !records
            .iter()
            .any(|record| record["type"] == "action_executed")
    );
}

#[test]
fn dial_replay_repeats_rotations_and_preserves_short_long_gestures_through_bad_reports() {
    let output = replay(&fixture("m131e-software-derived-synthetic.jsonl"));
    assert!(output.status.success(), "{output:?}");
    let records = output_records(&output);
    assert_eq!(records[0]["execution"], "dry_run");
    assert_eq!(
        planned_actions(&records),
        vec![
            json!({"type":"volume", "delta":5}),
            json!({"type":"volume", "delta":5}),
            json!({"type":"volume", "delta":-5}),
            json!({"type":"launch_app", "bundle_id":"com.apple.finder"}),
            json!({"type":"toggle_mute"}),
        ],
    );
    assert_eq!(
        records
            .iter()
            .filter(|record| record["type"] == "report")
            .count(),
        16,
    );
    assert_eq!(
        records
            .iter()
            .filter(|record| record["status"] == "parse_error")
            .count(),
        1,
    );
    assert_eq!(
        records
            .iter()
            .filter(|record| record["status"] == "unknown")
            .count(),
        5,
    );
    let gestures: Vec<_> = records
        .iter()
        .filter(|record| {
            record["type"] == "event"
                && matches!(
                    record["event"]["gesture"].as_str(),
                    Some("short_press" | "long_press")
                )
        })
        .map(|record| {
            (
                record["event"]["gesture"].clone(),
                record["event"]["timestamp_micros"].clone(),
            )
        })
        .collect();
    assert_eq!(
        gestures,
        vec![
            (json!("long_press"), json!(610_000)),
            (json!("short_press"), json!(1_299_999)),
        ],
    );
    let end = records.last().unwrap();
    assert_eq!(end["type"], "service_end");
    assert_eq!(end["report_count"], 16);
    assert_eq!(end["action_count"], 5);
    assert!(
        !records
            .iter()
            .any(|record| record["type"] == "action_executed")
    );
}

#[test]
fn replay_routes_both_module_aliases_from_ids_even_with_misleading_model_labels() {
    for (name, aliases, misleading_label) in [
        ("m003k-synthetic.jsonl", [0x0202, 0x9996], "M131E"),
        (
            "m131e-software-derived-synthetic.jsonl",
            [0x0206, 0x9994],
            "M003K",
        ),
    ] {
        let baseline = planned_actions(&output_records(&replay(&fixture(name))));
        for product_id in aliases {
            let mut records = capture_records(name);
            records[0]["identity"]["product_id"] = json!(product_id);
            records[0]["identity"]["module"] = json!(misleading_label);
            let capture = TempFile::records(&records);
            let output = replay(&capture.0);
            assert!(output.status.success(), "PID {product_id:x}: {output:?}");
            assert_eq!(planned_actions(&output_records(&output)), baseline);
        }
    }
}

#[test]
fn replay_rejects_a_matching_product_id_from_another_vendor() {
    let mut records = capture_records("m003k-synthetic.jsonl");
    records[0]["identity"]["vendor_id"] = json!(0x1234);
    let capture = TempFile::records(&records);
    let output = replay(&capture.0);
    assert_failure(&output, "supports only the five control modules");
    assert!(output.stdout.is_empty());
}

#[test]
fn replay_rejects_truncation_and_never_reports_a_completed_capture() {
    let mut records = capture_records("m003k-synthetic.jsonl");
    records.pop();
    let capture = TempFile::records(&records);
    let output = replay(&capture.0);
    assert_failure(&output, "missing end record");
    let records = output_records(&output);
    assert!(!records.iter().any(|record| record["type"] == "capture_end"));
    assert_eq!(records.last().unwrap()["type"], "service_end");
    assert_eq!(records.last().unwrap()["reason"], "error");
    assert!(
        !records
            .iter()
            .any(|record| record["type"] == "action_executed")
    );
}

#[test]
fn replay_preserves_transport_error_footer_and_exits_unsuccessfully() {
    let mut records = capture_records("m003k-synthetic.jsonl");
    let footer = records.last_mut().unwrap();
    footer["reason"] = json!("transport_error");
    footer["error"] = json!("synthetic disconnect");
    let capture = TempFile::records(&records);
    let output = replay(&capture.0);
    assert_failure(&output, "synthetic disconnect");
    let records = output_records(&output);
    let end = records
        .iter()
        .find(|record| record["type"] == "capture_end")
        .unwrap();
    assert_eq!(end["reason"], "transport_error");
    assert_eq!(end["error"], "synthetic disconnect");
    assert_eq!(records.last().unwrap()["reason"], "error");
}

#[test]
fn replay_rejects_execute_flag() {
    let output = run(&[
        "replay",
        "--profile",
        example_profile().to_str().unwrap(),
        fixture("m003k-synthetic.jsonl").to_str().unwrap(),
        "--execute",
    ]);
    assert_failure(&output, "unexpected argument '--execute'");
    assert!(output.stdout.is_empty());
}

#[test]
fn replay_reports_obs_scene_as_unavailable_without_an_endpoint() {
    let profile =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/profiles/obs-scenes.json");
    let output = run(&[
        "replay",
        "--profile",
        profile.to_str().unwrap(),
        fixture("m003k-synthetic.jsonl").to_str().unwrap(),
    ]);
    assert!(output.status.success(), "{output:?}");
    let records = output_records(&output);
    assert_eq!(
        planned_actions(&records),
        vec![
            json!({"type":"volume", "delta":5}),
            json!({"type":"obs_scene", "scene_chars":13}),
            json!({"type":"multi_action", "actions":[{"type":"obs_scene","scene_chars":13},{"type":"toggle_mute"}]}),
        ],
    );
    let unavailable: Vec<_> = records
        .iter()
        .filter(|record| record["type"] == "action_unavailable")
        .collect();
    assert_eq!(unavailable.len(), 2);
    for record in unavailable {
        assert!(
            record["reason"]
                .as_str()
                .unwrap()
                .starts_with("OBS is not configured for this run"),
            "{record}"
        );
    }
    assert!(
        !records
            .iter()
            .any(|record| record["type"] == "action_failed")
    );
    let end = records.last().unwrap();
    assert_eq!(end["action_count"], 1);
    assert_eq!(end["unavailable_action_count"], 2);
    assert_eq!(end["failed_action_count"], 0);
    assert_eq!(end["incomplete_action_count"], 0);
    // Scene names are never written, not even in the event's binding.
    let stdout = String::from_utf8_lossy(&output.stdout);
    for scene in ["Starting soon", "Be right back"] {
        assert!(!stdout.contains(scene), "{scene} was logged: {stdout}");
    }
}

#[test]
fn replay_reports_obs_outputs_as_unavailable_without_an_endpoint() {
    let profile =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/profiles/obs-outputs.json");
    let output = run(&[
        "replay",
        "--profile",
        profile.to_str().unwrap(),
        fixture("m003k-synthetic.jsonl").to_str().unwrap(),
    ]);
    assert!(output.status.success(), "{output:?}");
    let records = output_records(&output);
    let planned = planned_actions(&records);
    for expected in [
        json!({"type":"obs_virtual_camera","op":"toggle"}),
        json!({"type":"multi_action","actions":[{"type":"obs_replay_buffer","op":"start"},{"type":"obs_virtual_camera","op":"start"}]}),
    ] {
        assert!(planned.contains(&expected), "{expected} not in {planned:?}");
    }
    // The capture presses controls 0 and 2 only.
    let end = records.last().unwrap();
    assert_eq!(end["unavailable_action_count"], 2);
    assert_eq!(end["failed_action_count"], 0);
    assert!(
        !records
            .iter()
            .any(|record| record["type"] == "action_failed")
    );
}

#[test]
fn replay_reports_streamlabs_actions_as_unavailable_and_logs_only_name_lengths() {
    let profile = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/profiles/streamlabs-basics.json");
    let output = run(&[
        "replay",
        "--profile",
        profile.to_str().unwrap(),
        fixture("m003k-synthetic.jsonl").to_str().unwrap(),
    ]);
    assert!(output.status.success(), "{output:?}");
    let records = output_records(&output);
    let planned = planned_actions(&records);
    for expected in [
        json!({"type":"streamlabs_record"}),
        json!({"type":"streamlabs_audio","source_chars":7,"op":{"adjust":5}}),
        json!({"type":"multi_action","actions":[
            {"type":"streamlabs_scene","scene_chars":4,"collection_chars":7},
            {"type":"streamlabs_source_visibility","scene_chars":4,"source_chars":6,"op":"show"},
        ]}),
    ] {
        assert!(planned.contains(&expected), "{expected} not in {planned:?}");
    }
    // The capture turns control 0 and presses controls 0 and 2.
    let end = records.last().unwrap();
    assert_eq!(end["unavailable_action_count"], 3);
    assert_eq!(end["failed_action_count"], 0);
    let stdout = String::from_utf8_lossy(&output.stdout);
    for name in ["Mic/Aux", "Podcast", "Camera"] {
        assert!(!stdout.contains(name), "{name} was logged: {stdout}");
    }
}

#[test]
fn replay_reports_twitch_messages_as_unavailable_and_logs_only_their_length() {
    let profile =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/profiles/twitch-chat.json");
    let output = run(&[
        "replay",
        "--profile",
        profile.to_str().unwrap(),
        fixture("m003k-synthetic.jsonl").to_str().unwrap(),
    ]);
    assert!(output.status.success(), "{output:?}");
    let records = output_records(&output);
    let planned = planned_actions(&records);
    for expected in [
        json!({"type":"twitch_chat_message","message_chars":14}),
        json!({"type":"multi_action","actions":[
            {"type":"obs_scene","scene_chars":13},
            {"type":"twitch_chat_message","message_chars":24},
        ]}),
    ] {
        assert!(planned.contains(&expected), "{expected} not in {planned:?}");
    }
    let end = records.last().unwrap();
    assert_eq!(end["unavailable_action_count"], 2);
    assert_eq!(end["failed_action_count"], 0);
    let stdout = String::from_utf8_lossy(&output.stdout);
    for text in ["Be right back", "five minutes"] {
        assert!(!stdout.contains(text), "{text} was logged: {stdout}");
    }
}

#[test]
fn replay_plans_media_actions_without_executing_them() {
    let profile = TempFile::new(
        &json!({
            "schema_version": 1,
            "name": "Media",
            "bindings": [
                {"module":"m003k","control":0,"gesture":"clockwise","action":{"type":"volume","delta":5}},
                {"module":"m003k","control":0,"gesture":"pressed","action":{"type":"media","command":"play_pause"}},
                {"module":"m003k","control":2,"gesture":"pressed","action":{"type":"multi_action","actions":[{"type":"media","command":"next_track"},{"type":"media","command":"stop"}]}}
            ]
        })
        .to_string(),
    );
    let output = run(&[
        "replay",
        "--profile",
        profile.0.to_str().unwrap(),
        fixture("m003k-synthetic.jsonl").to_str().unwrap(),
    ]);
    assert!(output.status.success(), "{output:?}");
    let records = output_records(&output);
    assert_eq!(
        planned_actions(&records),
        vec![
            json!({"type":"volume", "delta":5}),
            json!({"type":"media", "command":"play_pause"}),
            json!({"type":"multi_action", "actions":[{"type":"media","command":"next_track"},{"type":"media","command":"stop"}]}),
        ],
    );
    // Replay only plans: nothing is executed, failed or unavailable.
    assert!(!records.iter().any(|record| matches!(
        record["type"].as_str(),
        Some("action_executed" | "action_failed" | "action_unavailable")
    )));
    let end = records.last().unwrap();
    assert_eq!(end["action_count"], 3);
    assert_eq!(end["failed_action_count"], 0);
}

fn run_with_stdin(arguments: &[&str], stdin: &[u8]) -> Output {
    use std::io::Write;
    let mut child = Command::new(env!("CARGO_BIN_EXE_masterhub-service"))
        .args(arguments)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let _ = child.stdin.take().unwrap().write_all(stdin);
    child.wait_with_output().unwrap()
}

#[test]
fn obs_flags_are_checked_and_the_password_never_reaches_output_before_hid() {
    let profile = example_profile();
    let base = [
        "run",
        "--profile",
        profile.to_str().unwrap(),
        "--path-hex",
        "ab",
    ];
    for endpoint in [
        "192.168.1.2:4455",
        "0.0.0.0:4455",
        "example.com:4455",
        "127.0.0.1:0",
    ] {
        let output = run(&[&base[..], &["--obs-endpoint", endpoint]].concat());
        assert_failure(&output, "OBS endpoint must be");
        assert!(output.stdout.is_empty());
    }
    let output = run(&[&base[..], &["--obs-password-stdin"]].concat());
    assert_failure(&output, "--obs-endpoint");
    // An empty or invalid password fails before any HID access, and the
    // error never repeats what was read.
    let with_password = [
        &base[..],
        &["--obs-endpoint", "127.0.0.1:4455", "--obs-password-stdin"],
    ]
    .concat();
    for (stdin, expected) in [
        (&b""[..], "OBS password must be nonempty"),
        (
            &b"hunter2\x07secret\n"[..],
            "OBS password must not contain control characters",
        ),
    ] {
        let output = run_with_stdin(&with_password, stdin);
        assert_failure(&output, expected);
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!stderr.contains("hunter2"), "{stderr}");
        assert!(!stderr.contains("selected path"), "{stderr}");
    }
}

/// Runs with stdin as a pipe whose writer already closed after `stdin`.
#[cfg(unix)]
fn run_with_closed_stdin(arguments: &[&str], stdin: &[u8]) -> Output {
    use std::io::Write;
    let (reader, mut writer) = std::io::pipe().unwrap();
    writer.write_all(stdin).unwrap();
    drop(writer);
    Command::new(env!("CARGO_BIN_EXE_masterhub-service"))
        .args(arguments)
        .stdin(reader)
        .output()
        .unwrap()
}

#[cfg(unix)]
#[test]
fn exit_on_stdin_eof_refuses_a_closed_or_null_stdin_before_hid() {
    let profile = example_profile();
    let base = [
        "run",
        "--profile",
        profile.to_str().unwrap(),
        "--path-hex",
        "ab",
        "--software-mode",
        "--exit-on-stdin-eof",
    ];
    // `Command::output` gives the child a null stdin.
    let output = run(&base);
    assert_failure(&output, "--exit-on-stdin-eof requires stdin to be a pipe");
    assert!(output.stdout.is_empty());
    let output = run_with_closed_stdin(&base, b"");
    assert_failure(&output, "stdin is already closed");
    assert!(output.stdout.is_empty());
    // The password line is read first; the closed pipe is refused after it,
    // still before HID, and the password never appears.
    let with_password = [
        &base[..],
        &["--obs-endpoint", "127.0.0.1:4455", "--obs-password-stdin"],
    ]
    .concat();
    // Not a pipe: refused before the password read, so a terminal would get
    // no prompt. With a null stdin the read would otherwise fail first with
    // "OBS password must be nonempty".
    let output = run(&with_password);
    assert_failure(&output, "--exit-on-stdin-eof requires stdin to be a pipe");
    assert!(!String::from_utf8_lossy(&output.stderr).contains("OBS password"));
    assert!(output.stdout.is_empty());
    let output = run_with_closed_stdin(&with_password, b"hunter2-secret\n");
    assert_failure(&output, "stdin is already closed");
    assert!(output.stdout.is_empty());
    for stream in [&output.stdout, &output.stderr] {
        let text = String::from_utf8_lossy(stream);
        assert!(!text.contains("hunter2"), "{text}");
        assert!(!text.contains("selected path"), "{text}");
    }
}

#[test]
fn run_rejects_invalid_profile_before_accessing_the_selected_path() {
    let profile = TempFile::new("{\"schema_version\":999,\"name\":\"invalid\",\"bindings\":[]}");
    let output = run(&[
        "run",
        "--profile",
        profile.0.to_str().unwrap(),
        "--path-hex",
        "ab",
        "--software-mode",
        "--execute",
    ]);
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("schema"), "{error}");
    assert!(
        !error.contains("selected path"),
        "profile must fail before HID: {error}"
    );
    assert!(!error.contains("--execute is supported only"), "{error}");
    assert!(output.stdout.is_empty());
}

#[test]
fn validate_rejects_ambiguous_selectors_and_unsupported_module_gestures() {
    let mut profile: Value = serde_json::from_slice(&fs::read(example_profile()).unwrap()).unwrap();
    let duplicate = profile["bindings"][0].clone();
    profile["bindings"].as_array_mut().unwrap().push(duplicate);
    let file = TempFile::new(&serde_json::to_string(&profile).unwrap());
    assert_failure(
        &run(&["validate", file.0.to_str().unwrap()]),
        "duplicate selector",
    );

    profile["bindings"].as_array_mut().unwrap().pop();
    profile["bindings"][0]["gesture"] = json!("right");
    let file = TempFile::new(&serde_json::to_string(&profile).unwrap());
    assert_failure(
        &run(&["validate", file.0.to_str().unwrap()]),
        "unsupported for this module",
    );
}

#[test]
fn run_rejects_invalid_paths_and_unbounded_timeout_values_during_argument_parsing() {
    for path in ["", "0", "gg", "00"] {
        let output = run(&[
            "run",
            "--profile",
            "unused-profile.json",
            "--path-hex",
            path,
        ]);
        assert_failure(&output, "invalid value");
        assert!(output.stdout.is_empty());
    }
    for arguments in [
        ["--timeout-ms", "0"],
        ["--timeout-ms", "1001"],
        ["--duration-secs", "0"],
        ["--duration-secs", "86401"],
        ["--max-reports", "0"],
    ] {
        let output = run(&[
            "run",
            "--profile",
            "unused-profile.json",
            "--path-hex",
            "ab",
            arguments[0],
            arguments[1],
        ]);
        assert_failure(&output, "invalid value");
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn run_requires_an_explicit_interface_and_help_states_separate_opt_ins() {
    let output = run(&["run", "--profile", "unused-profile.json"]);
    assert_failure(&output, "--path-hex");
    let output = run(&["--help"]);
    assert!(output.status.success());
    let help = String::from_utf8_lossy(&output.stdout);
    assert!(help.contains("Replay always plans actions without HID or macOS access"));
    assert!(help.contains("--execute enables actions"));
    assert!(
        help.contains(
            "--software-mode independently enables software mode for the IPS dial or keys"
        )
    );
}

#[test]
fn empty_and_blank_serials_replay_exactly_like_an_absent_serial() {
    let baseline = output_records(&replay(&fixture("m003k-synthetic.jsonl")));
    let output = replay(&fixture("m003k-empty-serial-synthetic.jsonl"));
    assert!(output.status.success(), "{output:?}");
    let rows = output_records(&output);
    assert!(rows[0]["device"]["serial_number"].is_null());
    assert_eq!(planned_actions(&rows), planned_actions(&baseline));
    assert_eq!(rows.last().unwrap()["reason"], "capture_complete");

    // Schema-2 keypad routing validates the device serial on every press.
    let profile =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/profiles/keypad-folders.json");
    for serial in ["", "   "] {
        let mut records = capture_records("m4315-software-derived-synthetic.jsonl");
        records[0]["identity"]["serial_number"] = json!(serial);
        let capture = TempFile::records(&records);
        let output = run(&[
            "replay",
            "--profile",
            profile.to_str().unwrap(),
            capture.0.to_str().unwrap(),
        ]);
        assert!(output.status.success(), "{serial:?}: {output:?}");
    }
}

#[test]
fn replay_event_records_share_the_live_shape_and_accept_interrupted_captures() {
    let mut records = capture_records("m003k-synthetic.jsonl");
    records.last_mut().unwrap()["reason"] = json!("interrupted");
    let capture = TempFile::records(&records);
    let output = replay(&capture.0);
    assert!(output.status.success(), "{output:?}");
    let rows = output_records(&output);
    for event in rows.iter().filter(|row| row["type"] == "event") {
        for key in [
            "event",
            "binding",
            "action",
            "navigation",
            "page_id",
            "status",
        ] {
            assert!(event.get(key).is_some(), "missing {key}: {event}");
        }
    }
    let end = rows
        .iter()
        .find(|row| row["type"] == "capture_end")
        .unwrap();
    assert_eq!(end["reason"], "interrupted");
    assert_eq!(rows.last().unwrap()["failed_action_count"], 0);
}

#[cfg(unix)]
#[test]
fn run_rejects_regular_file_stdout_before_hid_and_suggests_tee() {
    let log = TempFile::new("");
    fs::remove_file(&log.0).unwrap();
    let file = fs::File::create_new(&log.0).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_masterhub-service"))
        .args([
            "run",
            "--profile",
            example_profile().to_str().unwrap(),
            "--path-hex",
            "ab",
        ])
        .stdout(file)
        .output()
        .unwrap();
    assert_failure(&output, "pipe through tee");
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        !error.contains("inventory"),
        "stdout must fail before HID: {error}"
    );
    assert!(fs::read(&log.0).unwrap().is_empty());
}

#[test]
fn run_help_explains_tee_capture_and_action_error_policy() {
    let output = run(&["run", "--help"]);
    assert!(output.status.success());
    let help = String::from_utf8_lossy(&output.stdout);
    assert!(help.contains("pipe through tee"), "{help}");
    assert!(help.contains("--stop-on-action-error"), "{help}");
    assert!(help.contains("1 to 1000 ms"), "{help}");
}

#[test]
fn dial_function_replay_switches_on_short_clicks_and_never_dispatches_a_click() {
    let profile =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/profiles/dial-functions.json");
    let validated = run(&["validate", profile.to_str().unwrap()]);
    assert!(validated.status.success(), "{validated:?}");
    assert_eq!(output_records(&validated)[0]["binding_count"], 8);

    let output = run(&[
        "replay",
        "--profile",
        profile.to_str().unwrap(),
        fixture("m131e-dial-functions-synthetic.jsonl")
            .to_str()
            .unwrap(),
    ]);
    assert!(output.status.success(), "{output:?}");
    let records = output_records(&output);
    let start = &records[0];
    assert_eq!(start["type"], "service_start");
    assert_eq!(
        start["details"]["dial_functions"],
        json!({"count":3, "names":["Volume","Scroll","Apps"], "initial_index":0,
               "short_press":"switches_function", "resets_on_restart":true}),
    );
    let events: Vec<&Value> = records.iter().filter(|r| r["type"] == "event").collect();

    // Every planned action names the function that selected it.
    let planned: Vec<_> = events
        .iter()
        .filter(|r| r["status"] == "planned")
        .map(|r| {
            (
                r["dial_function"]["name"].clone(),
                r["dial_function"]["index"].clone(),
                r["event"]["gesture"].clone(),
                r["action"].clone(),
            )
        })
        .collect();
    assert_eq!(
        planned,
        vec![
            (
                json!("Volume"),
                json!(0),
                json!("right"),
                json!({"type":"volume","delta":5})
            ),
            (
                json!("Volume"),
                json!(0),
                json!("left"),
                json!({"type":"volume","delta":-5})
            ),
            (
                json!("Scroll"),
                json!(1),
                json!("right"),
                json!({"type":"shortcut","key":"j","modifiers":[]})
            ),
            (
                json!("Scroll"),
                json!(1),
                json!("right"),
                json!({"type":"shortcut","key":"j","modifiers":[]})
            ),
            (
                json!("Apps"),
                json!(2),
                json!("long_press"),
                json!({"type":"launch_app","bundle_id":"com.apple.finder"})
            ),
            (
                json!("Volume"),
                json!(0),
                json!("right"),
                json!({"type":"volume","delta":5})
            ),
            (
                json!("Scroll"),
                json!(1),
                json!("left"),
                json!({"type":"shortcut","key":"k","modifiers":[]})
            ),
        ],
    );

    // Short clicks (including one just under 600 ms) switch and wrap around.
    let switches: Vec<_> = events
        .iter()
        .filter(|r| r["status"] == "dial_function")
        .collect();
    assert_eq!(
        switches
            .iter()
            .map(|r| r["navigation"].clone())
            .collect::<Vec<_>>(),
        vec![
            json!({"from_function":"Volume","to_function":"Scroll","index":1,"count":3}),
            json!({"from_function":"Scroll","to_function":"Apps","index":2,"count":3}),
            json!({"from_function":"Apps","to_function":"Volume","index":0,"count":3}),
            json!({"from_function":"Volume","to_function":"Scroll","index":1,"count":3}),
        ],
    );
    for switch in &switches {
        assert_eq!(switch["event"]["gesture"], "short_press");
        assert!(switch["action"].is_null());
        assert!(switch["binding"].is_null());
        assert!(switch.get("dial_function").is_none());
        assert_eq!(switch["schema_version"], 1);
    }
    // A long press without a binding in the current function stays unbound.
    let unbound_long = events
        .iter()
        .find(|r| r["event"]["gesture"] == "long_press" && r["status"] == "unbound")
        .unwrap();
    assert_eq!(unbound_long["dial_function"]["name"], "Scroll");
    // Raw transitions never act.
    assert!(
        events
            .iter()
            .filter(|r| matches!(r["event"]["gesture"].as_str(), Some("pressed" | "released")))
            .all(|r| r["status"] == "unbound")
    );
    assert!(!records.iter().any(|r| matches!(
        r["type"].as_str(),
        Some("action_executed" | "action_failed")
    )));
    let end = records.last().unwrap();
    assert_eq!(end["type"], "service_end");
    assert_eq!(end["action_count"], 7);
    assert_eq!(end["dial_function_switch_count"], 4);
    assert_eq!(end["dropped_dial_function_count"], 0);
    assert_eq!(end["report_count"], 19);
}

#[test]
fn profiles_without_dial_functions_keep_flat_short_press_and_omit_function_fields() {
    let output = replay(&fixture("m131e-software-derived-synthetic.jsonl"));
    assert!(output.status.success(), "{output:?}");
    let records = output_records(&output);
    assert!(records[0]["details"].get("dial_functions").is_none());
    assert!(records.iter().all(|r| r.get("dial_function").is_none()));
    assert!(records.iter().all(|r| r["status"] != "dial_function"));
    assert_eq!(records.last().unwrap()["dial_function_switch_count"], 0);
}

#[test]
fn display_sync_rejects_invalid_combinations_before_any_hid_access() {
    let keypad =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/profiles/keypad-folders.json");
    for (profile, extra, expected) in [
        (keypad, &[][..], "--display-sync requires --software-mode"),
        (
            example_profile(),
            &["--software-mode"][..],
            "--display-sync requires a keypad-page profile (schema 2 or later)",
        ),
    ] {
        let mut arguments = vec![
            "run",
            "--profile",
            profile.to_str().unwrap(),
            "--path-hex",
            "ab",
            "--display-sync",
        ];
        arguments.extend_from_slice(extra);
        let output = run(&arguments);
        assert_failure(&output, expected);
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            !error.contains("inventory"),
            "must fail before HID: {error}"
        );
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn run_help_marks_display_sync_as_experimental_and_unverified() {
    let output = run(&["run", "--help"]);
    assert!(output.status.success());
    let help = String::from_utf8_lossy(&output.stdout);
    assert!(help.contains("--display-sync"), "{help}");
    assert!(help.contains("hardware-unverified"), "{help}");
    assert!(help.contains("Requires --software-mode"), "{help}");
}

#[test]
fn replay_records_never_contain_snippet_text_or_url_paths_and_queries() {
    let profile = TempFile::new(
        r#"{"schema_version":1,"name":"redaction","bindings":[
        {"module":"m003k","control":0,"gesture":"pressed","action":{"type":"text","text":"hunter2-secret-snippet","press_enter":true}},
        {"module":"m003k","control":0,"gesture":"clockwise","action":{"type":"open_url","url":"https://Example.com:8443/reset?token=s3cr3t#frag"}},
        {"module":"m003k","control":2,"gesture":"pressed","action":{"type":"multi_action","actions":[
            {"type":"text","text":"nested-secret","press_enter":false},
            {"type":"open_url","url":"https://nested.test/p?k=v"}]}}
        ]}"#,
    );
    let output = run(&[
        "replay",
        "--profile",
        profile.0.to_str().unwrap(),
        fixture("m003k-synthetic.jsonl").to_str().unwrap(),
    ]);
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    for secret in [
        "hunter2",
        "s3cr3t",
        "frag",
        "reset",
        "nested-secret",
        "p?k=v",
        "/p",
    ] {
        assert!(!stdout.contains(secret), "leaked {secret}: {stdout}");
    }
    let actions = planned_actions(&output_records(&output));
    assert!(actions.contains(&json!({"type":"text","chars":22,"press_enter":true})));
    assert!(actions.contains(&json!({"type":"open_url","origin":"https://Example.com:8443"})));
    assert!(actions.contains(&json!({"type":"multi_action","actions":[
        {"type":"text","chars":13,"press_enter":false},
        {"type":"open_url","origin":"https://nested.test"}]})));
}

#[test]
fn replay_logs_other_actions_unchanged() {
    let output = replay(&fixture("m003k-synthetic.jsonl"));
    assert!(output.status.success(), "{output:?}");
    let actions = planned_actions(&output_records(&output));
    assert!(actions.contains(&json!({"type":"shortcut","key":"v","modifiers":["command"]})));
    assert!(actions.contains(&json!({"type":"toggle_mute"})));
}
