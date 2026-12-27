//! What one request may carry in pictures (#3327).
//!
//! [`crate::model::MAX_IMAGE_BYTES`] bounds each picture alone, and is within every service's
//! published size for one picture. What's left to bound is how many pictures a request holds, how
//! large they are together, and their pixel dimensions. Pictures are kept newest first; each one
//! left out is named where it stood, and the feed says so.

use crate::model::{Block, Delta, Msg, Speaker, Stop, TurnRequest};
use craft_anything_evidence::ToolError;
use serde_json::{Value, json};
use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

const MB: usize = 1_000_000;
const MIB: usize = 1 << 20;

/// A service's limits on a request's pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Limits {
    /// Pictures in one request.
    count: usize,
    /// Bytes of one whole request.
    request_bytes: usize,
    /// Encoded bytes of its pictures together, where bounded apart from the request.
    picture_bytes: usize,
    /// Longest side of a picture, in pixels.
    side: u32,
    /// From this many pictures in a request, a shorter longest side for every one of them.
    many: Option<(usize, u32)>,
    /// Shortest side and fewest pixels a picture may have.
    least: (u32, u64),
}

/// Fallbacks for individual limits a service does not publish.
const UNPUBLISHED: Limits = Limits { count: 100, request_bytes: 128 * MB, picture_bytes: usize::MAX, side: u32::MAX, many: None, least: (0, 0) };

/// <https://platform.claude.com/docs/en/build-with-claude/vision#request-limits>, read 2026-12-26.
/// Above 20 pictures the stricter dimension limit varies by platform. The documented 3,000 px
/// longest side fits all platforms. The first-party API also caps the whole request at 128 MB.
const ANTHROPIC: Limits = Limits { side: 8000, many: Some((21, 3000)), ..UNPUBLISHED };

/// An unknown server or router may forward to Bedrock. Use the 25 MB limit of
/// <https://docs.aws.amazon.com/bedrock/latest/APIReference/API_runtime_InvokeModelWithResponseStream.html>
/// (read 2026-12-26), with the conservative Claude count and dimensions.
const COMPATIBLE: Limits = Limits { request_bytes: 25 * MB, ..ANTHROPIC };

/// Both request formats use the service's limits, independent of the endpoint path.
fn service_limits(base_url: &str, model: &str) -> Limits {
    let Some((host, _)) = crate::openai::https_host_path(base_url) else { return COMPATIBLE };
    match host.to_ascii_lowercase().as_str() {
        // https://platform.claude.com/docs/en/build-with-claude/vision#request-limits (read 2026-12-26).
        // 200k-token and unknown models get the lower cap, while known 1M-token models get 600.
        "api.anthropic.com" => Limits { count: if crate::anthropic::has_million_token_window(model) { 600 } else { 100 }, ..ANTHROPIC },
        // https://developers.openai.com/api/docs/guides/images-vision?api-mode=chat (read 2026-12-26).
        // Per-image dimensions and patch limits after model- and detail-specific resizing are open.
        "api.openai.com" => Limits { count: 1500, request_bytes: 512 * MB, ..UNPUBLISHED },
        // https://ai.google.dev/gemini-api/docs/image-understanding (inline, read 2026-12-26).
        "generativelanguage.googleapis.com" => Limits { count: 3600, request_bytes: 20 * MB, ..UNPUBLISHED },
        // https://api-docs.deepseek.com/guides/vision/ (read 2026-12-26).
        // The whole-body limit also bounds the 64 MiB of inline pictures.
        "api.deepseek.com" => Limits { count: 600, request_bytes: 48 * MIB, side: 8192, many: Some((15, 4096)), ..UNPUBLISHED },
        // https://docs.x.ai/developers/model-capabilities/images/understanding (read 2026-12-26).
        // No limit on the count, and at least 8 px a side and 512 px in all.
        "api.x.ai" => Limits { count: usize::MAX, least: (8, 512), ..UNPUBLISHED },
        // https://console.groq.com/docs/vision (read 2026-12-26).
        // Count by model. Use the Qwen ceilings for unknown models and the 20 MB request
        // ceiling for models without a published request limit, including Muse Spark.
        "api.groq.com" => Limits { count: if model.to_ascii_lowercase().contains("muse-spark") { 5 } else { 3 }, request_bytes: 20 * MB, ..UNPUBLISHED },
        // https://docs.mistral.ai/capabilities/vision (read 2026-12-26).
        // The image count varies by model. Use our own count ceiling.
        "api.mistral.ai" => Limits { side: 10_000, ..UNPUBLISHED },
        // https://docs.fireworks.ai/guides/querying-vision-language-models (read 2026-12-26).
        // Stay strictly under 10 MB, counting the full data URIs where used.
        "api.fireworks.ai" => Limits { count: 120, picture_bytes: 10 * MB - 1, ..UNPUBLISHED },
        // https://platform.kimi.ai/docs/guide/use-kimi-vision-model (read 2026-12-26).
        // No limit on the count.
        "api.moonshot.ai" => Limits { count: usize::MAX, request_bytes: 100 * MB, ..UNPUBLISHED },
        _ => COMPATIBLE,
    }
}

/// A picture's width and height; `None` when its bytes don't say, which leaves the service to
/// judge it.
fn dimensions(data: &str) -> Option<(u32, u32)> {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD.decode(data).ok()?;
    image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.into_dimensions().ok()
}

/// The exact bytes built and measured for this attempt, with the names of pictures left out, newest first.
pub(crate) struct Fitted {
    body: String,
    left_out: Vec<String>,
    fingerprints: Vec<u64>,
    too_large: bool,
}

fn fit(req: &TurnRequest<'_>, limits: Limits, user_only: bool, body: impl Fn(&TurnRequest<'_>) -> Value) -> Fitted {
    let mut kept = Vec::new();
    let mut omitted = Vec::new();
    let (mut bytes, mut long) = (0usize, false);
    let total_limit = limits.picture_bytes.min(limits.request_bytes);
    let count_data_uri = user_only && limits.picture_bytes < limits.request_bytes;
    // Start with the newest pictures. Their encoded values are a lower bound on the wire size.
    for (m, msg) in req.messages.iter().enumerate().rev() {
        if user_only && msg.role != Speaker::User {
            continue;
        }
        for (b, block) in msg.blocks.iter().enumerate().rev() {
            let Block::Image { media_type, data, .. } = block else { continue };
            if data.is_empty() {
                continue;
            }
            let picture_bytes = data.len() + if count_data_uri { "data:;base64,".len() + media_type.len() } else { 0 };
            if kept.len() >= limits.count || picture_bytes > total_limit.saturating_sub(bytes) {
                omitted.push((m, b));
                continue;
            }
            let size = dimensions(data);
            let side = size.map_or(0, |(w, h)| w.max(h));
            let too_small = size.is_some_and(|(w, h)| w.min(h) < limits.least.0 || u64::from(w) * u64::from(h) < limits.least.1);
            let too_many_for_its_size = limits.many.is_some_and(|(from, most)| kept.len() + 1 >= from && (long || side > most));
            if too_small || side > limits.side || too_many_for_its_size {
                omitted.push((m, b));
            } else {
                kept.push((m, b));
                bytes += picture_bytes;
                long |= limits.many.is_some_and(|(_, most)| side > most);
            }
        }
    }

    let mut messages = Cow::Borrowed(req.messages);
    let replace = |messages: &mut Cow<'_, [Msg]>, (m, b): (usize, usize)| {
        let Block::Image { name, .. } = &req.messages[m].blocks[b] else { return };
        let name = short_picture_name(name);
        messages.to_mut()[m].blocks[b] =
            Block::Text { text: format!("[A picture was left out of this request ({name}): it is over the limits on a request's pictures.]") };
    };
    for &position in &omitted {
        replace(&mut messages, position);
    }
    let (body, too_large) = loop {
        let candidate = body(&TurnRequest { messages: &messages, ..req.clone() });
        // These bytes are the ones sent, including all omission notes.
        let wire = candidate.to_string();
        let over = wire.len().saturating_sub(limits.request_bytes);
        if over == 0 || kept.is_empty() {
            break (wire, over != 0);
        }
        // Remove an oldest-first batch to avoid reserializing a large body for every picture.
        // Only the next measured body decides whether the request fits.
        let mut removed = 0usize;
        while removed < over {
            let Some((m, b)) = kept.pop() else { break };
            if let Block::Image { data, .. } = &req.messages[m].blocks[b] {
                removed += data.len();
            }
            replace(&mut messages, (m, b));
            omitted.push((m, b));
        }
    };
    omitted.sort_unstable_by(|a, b| b.cmp(a));
    let (left_out, fingerprints) = omitted
        .into_iter()
        .filter_map(|(m, b)| match &req.messages[m].blocks[b] {
            Block::Image { name, data, .. } => {
                let mut fingerprint = DefaultHasher::new();
                (name, data).hash(&mut fingerprint);
                Some((name.clone(), fingerprint.finish()))
            }
            _ => None,
        })
        .unzip();
    Fitted { body, left_out, fingerprints, too_large }
}

/// Bound the displayed name in both the request and the feed.
fn short_picture_name(name: &str) -> Cow<'_, str> {
    // Budget for the name in JSON, including the ellipsis when truncated.
    const NAME_BYTES: usize = 64;
    let mut bytes = 0;
    let mut end = 0;
    for (index, ch) in name.char_indices() {
        bytes += match ch {
            '"' | '\\' | '\n' | '\r' | '\t' | '\x08' | '\x0c' => 2,
            '\0'..='\x1f' => 6,
            _ => ch.len_utf8(),
        };
        if bytes > NAME_BYTES {
            return Cow::Owned(format!("{}…", &name[..end]));
        }
        if bytes <= NAME_BYTES - '…'.len_utf8() {
            end = index + ch.len_utf8();
        }
    }
    Cow::Borrowed(name)
}

/// Omission notices already sent to the feed for this backend, shared by turns and summaries.
#[derive(Clone, Default)]
pub(crate) struct Omissions {
    shown: HashMap<u64, usize>,
}

impl Omissions {
    pub(crate) fn say(&mut self, service: &str, left_out: &[String], fingerprints: &[u64], on_delta: &mut dyn FnMut(Delta)) {
        let mut counts = HashMap::new();
        let mut pictures = Vec::new();
        for (name, &fingerprint) in left_out.iter().zip(fingerprints) {
            let count = counts.entry(fingerprint).or_insert(0);
            *count += 1;
            if self.shown.get(&fingerprint).is_none_or(|shown| *count > *shown) {
                pictures.push(short_picture_name(name));
            }
        }
        if !pictures.is_empty() {
            on_delta(Delta::Status(format!("Not sent to {service}, over the limits on a request's pictures: {}.", pictures.join(", "))));
            for (fingerprint, count) in counts {
                let shown = self.shown.entry(fingerprint).or_default();
                *shown = (*shown).max(count);
            }
        }
    }
}

impl Fitted {
    /// Says what was left out, then returns the body to send. A stop made meanwhile wins over a
    /// body that is too large.
    pub(crate) fn checked_body(self, service: &str, told: &mut Omissions, on_delta: &mut dyn FnMut(Delta), stop: &Stop) -> Result<String, ToolError> {
        told.say(service, &self.left_out, &self.fingerprints, on_delta);
        stop.check().map_err(|e| e.with_details(json!({ crate::http::UNSENT_KEY: true })))?;
        if self.too_large {
            return Err(ToolError::invalid(crate::REQUEST_TOO_LARGE_MESSAGE).with_details(json!({ crate::http::UNSENT_KEY: true })));
        }
        Ok(self.body)
    }
}

/// Fit the body for the Messages API.
pub(crate) fn for_anthropic(req: &TurnRequest<'_>, base_url: &str, model: &str, body: impl Fn(&TurnRequest<'_>) -> Value) -> Fitted {
    fit(req, service_limits(base_url, model), false, body)
}

/// Fit the body for Chat Completions.
pub(crate) fn for_openai_style(req: &TurnRequest<'_>, base_url: &str, model: &str, body: impl Fn(&TurnRequest<'_>) -> Value) -> Fitted {
    fit(req, service_limits(base_url, model), true, body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Effort;
    use craft_anything_engine::ai_requests::RequestType;

    fn picture(name: &str, width: u32, height: u32) -> Block {
        let mut file = std::io::Cursor::new(Vec::new());
        image::DynamicImage::from(image::GrayImage::new(width, height)).write_to(&mut file, image::ImageFormat::Png).unwrap();
        Block::image(name, &file.into_inner()).unwrap()
    }

    fn left_out(blocks: Vec<Block>, limits: Limits) -> Vec<String> {
        let messages = [Msg { role: Speaker::User, blocks }];
        let request = TurnRequest { system: "S", messages: &messages, tools: &[], effort: Effort::Low, max_tokens: 1, tag: Default::default() };
        let model = crate::anthropic::Anthropic::new(None, String::new(), "claude");
        fit(&request, limits, false, |req| model.body(req)).left_out
    }

    /// #3327: a total in bytes, for the pictures or for the whole request, drops the oldest; a
    /// picture's own dimensions can rule it out.
    #[test]
    fn sizes_and_dimensions_bound_what_is_sent() {
        let two = || vec![picture("old.png", 32, 32), picture("new.png", 32, 32)];
        let Block::Image { data, .. } = picture("one.png", 32, 32) else { panic!("not a picture") };
        let room_for_one = data.len() * 3 / 2;
        assert_eq!(left_out(two(), Limits { picture_bytes: room_for_one, ..UNPUBLISHED }), ["old.png"]);
        // The rest of the request counts against its limit too.
        let messages = [Msg { role: Speaker::User, blocks: two() }];
        let system = "s".repeat(data.len());
        let request = TurnRequest { system: &system, messages: &messages, tools: &[], effort: Effort::Low, max_tokens: 1, tag: Default::default() };
        let model = crate::anthropic::Anthropic::new(None, String::new(), "claude");
        let limit = model.body(&request).to_string().len() - 1;
        assert_eq!(fit(&request, Limits { request_bytes: limit, ..UNPUBLISHED }, false, |req| model.body(req)).left_out, ["old.png"]);

        let shapes = vec![picture("wide.png", 9000, 8), picture("speck.png", 4, 4), picture("fine.png", 64, 64)];
        assert_eq!(left_out(shapes, Limits { side: 8000, least: (8, 512), ..UNPUBLISHED }), ["speck.png", "wide.png"]);
    }

    #[test]
    fn selection_keeps_newest_when_service_limits_are_exceeded() {
        let blocks = (0..101).map(|i| picture(&format!("shot-{i}.png"), 8, 8)).collect();
        assert_eq!(left_out(blocks, COMPATIBLE), ["shot-0.png"]);
        let mut blocks = vec![picture("wide.png", 3200, 8)];
        blocks.extend((0..24).map(|i| picture(&format!("shot-{i}.png"), 8, 8)));
        assert_eq!(left_out(blocks, ANTHROPIC), ["wide.png"]);
        let mut blocks = (0..24).map(|i| picture(&format!("shot-{i}.png"), 8, 8)).collect::<Vec<_>>();
        blocks.push(picture("wide.png", 3200, 8));
        assert_eq!(left_out(blocks, ANTHROPIC).len(), 5);
    }

    #[test]
    fn groq_count_limit_is_applied_before_sending_and_announced() {
        let base = "https://api.groq.com/openai/v1";
        let model = crate::openai::OpenAi::compatible("Groq", base, None, "qwen/qwen3.8-27b");
        let blocks = (0..5).map(|i| picture(&format!("shot-{i}.png"), 8, 8)).collect();
        let messages = [Msg { role: Speaker::User, blocks }];
        let request = TurnRequest { system: "S", messages: &messages, tools: &[], effort: Effort::Low, max_tokens: 1, tag: Default::default() };
        let fitted = for_openai_style(&request, base, &model.model, |req| model.body(req));
        assert_eq!(fitted.left_out, ["shot-1.png", "shot-0.png"]);
        let mut notices = Vec::new();
        let body = fitted
            .checked_body(
                "Groq",
                &mut Omissions::default(),
                &mut |delta| {
                    if let Delta::Status(line) = delta {
                        notices.push(line);
                    }
                },
                &Stop::default(),
            )
            .unwrap();
        let body: Value = serde_json::from_str(&body).unwrap();
        let parts = body["messages"].as_array().unwrap().last().unwrap()["content"].as_array().unwrap();
        assert_eq!(parts.iter().filter(|part| part["type"] == "image_url").count(), 3);
        assert!(notices.iter().any(|line| line.contains("shot-0.png") && line.contains("shot-1.png")));
    }

    /// Each service is held to its own limits, by its address.
    #[test]
    fn limits_are_told_apart_by_address() {
        let gemini = service_limits(crate::openai::GEMINI_BASE, "gemini");
        let own = service_limits("http://127.0.0.1:11434/v1", "llava");
        assert!(gemini.request_bytes < own.request_bytes);
        assert!(service_limits(crate::openai::OPENAI_BASE, "gpt").count > own.count);
    }

    mod review_regressions {
        use super::*;
        use crate::model::ToolDef;

        fn request(messages: &[Msg]) -> TurnRequest<'_> {
            TurnRequest { system: "S", messages, tools: &[], effort: Effort::Low, max_tokens: 10, tag: Default::default() }
        }

        #[test]
        fn serializes_the_real_body_to_fit_photos() {
            let messages = [Msg {
                role: Speaker::User,
                blocks: vec![
                    Block::Image { name: "restored.png".into(), media_type: "image/png".into(), data: String::new() },
                    picture("old.png", 64, 64),
                    picture("new.png", 64, 64),
                ],
            }];
            let tools = [ToolDef { name: "look".into(), description: "Look for \"text\" and a newline\n".into(), schema: json!({ "type": "object" }) }];
            let system = "\n\\\"".repeat(128);
            let req = TurnRequest { system: &system, tools: &tools, ..request(&messages) };
            let anthropic = crate::anthropic::Anthropic::new(None, String::new(), "claude");
            let openai = crate::openai::OpenAi::official(None, String::new(), "gpt");
            let mut react = openai.clone();
            react.react = true;
            assert_body_fits(&req, "Anthropic", false, |req| anthropic.body(req));
            assert_body_fits(&req, "OpenAI", true, |req| openai.body(req));
            assert_body_fits(&req, "OpenAI ReAct", true, |req| react.body(req));
        }

        fn assert_body_fits(req: &TurnRequest<'_>, service: &str, user_only: bool, body: impl Fn(&TurnRequest<'_>) -> Value) {
            let original = body(req).to_string();
            let limits = Limits { request_bytes: original.len(), ..UNPUBLISHED };
            let unchanged = fit(req, limits, user_only, &body);
            assert_eq!(unchanged.body.to_string(), original, "{service} changed a body that fits");
            assert!(unchanged.left_out.is_empty(), "{service} omitted an image from a body that fits");

            let limits = Limits { request_bytes: original.len() - 1, ..limits };
            let fitted = fit(req, limits, user_only, body);
            let wire = fitted.body.to_string();
            assert!(wire.len() <= limits.request_bytes, "{service} sent {} bytes with a {}-byte cap", wire.len(), limits.request_bytes);
            assert_eq!(fitted.left_out, ["old.png"]);
            assert!(wire.contains("restored.png") && wire.contains("old.png"));
        }

        #[test]
        fn refuses_to_send_when_escaped_text_alone_is_too_large() {
            let messages = [Msg { role: Speaker::User, blocks: vec![picture("only.png", 64, 64)] }];
            let anthropic = crate::anthropic::Anthropic::new(None, String::new(), "claude");
            let system = "\n".repeat(1024);
            let cap = anthropic.body(&TurnRequest { system: &"s".repeat(system.len()), ..request(&messages) }).to_string().len();
            let req = TurnRequest { system: &system, ..request(&messages) };
            let fitted = fit(&req, Limits { request_bytes: cap, ..UNPUBLISHED }, false, |req| anthropic.body(req));
            assert_eq!(fitted.left_out, ["only.png"]);
            let error = fitted.checked_body("Anthropic", &mut Omissions::default(), &mut |_| {}, &Stop::default()).unwrap_err();
            assert_eq!(error.message, crate::REQUEST_TOO_LARGE_MESSAGE);
            assert_eq!(error.details, Some(json!({ crate::http::UNSENT_KEY: true })));
        }

        #[test]
        fn recognizes_openai_and_gemini_by_exact_normalized_host() {
            for (canonical, spelling, lookalike) in [
                (crate::openai::OPENAI_BASE, " https://API.OPENAI.COM/ ", "https://api.openai.com.example/v1"),
                (
                    crate::openai::GEMINI_BASE,
                    " https://GENERATIVELANGUAGE.GOOGLEAPIS.COM/v1beta/openai/ ",
                    "https://generativelanguage.googleapis.com.example/v1beta/openai",
                ),
            ] {
                let official = service_limits(canonical, "");
                let normalized = service_limits(spelling, "");
                assert_eq!((normalized.count, normalized.request_bytes), (official.count, official.request_bytes), "{spelling}");
                assert_eq!(service_limits(lookalike, ""), COMPATIBLE);
                assert_ne!(official, COMPATIBLE, "{canonical}");
            }
        }

        #[test]
        fn normalizes_all_published_openai_style_hosts() {
            for host in ["api.anthropic.com", "api.deepseek.com", "api.x.ai", "api.groq.com", "api.mistral.ai", "api.fireworks.ai", "api.moonshot.ai"] {
                let profile = |url: &str| {
                    let l = service_limits(url, "");
                    (l.count, l.request_bytes, l.picture_bytes, l.side, l.many, l.least)
                };
                let fallback = profile("https://example.test");
                let canonical = profile(&format!("https://{host}"));
                assert_ne!(canonical, fallback, "{host}");
                for url in [
                    format!("https://{host}:443"),
                    format!("https://{host}?query"),
                    format!("https://{host}#frag"),
                    format!("https://user@{host}"),
                    format!("https://{}/", host.to_ascii_uppercase()),
                ] {
                    assert_eq!(profile(&url), canonical, "{url}");
                }
                for url in
                    [format!("http://{host}"), format!("https://{host}.example"), format!("https://{host}."), format!("https://example.test?user@{host}")]
                {
                    assert_eq!(profile(&url), fallback, "{url}");
                }
            }
        }

        #[test]
        fn fireworks_drops_an_image_at_the_published_exclusive_limit() {
            use crate::model::MAX_IMAGE_BYTES;
            let mut png = std::io::Cursor::new(Vec::new());
            image::DynamicImage::from(image::GrayImage::new(8, 8)).write_to(&mut png, image::ImageFormat::Png).unwrap();
            let mut png = png.into_inner();
            // Fill the encoded budget without changing the picture header.
            png.resize(MAX_IMAGE_BYTES, 0);
            let base = "https://api.fireworks.ai/inference/v1";
            let model = crate::openai::OpenAi::compatible("Fireworks", base, None, "m");
            let full = Block::image("new.png", &png).unwrap();
            let pair = |old: &[u8]| [Msg { role: Speaker::User, blocks: vec![Block::image("old.png", old).unwrap(), full.clone()] }];
            let url_bytes = |body: &Value| {
                body["messages"].as_array().unwrap().last().unwrap()["content"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|part| part["image_url"]["url"].as_str())
                    .map(str::len)
                    .sum::<usize>()
            };
            let excess = url_bytes(&model.body(&request(&pair(&png)))) - 10 * MB;
            let at_limit = MAX_IMAGE_BYTES - excess / 4 * 3; // Base64 uses four bytes per group of three.
            let below = pair(&png[..at_limit - 3]);
            let original = model.body(&request(&below));
            assert!(url_bytes(&original) < 10 * MB);
            let kept = for_openai_style(&request(&below), base, "m", |req| model.body(req));
            assert_eq!(kept.body.to_string(), original.to_string());
            assert!(kept.left_out.is_empty());

            let boundary = pair(&png[..at_limit]);
            assert_eq!(url_bytes(&model.body(&request(&boundary))), 10 * MB);
            let fitted = for_openai_style(&request(&boundary), base, "m", |req| model.body(req));
            assert_eq!(fitted.left_out, ["old.png"]);
            assert!(url_bytes(&serde_json::from_str(&fitted.body).unwrap()) < 10 * MB);
        }

        #[test]
        fn shortens_long_omission_names_in_the_request_and_feed() {
            let model = crate::openai::OpenAi::official(None, String::new(), "gpt");
            for character in ['é', '\x01'] {
                let name = format!("xy{}.png", character.to_string().repeat(1024));
                let messages = [Msg { role: Speaker::User, blocks: vec![picture(&name, 1, 1)] }];
                let req = request(&messages);
                let original = model.body(&req).to_string();
                let limits = Limits { request_bytes: original.len() - 1, ..UNPUBLISHED };
                let fitted = fit(&req, limits, true, |req| model.body(req));
                let mut statuses = Vec::new();
                let body = fitted.checked_body("OpenAI", &mut Omissions::default(), &mut |d| statuses.push(d), &Stop::default()).unwrap();
                assert!(body.len() < original.len());
                let body: Value = serde_json::from_str(&body).unwrap();
                let [Delta::Status(status)] = statuses.as_slice() else { panic!("expected one omission notice") };
                let shown = status.split_once(": ").unwrap().1.strip_suffix("….").unwrap();
                assert!(!shown.is_empty() && shown.len() < name.len() && name.starts_with(shown));
                let note = body["messages"].as_array().unwrap().last().unwrap()["content"].as_str().unwrap();
                assert!(note.contains(&format!("({shown}…)")));
            }
        }

        #[test]
        fn compatible_anthropic_endpoints_have_a_smaller_request_budget() {
            let official = service_limits(crate::anthropic::DEFAULT_BASE, "claude");
            let compatible = service_limits("https://bedrock-proxy.example/v1", "claude");
            assert!(compatible.request_bytes < official.request_bytes);
        }

        #[test]
        fn deepseek_uses_its_picture_limits_in_both_request_formats() {
            let base = "https://api.deepseek.com";
            let model = "deepseek-flash";
            let messages_base = format!("{base}/anthropic");
            let messages_api = crate::anthropic::Anthropic::new(Some(&messages_base), String::new(), model);
            let completions = crate::openai::OpenAi::compatible("DeepSeek", base, None, model);
            let small = picture("small.png", 32, 32);
            let wide = picture("wide.png", 4097, 8);
            let mut blocks = vec![small.clone(); 14];
            blocks.push(wide);
            let messages = [Msg { role: Speaker::User, blocks: blocks.clone() }];
            let req = request(&messages);

            let messages_fit = for_anthropic(&req, &messages_base, model, |req| messages_api.body(req));
            let completions_fit = for_openai_style(&req, base, model, |req| completions.body(req));
            assert_eq!(messages_fit.left_out, ["small.png"]);
            assert_eq!(completions_fit.left_out, messages_fit.left_out);

            blocks.remove(0);
            let messages = [Msg { role: Speaker::User, blocks }];
            let req = request(&messages);
            let fitted = for_anthropic(&req, &messages_base, model, |req| messages_api.body(req));
            assert!(fitted.left_out.is_empty());
            assert_eq!(fitted.body.to_string(), messages_api.body(&req).to_string());
        }

        #[test]
        fn claude_picture_budget_uses_the_model_context_window() {
            let base = crate::anthropic::DEFAULT_BASE;
            let blocks = vec![picture("small.png", 32, 32); 601];
            let messages = [Msg { role: Speaker::User, blocks }];
            let req = request(&messages);
            for (model, count) in [("claude-fable-5-2", 600), ("claude-haiku-4-5", 100), ("unknown", 100)] {
                let anthropic = crate::anthropic::Anthropic::new(None, String::new(), model);
                let fitted = for_anthropic(&req, base, model, |req| anthropic.body(req));
                assert_eq!(messages[0].blocks.len() - fitted.left_out.len(), count, "{model}");
            }

            let model = "claude-fable-5-2";
            let anthropic = crate::anthropic::Anthropic::new(None, String::new(), model);
            let mut blocks = vec![picture("small.png", 32, 32); 19];
            blocks.insert(0, picture("wide.png", 8000, 8));
            let messages = [Msg { role: Speaker::User, blocks: blocks.clone() }];
            let req = request(&messages);
            let fitted = for_anthropic(&req, base, model, |req| anthropic.body(req));
            assert_eq!(fitted.body.to_string(), anthropic.body(&req).to_string());

            blocks.push(picture("safe.png", 3000, 8));
            let messages = [Msg { role: Speaker::User, blocks }];
            let fitted = for_anthropic(&request(&messages), base, model, |req| anthropic.body(req));
            assert_eq!(fitted.left_out, ["wide.png"]);
        }

        fn emit_notice(kind: RequestType, blocks: Vec<Block>, told: &mut Omissions, statuses: &mut Vec<String>) {
            let messages = [Msg { role: Speaker::User, blocks }];
            let req = request(&messages);
            let req = TurnRequest { tag: req.tag.new_request(kind), ..req };
            let fitted = fit(&req, Limits { count: 0, ..UNPUBLISHED }, false, |_| json!({}));
            fitted
                .checked_body(
                    "Anthropic",
                    told,
                    &mut |delta| {
                        if let Delta::Status(text) = delta {
                            statuses.push(text);
                        }
                    },
                    &Stop::default(),
                )
                .unwrap();
        }

        #[test]
        fn changed_omission_beyond_the_third_name_is_announced() {
            // Fitting visits the youngest picture first, making the first name here fourth in the feed.
            let mut told = Omissions::default();
            let mut statuses = Vec::new();
            emit_notice(RequestType::ModelReply, ["old.png", "a.png", "b.png", "c.png"].map(|name| picture(name, 32, 32)).into(), &mut told, &mut statuses);
            emit_notice(RequestType::ModelReply, ["new.png", "a.png", "b.png", "c.png"].map(|name| picture(name, 32, 32)).into(), &mut told, &mut statuses);
            let [first, second] = statuses.as_slice() else { panic!("expected two notices: {statuses:?}") };
            for name in ["a.png", "b.png", "c.png", "old.png"] {
                assert!(first.contains(name), "{first} does not identify {name}");
            }
            assert!(second.contains("new.png"), "{second} does not identify new.png");
            for name in ["a.png", "b.png", "c.png", "old.png"] {
                assert!(!second.contains(name), "{second} repeats {name}");
            }
        }

        #[test]
        fn summary_does_not_repeat_a_turns_notice() {
            let mut told = Omissions::default();
            let mut statuses = Vec::new();
            emit_notice(RequestType::ModelReply, ["old.png"].map(|name| picture(name, 32, 32)).into(), &mut told, &mut statuses);
            emit_notice(RequestType::Summary, ["old.png"].map(|name| picture(name, 32, 32)).into(), &mut told, &mut statuses);
            assert_eq!(statuses.len(), 1, "{statuses:?}");

            emit_notice(RequestType::Summary, ["old.png", "new.png"].map(|name| picture(name, 32, 32)).into(), &mut told, &mut statuses);
            emit_notice(RequestType::ModelReply, ["new.png"].map(|name| picture(name, 32, 32)).into(), &mut told, &mut statuses);
            assert_eq!(statuses.len(), 2, "{statuses:?}");
            assert!(statuses[1].contains("new.png") && !statuses[1].contains("old.png"), "{statuses:?}");

            // A different file can have the same name as one already mentioned in the feed.
            for _ in 0..2 {
                emit_notice(RequestType::ModelReply, vec![picture("new.png", 64, 32)], &mut told, &mut statuses);
            }
            assert_eq!(statuses.len(), 3, "{statuses:?}");
            assert!(statuses[2].contains("new.png"), "{statuses:?}");
        }
    }
}
