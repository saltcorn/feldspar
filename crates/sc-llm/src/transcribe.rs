//! Speech to text: audio in, text out (TODO TR1.2), for `llm.transcribe()` in
//! a code body.
//!
//! One request to the provider's `/audio/transcriptions` (see `endpoint.rs`
//! for what the non-chat calls share). Unlike the others it is not JSON: the
//! audio goes as a file part of a `multipart/form-data` body.
//!
//! ```text
//! POST {base_url}/audio/transcriptions
//!   file=@dictation.webm  model=gpt-4o-transcribe  language=en
//!   prompt=…  response_format=json
//! → { "text": "…", "usage": { "type": "tokens", "input_tokens": 120, … } }
//!   or { "text": "…", "usage": { "type": "duration", "seconds": 9 } }
//! ```
//!
//! **The file name matters.** OpenAI decides the audio's format by the name's
//! extension, not the part's content type, so a name is always sent with the
//! extension of the format the audio is in: the name given, else one from the
//! media type, else one from the audio's first bytes.
//!
//! Costed per minute when the model has that price and the host said how long
//! the audio was, else by the tokens it reported; a host that reports neither
//! has an unknown cost.

use std::time::Duration;

use sc_error::{Error, Result};
use serde_json::Value as Json;

use crate::def::LlmProviderDef;
use crate::endpoint::{Endpoint, ModelCall, read_usage};
use crate::model::{LlmModelDef, ModelKind};

/// How long transcribing one file may take.
const TRANSCRIPTION_TIMEOUT: Duration = Duration::from_secs(300);

/// The largest audio file sent in one call: OpenAI's limit.
pub const MAX_TRANSCRIPTION_BYTES: usize = 25 * 1024 * 1024;

/// The audio formats a transcription takes, by file extension, with the media
/// type each is sent as. `webm`, `ogg` and `m4a` are what a browser's
/// `MediaRecorder` makes.
const FORMATS: [(&str, &str); 9] = [
    ("webm", "audio/webm"),
    ("ogg", "audio/ogg"),
    ("wav", "audio/wav"),
    ("mp3", "audio/mpeg"),
    ("m4a", "audio/mp4"),
    ("mp4", "audio/mp4"),
    ("mpga", "audio/mpeg"),
    ("mpeg", "audio/mpeg"),
    ("flac", "audio/flac"),
];

/// What to transcribe and how. Every option is the model's default when
/// `None`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TranscriptionRequest {
    /// The audio file's bytes.
    pub audio: Vec<u8>,
    /// Its file name; only the extension is read, to tell the format.
    pub filename: Option<String>,
    /// Its media type, as a browser reports it (`audio/webm;codecs=opus`).
    pub mime: Option<String>,
    /// The language spoken, as an ISO-639-1 code (`en`), which makes the
    /// transcription faster and more accurate.
    pub language: Option<String>,
    /// Text to steer the transcription: the previous sentence, or the
    /// spelling of names it will hear.
    pub prompt: Option<String>,
}

impl TranscriptionRequest {
    /// Transcribe `audio`, its format told from its bytes.
    pub fn new(audio: impl Into<Vec<u8>>) -> TranscriptionRequest {
        TranscriptionRequest {
            audio: audio.into(),
            ..TranscriptionRequest::default()
        }
    }

    /// Check what can be checked without asking: some audio, not too much,
    /// in a format that can be named.
    pub fn check(&self) -> Result<()> {
        if self.audio.is_empty() {
            return Err(Error::invalid("a transcription needs some audio"));
        }
        if self.audio.len() > MAX_TRANSCRIPTION_BYTES {
            return Err(Error::invalid(format!(
                "a transcription takes at most {} MB of audio a call; this is {:.1} MB",
                MAX_TRANSCRIPTION_BYTES / (1024 * 1024),
                self.audio.len() as f64 / (1024.0 * 1024.0)
            )));
        }
        self.format().map(|_| ())
    }

    /// The audio's format, as a file extension of [`FORMATS`]: from the file
    /// name, else the media type, else the bytes. A media type that is not
    /// audio is refused, and so is audio whose format nothing tells.
    fn format(&self) -> Result<&'static str> {
        if let Some(name) = set(&self.filename)
            && let Some((_, ext)) = name.rsplit_once('.')
            && let Some(format) = known(&ext.to_ascii_lowercase())
        {
            return Ok(format);
        }
        if let Some(mime) = set(&self.mime) {
            let essence = mime
                .split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            let Some((top, sub)) = essence.split_once('/') else {
                return Err(not_audio(mime));
            };
            if top != "audio" && top != "video" {
                return Err(not_audio(mime));
            }
            let format = match sub {
                "x-wav" | "wave" | "vnd.wave" => Some("wav"),
                "x-m4a" | "aac" => Some("m4a"),
                "mp3" => Some("mp3"),
                "x-flac" => Some("flac"),
                "opus" => Some("ogg"),
                other => FORMATS
                    .iter()
                    .find(|(ext, m)| *ext == other || m.ends_with(&format!("/{other}")))
                    .map(|(ext, _)| *ext),
            };
            if let Some(format) = format {
                return Ok(format);
            }
        }
        sniff(&self.audio).ok_or_else(|| {
            Error::invalid(format!(
                "the audio's format could not be told from its bytes; pass its `mime` or a \
                 `filename` ending in one of: {}",
                FORMATS.map(|(ext, _)| ext).join(", ")
            ))
        })
    }

    /// The multipart body for `model`, the audio sent as `audio.<format>`.
    fn form(&self, model: &str) -> Result<reqwest::multipart::Form> {
        let format = self.format()?;
        let mime = FORMATS
            .iter()
            .find(|(ext, _)| *ext == format)
            .map_or("application/octet-stream", |(_, m)| m);
        let file = reqwest::multipart::Part::bytes(self.audio.clone())
            .file_name(format!("audio.{format}"))
            .mime_str(mime)
            .map_err(|e| Error::msg(format!("transcribe: the audio's media type: {e}")))?;
        let mut form = reqwest::multipart::Form::new()
            .part("file", file)
            .text("model", model.to_owned())
            .text("response_format", "json");
        if let Some(language) = set(&self.language) {
            form = form.text("language", language.to_owned());
        }
        if let Some(prompt) = set(&self.prompt) {
            form = form.text("prompt", prompt.to_owned());
        }
        Ok(form)
    }
}

/// Transcribed audio.
#[derive(Debug, Clone, PartialEq)]
pub struct Transcript {
    /// What was said.
    pub text: String,
    /// How long the audio was, in seconds, when the host said.
    pub seconds: Option<f64>,
    /// What the call used and cost.
    pub call: ModelCall,
}

/// Transcribe `request`'s audio with transcription model `model` of
/// `provider`, costed per minute or by its tokens.
///
/// Refused before anything is sent for a request
/// [`TranscriptionRequest::check`] refuses, a model of another kind, and an
/// Anthropic provider; afterwards, for a reply that is not JSON or has no
/// text.
pub async fn transcribe(
    provider: &LlmProviderDef,
    model: &LlmModelDef,
    request: &TranscriptionRequest,
) -> Result<Transcript> {
    const DOING: &str = "transcribe audio";
    request.check()?;
    let endpoint = Endpoint::new(
        provider,
        model,
        ModelKind::Transcription,
        TRANSCRIPTION_TIMEOUT,
    )?;
    let form = request.form(endpoint.model())?;
    let (bytes, _) = endpoint
        .post_multipart("/audio/transcriptions", form, DOING)
        .await?;
    let reply = endpoint.json(&bytes, DOING)?;
    let Some(text) = reply.get("text").and_then(Json::as_str) else {
        return Err(endpoint.failed(DOING, &"the reply has no text"));
    };
    let seconds = read_seconds(&reply);
    let usage = read_usage(&reply);
    let cost = model.prices().transcription_cost(seconds, &usage);
    #[allow(
        clippy::cast_possible_truncation,
        reason = "a duration read_seconds checked is finite and non-negative; saturates at \
                  u64::MAX"
    )]
    let units = seconds.map_or(0, |s| s.ceil() as u64);
    Ok(Transcript {
        text: text.trim().to_owned(),
        seconds,
        call: endpoint.finish(usage, units, cost),
    })
}

/// How long the audio was, by what the reply says: OpenAI's
/// `usage: { type: "duration", seconds }`, or the top-level `duration` of a
/// `verbose_json` reply, which some OpenAI-compatible hosts send for `json`
/// too.
fn read_seconds(reply: &Json) -> Option<f64> {
    let usage = reply.get("usage");
    usage
        .filter(|u| u.get("type").and_then(Json::as_str) == Some("duration"))
        .and_then(|u| u.get("seconds"))
        .or_else(|| reply.get("duration"))
        .and_then(Json::as_f64)
        .filter(|s| s.is_finite() && *s >= 0.0)
}

/// The format `ext` names, when it is one a transcription takes.
fn known(ext: &str) -> Option<&'static str> {
    FORMATS.iter().find(|(e, _)| *e == ext).map(|(e, _)| *e)
}

/// The format audio is in, by its first bytes, for the formats a browser or a
/// phone records in.
fn sniff(audio: &[u8]) -> Option<&'static str> {
    let at = |offset: usize, magic: &[u8]| audio.get(offset..offset + magic.len()) == Some(magic);
    if at(0, b"RIFF") && at(8, b"WAVE") {
        Some("wav")
    } else if at(0, b"OggS") {
        Some("ogg")
    } else if at(0, &[0x1A, 0x45, 0xDF, 0xA3]) {
        Some("webm")
    } else if at(0, b"fLaC") {
        Some("flac")
    } else if at(4, b"ftyp") {
        Some("m4a")
    } else if at(0, b"ID3") || (audio.len() > 1 && audio[0] == 0xFF && audio[1] & 0xE0 == 0xE0) {
        Some("mp3")
    } else {
        None
    }
}

fn not_audio(mime: &str) -> Error {
    Error::invalid(format!(
        "`{mime}` is not audio; a transcription takes one of: {}",
        FORMATS.map(|(ext, _)| ext).join(", ")
    ))
}

/// An option's value, when it is set and not blank.
fn set(value: &Option<String>) -> Option<&str> {
    value.as_deref().map(str::trim).filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const WEBM: &[u8] = &[0x1A, 0x45, 0xDF, 0xA3, 0, 0, 0, 0];

    #[test]
    fn the_format_comes_from_the_name_then_the_media_type_then_the_bytes() {
        let named = TranscriptionRequest {
            filename: Some("Memo.M4A".into()),
            mime: Some("audio/webm".into()),
            ..TranscriptionRequest::new(WEBM)
        };
        assert_eq!(named.format().unwrap(), "m4a");
        let typed = TranscriptionRequest {
            filename: Some("upload".into()),
            mime: Some("audio/webm;codecs=opus".into()),
            ..TranscriptionRequest::new(b"....".to_vec())
        };
        assert_eq!(typed.format().unwrap(), "webm");
        for (mime, format) in [
            ("audio/mpeg", "mp3"),
            ("audio/x-wav", "wav"),
            ("video/mp4", "m4a"),
            ("audio/ogg", "ogg"),
        ] {
            let r = TranscriptionRequest {
                mime: Some(mime.into()),
                ..TranscriptionRequest::new(b"x".to_vec())
            };
            assert_eq!(r.format().unwrap(), format, "{mime}");
        }
        for (bytes, format) in [
            (b"RIFF\0\0\0\0WAVEfmt ".to_vec(), "wav"),
            (b"OggS\0\x02".to_vec(), "ogg"),
            (WEBM.to_vec(), "webm"),
            (b"fLaC\0".to_vec(), "flac"),
            (b"\0\0\0\x20ftypM4A ".to_vec(), "m4a"),
            (b"ID3\x04".to_vec(), "mp3"),
            (vec![0xFF, 0xFB, 0x90], "mp3"),
        ] {
            assert_eq!(TranscriptionRequest::new(bytes).format().unwrap(), format);
        }
    }

    #[test]
    fn what_cannot_work_is_refused_before_asking() {
        let err = TranscriptionRequest::default().check().unwrap_err();
        assert!(err.to_string().contains("needs some audio"), "{err}");
        let big = TranscriptionRequest::new(vec![0u8; MAX_TRANSCRIPTION_BYTES + 1]);
        assert!(big.check().unwrap_err().to_string().contains("25 MB"));
        let image = TranscriptionRequest {
            mime: Some("image/png".into()),
            ..TranscriptionRequest::new(WEBM)
        };
        let err = image.check().unwrap_err().to_string();
        assert!(err.contains("`image/png` is not audio"), "{err}");
        let unknown = TranscriptionRequest::new(b"hello".to_vec());
        let err = unknown.check().unwrap_err().to_string();
        assert!(err.contains("pass its `mime`"), "{err}");
    }

    #[test]
    fn the_seconds_are_read_from_either_shape_of_reply() {
        let duration = json!({ "text": "hi", "usage": { "type": "duration", "seconds": 9 } });
        assert_eq!(read_seconds(&duration), Some(9.0));
        let verbose = json!({ "text": "hi", "duration": 4.25 });
        assert_eq!(read_seconds(&verbose), Some(4.25));
        let tokens = json!({ "text": "hi",
            "usage": { "type": "tokens", "input_tokens": 120, "output_tokens": 8 } });
        assert_eq!(read_seconds(&tokens), None);
        let usage = read_usage(&tokens);
        assert_eq!((usage.input_tokens, usage.output_tokens), (120, 8));
        assert_eq!(read_seconds(&json!({ "text": "hi" })), None);
    }
}
