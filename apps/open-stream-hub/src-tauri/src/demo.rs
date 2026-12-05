//! What the app does for a demo (the Demos page): a blank profile to run under it, and key pictures from the webview.

use crate::artwork::{Fit, PrepareRequest, Target, prepare_artwork};
use cooltek_sdk_service::Profile;

/// A demo's process reports here, not on the Run panel's `service://` events: it shares the module's service id.
pub const RECORD_EVENT: &str = "demo://record";
pub const STATUS_EVENT: &str = "demo://status";

/// The profile a demo's run holds: no bindings, so nothing a key does reaches the Mac.
pub fn blank_profile() -> Result<Profile, String> {
    let profile = Profile::from_json(br#"{"schema_version":1,"name":"Demo","bindings":[]}"#)
        .map_err(|error| error.to_string())?;
    profile.validate()?;
    Ok(profile)
}

/// A key picture as the webview drew it (a PNG, base64) turned into the 72x72 baseline JPEG the module takes.
pub fn key_jpeg(image_base64: String) -> Result<String, String> {
    prepare_artwork(&PrepareRequest {
        image_base64,
        target: Target::Keypad,
        quality: 90,
        fit: Fit::Stretch,
        quarter_turns: 0,
        background: [0, 0, 0],
        frame_budget_kib: None,
    })
    .map(|prepared| prepared.jpeg_base64)
}

/// The largest dial picture the run takes (the control channel's `dial_image`).
const MAX_DIAL_JPEG: usize = 40 * 1024;

/// A dial picture as the webview drew it (a PNG, base64) turned into the 240x240 baseline JPEG the dial takes, at the
/// best quality that fits [`MAX_DIAL_JPEG`].
pub fn dial_jpeg(image_base64: String) -> Result<String, String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    for quality in [85, 70, 55, 40] {
        let prepared = prepare_artwork(&PrepareRequest {
            image_base64: image_base64.clone(),
            target: Target::Dial,
            quality,
            fit: Fit::Stretch,
            quarter_turns: 0,
            background: [0, 0, 0],
            frame_budget_kib: None,
        })?;
        let size = STANDARD
            .decode(&prepared.jpeg_base64)
            .map_err(|error| error.to_string())?
            .len();
        if size <= MAX_DIAL_JPEG {
            return Ok(prepared.jpeg_base64);
        }
    }
    Err("the dial picture is too detailed to fit 40 KiB".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use image::ImageEncoder;

    fn png(side: u32) -> String {
        let mut bytes = Vec::new();
        image::codecs::png::PngEncoder::new(&mut bytes)
            .write_image(
                &vec![90; (side * side * 3) as usize],
                side,
                side,
                image::ExtendedColorType::Rgb8,
            )
            .unwrap();
        STANDARD.encode(bytes)
    }

    #[test]
    fn the_blank_profile_binds_nothing() {
        assert_eq!(blank_profile().unwrap().binding_count(), 0);
    }

    #[test]
    fn a_drawn_picture_becomes_a_key_sized_jpeg_and_a_bad_one_is_refused() {
        let jpeg = STANDARD.decode(key_jpeg(png(144)).unwrap()).unwrap();
        cooltek_sdk_masterhub::keypad::validate_jpeg(&jpeg).unwrap();
        assert!(key_jpeg("not an image".into()).is_err());
    }

    #[test]
    fn a_drawn_dial_picture_becomes_a_dial_sized_jpeg_within_budget() {
        let jpeg = STANDARD.decode(dial_jpeg(png(480)).unwrap()).unwrap();
        cooltek_sdk_masterhub::dial::validate_jpeg(&jpeg).unwrap();
        assert!(jpeg.len() <= MAX_DIAL_JPEG);
        assert!(dial_jpeg("not an image".into()).is_err());
    }
}
