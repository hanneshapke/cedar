//! `generate_image`: makes a picture from a description and saves it in the workspace.
//!
//! Where the picture is made is the server's choice, not the model's (see
//! [`crate::media::images`]): on this computer, or by a provider an admin set up. Whatever comes
//! back is someone else's bytes: it is decoded here and written anew as the PNG or JPEG the
//! path asks for, so the workspace only ever gets an image cedar encoded itself.

use super::{Tool, ToolContext, ToolImage, ToolOutput};
use crate::media::images::{Aspect, Images, Request, MAX_PROMPT_CHARS};
use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use base64::Engine;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, ImageReader};
use serde_json::{json, Value};
use std::io::Cursor;
use std::sync::Arc;

pub const NAME: &str = "generate_image";
const EXTENSIONS: [&str; 3] = [".png", ".jpg", ".jpeg"];
const JPEG_QUALITY: u8 = 90;
/// The quality of the copy shown to the model: it only has to see what it made.
const PREVIEW_QUALITY: u8 = 80;
/// The largest side a made picture may have; anything larger is not what was asked for.
const MAX_SIDE: u32 = 8192;

pub struct GenerateImage(pub Arc<Images>);

#[async_trait]
impl Tool for GenerateImage {
    fn name(&self) -> &str {
        NAME
    }

    fn description(&self) -> &str {
        "Make a picture from a description (an illustration, a photo-like scene, a logo idea, a \
         background) and save it as a PNG or JPEG in the workspace, where it is shown to the \
         user. Describe the subject, the style, the light and the composition in plain words, \
         in English; say what should be in the picture rather than what should not. It makes new \
         pictures only: it does not edit an existing image, and text inside a picture often \
         comes out misspelled. For charts and diagrams from data, use generate_chart instead. \
         One call makes one picture and takes from seconds to a few minutes."
    }

    fn schema(&self) -> Value {
        json!({ "type": "object",
                "properties": {
                    "prompt": { "type": "string",
                                "description": "What the picture shows: subject, setting, style, light, composition." },
                    "path": { "type": "string",
                              "description": "Where to save the picture, relative to /workspace. Must end in .png, .jpg or .jpeg." },
                    "aspect": { "type": "string", "enum": Aspect::NAMES,
                                "description": "The picture's shape: square (1024x1024, the default), landscape (1216x832) or portrait (832x1216)." },
                    "seed": { "type": "integer", "minimum": 0,
                              "description": "A number that fixes the picture: the same seed and prompt give the same picture again. Leave out for a new one each time." }
                },
                "required": ["prompt", "path"] })
    }

    async fn call(&self, ctx: &ToolContext, input: &Value) -> Result<String> {
        self.call_output(ctx, input).await.map(|out| out.text)
    }

    async fn call_output(&self, ctx: &ToolContext, input: &Value) -> Result<ToolOutput> {
        let (request, path) = parse_input(input)?;
        let picture = self.0.generate(&request).await?;
        let jpeg = !path.to_ascii_lowercase().ends_with(".png");
        let preview_side = ctx.reads_images.then_some(ctx.max_image_side);
        let made_by = picture.made_by;
        let bytes = picture.bytes;
        // Decoding and encoding a megapixel takes a moment; not on the async threads.
        let encoded = tokio::task::spawn_blocking(move || encode(&bytes, jpeg, preview_side))
            .await
            .context("encoding the picture")??;
        ctx.sandbox
            .write_file(&path, &encoded.file)
            .await
            .with_context(|| format!("saving the picture as {path}"))?;
        let mut text = format!(
            "wrote {path}: {}x{} pixels, {} bytes, made by {made_by}",
            encoded.width,
            encoded.height,
            encoded.file.len()
        );
        let mut images = Vec::new();
        match encoded.preview {
            Some(preview) => {
                text.push_str(". It is shown to the user with your reply, and to you here.");
                images.push(ToolImage {
                    media_type: "image/jpeg".into(),
                    data: base64::engine::general_purpose::STANDARD.encode(preview),
                    reference: false,
                });
            }
            None => text.push_str(". It is shown to the user with your reply; you can't view it yourself."),
        }
        Ok(ToolOutput { text, images, reference: false })
    }
}

fn parse_input(input: &Value) -> Result<(Request, String)> {
    let prompt = input["prompt"]
        .as_str()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .ok_or_else(|| anyhow!("missing prompt"))?;
    if prompt.chars().count() > MAX_PROMPT_CHARS {
        bail!("prompt is longer than {MAX_PROMPT_CHARS} characters; describe the picture more briefly");
    }
    let path = input["path"]
        .as_str()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .ok_or_else(|| anyhow!("missing path"))?;
    if path.contains('\0') {
        bail!("path must not contain NUL bytes");
    }
    let lower = path.to_ascii_lowercase();
    if !EXTENSIONS.iter().any(|e| lower.ends_with(e)) {
        bail!("path must end in .png, .jpg or .jpeg");
    }
    let aspect = match &input["aspect"] {
        Value::Null => Aspect::Square,
        Value::String(name) => Aspect::parse(name)
            .ok_or_else(|| anyhow!("invalid aspect {name:?}; use one of {}", Aspect::NAMES.join(", ")))?,
        _ => bail!("aspect must be a string"),
    };
    let seed = match &input["seed"] {
        Value::Null => None,
        seed => Some(seed.as_u64().ok_or_else(|| anyhow!("seed must be a whole number, zero or more"))?),
    };
    Ok((Request { prompt: prompt.to_string(), aspect, seed }, path.to_string()))
}

#[derive(Debug)]
struct Encoded {
    file: Vec<u8>,
    width: u32,
    height: u32,
    /// A JPEG for the model to look at, when it reads images.
    preview: Option<Vec<u8>>,
}

/// Reads what was made and writes it anew: as a JPEG, or as a PNG. With `preview_side`, also a
/// JPEG no larger than that for the model.
fn encode(bytes: &[u8], jpeg: bool, preview_side: Option<u32>) -> Result<Encoded> {
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .context("reading the picture")?;
    let (width, height) = reader
        .into_dimensions()
        .map_err(|_| anyhow!("what was made is not a picture cedar can read (PNG, JPEG or WebP)"))?;
    if width == 0 || height == 0 || width.max(height) > MAX_SIDE {
        bail!("what was made is {width}x{height} pixels, which is not a picture to keep");
    }
    let img = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()?
        .decode()
        .map_err(|_| anyhow!("what was made is not a picture cedar can read (PNG, JPEG or WebP)"))?;
    let as_jpeg = |img: &DynamicImage, quality: u8| -> Result<Vec<u8>> {
        let mut out = Vec::new();
        DynamicImage::ImageRgb8(img.to_rgb8())
            .write_with_encoder(JpegEncoder::new_with_quality(&mut out, quality))?;
        Ok(out)
    };
    let file = if jpeg {
        as_jpeg(&img, JPEG_QUALITY)?
    } else {
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)?;
        out
    };
    let preview = match preview_side {
        Some(side) if width.max(height) > side => {
            Some(as_jpeg(&img.resize(side, side, FilterType::CatmullRom), PREVIEW_QUALITY)?)
        }
        Some(_) => Some(as_jpeg(&img, PREVIEW_QUALITY)?),
        None => None,
    };
    Ok(Encoded { file, width, height, preview })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        DynamicImage::new_rgb8(width, height)
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn the_request() {
        let (request, path) = parse_input(&json!({ "prompt": "  a fox  ", "path": "out/fox.PNG" })).unwrap();
        assert_eq!(request, Request { prompt: "a fox".into(), aspect: Aspect::Square, seed: None });
        assert_eq!(path, "out/fox.PNG");
        let (request, _) = parse_input(&json!({ "prompt": "a fox", "path": "fox.jpg", "aspect": "portrait", "seed": 42 })).unwrap();
        assert_eq!((request.aspect, request.seed), (Aspect::Portrait, Some(42)));
        for (input, why) in [
            (json!({ "path": "a.png" }), "missing prompt"),
            (json!({ "prompt": " ", "path": "a.png" }), "missing prompt"),
            (json!({ "prompt": "a" }), "missing path"),
            (json!({ "prompt": "a", "path": "a.svg" }), "must end in .png"),
            (json!({ "prompt": "a", "path": "a.png", "aspect": "wide" }), "invalid aspect"),
            (json!({ "prompt": "a", "path": "a.png", "seed": -1 }), "seed must be"),
            (json!({ "prompt": "a".repeat(MAX_PROMPT_CHARS + 1), "path": "a.png" }), "longer than"),
        ] {
            let err = parse_input(&input).unwrap_err().to_string();
            assert!(err.contains(why), "{err}");
        }
    }

    #[test]
    fn a_picture_is_written_anew() {
        let made = png(64, 32);
        let as_png = encode(&made, false, None).unwrap();
        assert_eq!((as_png.width, as_png.height, as_png.preview.is_none()), (64, 32, true));
        assert!(as_png.file.starts_with(b"\x89PNG"));
        // As a JPEG, with a smaller copy for a model that reads images.
        let as_jpeg = encode(&made, true, Some(16)).unwrap();
        assert!(as_jpeg.file.starts_with(&[0xFF, 0xD8]));
        let preview = image::load_from_memory(&as_jpeg.preview.unwrap()).unwrap();
        assert_eq!((preview.width(), preview.height()), (16, 8));
        // What is not a picture is not saved under a picture's name.
        let err = encode(b"<html>quota exceeded</html>", false, None).unwrap_err().to_string();
        assert!(err.contains("not a picture"), "{err}");
    }
}
