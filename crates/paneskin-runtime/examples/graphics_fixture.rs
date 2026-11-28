//! Offline fixture generator. Never writes graphics to the invoking terminal.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use paneskin_runtime::graphics::{
    Encoder, HeaderCheckedPng, Image, ImageId, ImageKind, PlacementId, Prepared, Transport,
};
use serde_json::{Value, json};
use std::{error::Error, path::PathBuf};

fn record(
    commands: &mut Vec<Value>,
    image: &mut Image,
    id: u32,
    name: &str,
    prepared: Prepared,
    cleanup: bool,
) -> Result<(), Box<dyn Error>> {
    let reply = prepared.requires_positive_ack();
    commands.push(json!({"name": name, "image_id": id, "bytes_base64": STANDARD.encode(prepared.transaction().bytes()), "expect_reply": reply, "cleanup": cleanup}));
    // Simulate expected success solely to generate the next offline command.
    // The terminal probe must stop its sequence if an actual operation fails.
    image.complete(prepared.ticket(), true)?;
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let mut output: Option<PathBuf> = None;
    let mut tmux = false;
    while let Some(arg) = args.next() {
        if arg == "--output" {
            output = Some(args.next().ok_or("--output requires a path")?.into());
        } else if arg == "--tmux" {
            tmux = true;
        } else {
            return Err("usage: graphics_fixture --output PATH [--tmux]".into());
        }
    }
    let output = output.ok_or("--output PATH is required; no terminal output is permitted")?;
    let encoder = Encoder::new(
        if tmux {
            Transport::Tmux
        } else {
            Transport::Direct
        },
        256 * 1024,
    )?;
    let red = HeaderCheckedPng::new(include_bytes!("../../../tests/fixtures/graphics/red.png"))?;
    let green =
        HeaderCheckedPng::new(include_bytes!("../../../tests/fixtures/graphics/green.png"))?;
    let blue = HeaderCheckedPng::new(include_bytes!("../../../tests/fixtures/graphics/blue.png"))?;
    // These IDs are safe only in the probe's exclusive fresh terminal instance.
    let ids = [0x5041_0001, 0x5041_0002];
    let mut commands = Vec::new();
    for (index, id) in ids.into_iter().enumerate() {
        let animated = index == 1;
        let mut image = Image::new(
            ImageId::new(id)?,
            PlacementId::new(1)?,
            red.size(),
            if animated {
                ImageKind::Animated
            } else {
                ImageKind::Static
            },
        );
        let prefix = if animated { "animated" } else { "static" };
        let initial = image.stage_initial(&encoder, red)?;
        record(
            &mut commands,
            &mut image,
            id,
            &format!("{prefix}_upload"),
            initial,
            false,
        )?;
        let place = image.stage_place_at_cursor(&encoder, 2, 1, 1)?;
        record(
            &mut commands,
            &mut image,
            id,
            &format!("{prefix}_place"),
            place,
            false,
        )?;
        if animated {
            for (name, png) in [
                ("append_second", green),
                ("edit_first", blue),
                ("edit_second", red),
            ] {
                let frame = image.stage_frame(&encoder, png)?;
                record(&mut commands, &mut image, id, name, frame, false)?;
                let select = image.stage_select(&encoder)?;
                record(
                    &mut commands,
                    &mut image,
                    id,
                    &format!("{name}_select"),
                    select,
                    false,
                )?;
            }
        }
        let delete = image.stage_delete(&encoder)?;
        record(
            &mut commands,
            &mut image,
            id,
            &format!("{prefix}_delete"),
            delete,
            true,
        )?;
    }
    let mut virtual_uploads = serde_json::Map::new();
    for (id, png) in [(0x01010203, red), (0xfe010203, green)] {
        let upload = encoder.virtual_upload(ImageId::new(id)?, 1, 1, png)?;
        let row = paneskin_runtime::graphics::placeholder::row(
            ImageId::new(id)?,
            0,
            std::num::NonZeroU16::MIN,
        )?;
        virtual_uploads.insert(
            id.to_string(),
            json!({"upload": STANDARD.encode(upload.bytes()), "row": row}),
        );
    }
    let fixture = json!({"transport": if tmux {"tmux"} else {"direct"}, "image_ids": ids, "commands": commands, "virtual_uploads": virtual_uploads, "cursor_placement": if tmux { None } else { Some("static_place") }});
    std::fs::write(output, serde_json::to_vec_pretty(&fixture)?)?;
    Ok(())
}
