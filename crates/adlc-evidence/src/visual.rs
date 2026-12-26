//! Visual comparison of screenshots for the opt-in `visual-check` pack (contract §11.2,
//! "Visual-check pack").
//!
//! The pack's commands capture PNG files. The core only decodes, compares and stores them.
//! The comparison is exact integer work on decoded pixels, so two readers of the same files
//! always get the same outcome. No model judges an image.
use crate::{Error, EvidenceKind, EvidenceRef};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The schema of the `visual-check` evidence record.
pub const VISUAL_SCHEMA: &str = "adlc.visual-check/1";
/// The evidence name of the record, and the step of its statement.
pub const VISUAL_EVIDENCE: &str = "visual-check";
/// The most bytes of one PNG file.
pub const MAX_SHOT_BYTES: usize = 8 * 1024 * 1024;
/// The most pixels of one decoded image. It bounds the memory of one decode.
pub const MAX_SHOT_PIXELS: u64 = 16 * 1024 * 1024;
/// The most bytes of distinct PNG files that one run stores.
pub const MAX_RUN_SHOT_BYTES: usize = 64 * 1024 * 1024;

/// A decoded image: 8-bit RGBA rows, top to bottom, with no padding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    rgba: Vec<u8>,
}

fn shot_error(message: impl Into<String>) -> Error {
    Error::new(
        message,
        "Make the capture command write one valid PNG file per shot, then call done again.",
    )
}

impl Image {
    /// An image from 8-bit RGBA bytes. `None` when the length does not match the size.
    pub fn from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        let len = u64::from(width) * u64::from(height) * 4;
        (u64::try_from(rgba.len()).ok() == Some(len)).then(|| {
            let mut image = Self {
                width,
                height,
                rgba,
            };
            image.clear_transparent();
            image
        })
    }

    /// A fully transparent pixel has no color. So two encoders that store different colors
    /// under zero alpha give the same image.
    fn clear_transparent(&mut self) {
        for pixel in self.rgba.chunks_exact_mut(4) {
            if pixel[3] == 0 {
                pixel.copy_from_slice(&[0, 0, 0, 0]);
            }
        }
    }

    /// Paint each mask, clipped to the image, as transparent black.
    fn masked(&self, masks: &[Mask]) -> Self {
        let mut image = self.clone();
        let width = self.width as usize;
        for mask in masks {
            let x0 = mask.x.min(self.width) as usize;
            let y0 = mask.y.min(self.height) as usize;
            let x1 = mask.x.saturating_add(mask.width).min(self.width) as usize;
            let y1 = mask.y.saturating_add(mask.height).min(self.height) as usize;
            for y in y0..y1 {
                image.rgba[(y * width + x0) * 4..(y * width + x1) * 4].fill(0);
            }
        }
        image
    }
}

/// Decode a PNG file to 8-bit RGBA.
///
/// Palette, gray and low-bit images expand to RGBA, and 16-bit samples keep their high byte.
/// An animated PNG gives its default image.
pub fn decode_png(bytes: &[u8]) -> Result<Image, Error> {
    use png::{ColorType, Transformations};
    if bytes.len() > MAX_SHOT_BYTES {
        return Err(shot_error(format!(
            "A screenshot has {} bytes; the limit is {MAX_SHOT_BYTES}.",
            bytes.len()
        )));
    }
    let mut decoder = png::Decoder::new_with_limits(
        std::io::Cursor::new(bytes),
        png::Limits {
            bytes: (MAX_SHOT_PIXELS * 8) as usize,
        },
    );
    decoder.set_transformations(Transformations::normalize_to_color8());
    let bad = |e: png::DecodingError| shot_error(format!("A screenshot is not a valid PNG: {e}."));
    let mut reader = decoder.read_info().map_err(bad)?;
    let (width, height) = reader.info().size();
    if u64::from(width) * u64::from(height) > MAX_SHOT_PIXELS {
        return Err(shot_error(format!(
            "A screenshot has {width}x{height} pixels; the limit is {MAX_SHOT_PIXELS} pixels."
        )));
    }
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| shot_error("A screenshot is too large to decode."))?;
    let mut buffer = vec![0; size];
    let info = reader.next_frame(&mut buffer).map_err(bad)?;
    buffer.truncate(info.buffer_size());
    let channels = match info.color_type {
        ColorType::Grayscale => 1,
        ColorType::GrayscaleAlpha => 2,
        ColorType::Rgb => 3,
        ColorType::Rgba => 4,
        ColorType::Indexed => return Err(shot_error("A screenshot kept its palette.")),
    };
    let row = info.line_size;
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    for line in buffer.chunks_exact(row).take(height as usize) {
        for pixel in line[..width as usize * channels].chunks_exact(channels) {
            rgba.extend_from_slice(&match pixel {
                [g] => [*g, *g, *g, 255],
                [g, a] => [*g, *g, *g, *a],
                [r, g, b] => [*r, *g, *b, 255],
                [r, g, b, a] => [*r, *g, *b, *a],
                _ => unreachable!("chunks_exact gives `channels` samples"),
            });
        }
    }
    Image::from_rgba(width, height, rgba)
        .ok_or_else(|| shot_error("A screenshot has fewer rows than its header says."))
}

/// How much two images may differ and still count as the same.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Tolerance {
    /// The most differing pixels that still count as the same image.
    pub pixels: u64,
    /// The largest difference of one channel that still counts as the same pixel.
    pub channel: u8,
}

/// A rectangle of a shot that the comparison ignores, such as an animation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mask {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// The number of differing pixels of two images of the same size, after `masks`. A pixel
/// differs when one of its channels differs by more than `channel`. `None` when the sizes
/// differ.
pub fn changed_pixels(a: &Image, b: &Image, channel: u8, masks: &[Mask]) -> Option<u64> {
    if (a.width, a.height) != (b.width, b.height) {
        return None;
    }
    let (a, b) = (a.masked(masks), b.masked(masks));
    let count = a
        .rgba
        .chunks_exact(4)
        .zip(b.rgba.chunks_exact(4))
        .filter(|(p, q)| {
            p.iter()
                .zip(q.iter())
                .any(|(x, y)| x.abs_diff(*y) > channel)
        })
        .count();
    Some(count as u64)
}

/// Whether two images differ under `tolerance`: their sizes differ, or more than
/// `tolerance.pixels` pixels differ.
pub fn differs(a: &Image, b: &Image, tolerance: Tolerance, masks: &[Mask]) -> bool {
    changed_pixels(a, b, tolerance.channel, masks).is_none_or(|count| count > tolerance.pixels)
}

/// The outcome of one shot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ShotOutcome {
    /// The base and the change give the same image. No finding.
    Same,
    /// A stable difference: every retake of each side agrees, and the sides differ. A finding.
    Changed,
    /// The change adds a shot that the base does not have. A finding.
    Added,
    /// The change removes a shot that the base has. A finding.
    Removed,
    /// Retakes of one side differ from each other. A warning, never a failure.
    Flaky,
}

impl ShotOutcome {
    /// Whether the outcome is a finding for the reviewer and the owner.
    pub fn is_finding(self) -> bool {
        matches!(self, Self::Changed | Self::Added | Self::Removed)
    }
}

fn unstable(retakes: &[Image], tolerance: Tolerance, masks: &[Mask]) -> bool {
    retakes
        .split_first()
        .is_some_and(|(first, rest)| rest.iter().any(|r| differs(first, r, tolerance, masks)))
}

/// Compare the retakes of one shot. `base` and `head` hold the retakes of each side, in
/// order; an empty side has no such shot.
///
/// 1. When the retakes of one side differ from its first retake, the shot is `flaky`.
/// 2. Otherwise a shot on one side only is `added` or `removed`.
/// 3. Otherwise the first retakes decide: `changed` when they differ, else `same`.
///
/// The second value is the number of differing pixels of the first retakes, when both sides
/// have the shot at the same size.
pub fn compare_shot(
    base: &[Image],
    head: &[Image],
    tolerance: Tolerance,
    masks: &[Mask],
) -> (ShotOutcome, Option<u64>) {
    let count = match (base.first(), head.first()) {
        (Some(a), Some(b)) => changed_pixels(a, b, tolerance.channel, masks),
        _ => None,
    };
    let outcome = if unstable(base, tolerance, masks) || unstable(head, tolerance, masks) {
        ShotOutcome::Flaky
    } else {
        match (base.first(), head.first()) {
            (None, _) => ShotOutcome::Added,
            (_, None) => ShotOutcome::Removed,
            (Some(a), Some(b)) if differs(a, b, tolerance, masks) => ShotOutcome::Changed,
            _ => ShotOutcome::Same,
        }
    };
    (outcome, count)
}

/// The capture of one shot: the PNG bytes of each retake on each side.
#[derive(Debug, Clone, Default)]
pub struct Capture {
    /// The shot name: lowercase letters, digits, `.`, `_` and `-`, at most 64 characters.
    pub name: String,
    pub base: Vec<Vec<u8>>,
    pub head: Vec<Vec<u8>>,
}

/// Whether `name` is a valid shot name.
pub fn valid_shot_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
}

/// The result of one shot in the evidence record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Shot {
    pub name: String,
    pub outcome: ShotOutcome,
    /// Differing pixels of the first retakes; `null` when a side lacks the shot or the sizes
    /// differ.
    pub changed_pixels: Option<u64>,
    /// The `sha256:` digest of each base retake, in order.
    pub base: Vec<String>,
    /// The `sha256:` digest of each head retake, in order.
    pub head: Vec<String>,
}

/// Compare every capture of `retakes` retakes per side. `masks` gives the masks of a shot by
/// name. A shot that only some retakes of a side hold is `flaky`. The shots come back sorted
/// by name.
pub fn compare(
    captures: &[Capture],
    retakes: usize,
    tolerance: Tolerance,
    masks: impl Fn(&str) -> Vec<Mask>,
) -> Result<Vec<Shot>, Error> {
    let mut shots = Vec::new();
    for capture in captures {
        if !valid_shot_name(&capture.name) {
            return Err(shot_error(format!(
                "`{}` is not a valid shot name. Use 1 to 64 lowercase letters, digits, `.`, `_` and `-`, not starting with `.`.",
                capture.name
            )));
        }
        if capture.base.is_empty() && capture.head.is_empty() {
            return Err(shot_error(format!(
                "Shot `{}` has no image on either side.",
                capture.name
            )));
        }
        let decode = |side: &[Vec<u8>]| {
            side.iter()
                .map(|b| decode_png(b))
                .collect::<Result<Vec<_>, _>>()
        };
        let digests = |side: &[Vec<u8>]| {
            side.iter()
                .map(|b| format!("sha256:{}", crate::sha::hex(b)))
                .collect()
        };
        if capture.base.len().max(capture.head.len()) > retakes {
            return Err(shot_error(format!(
                "Shot `{}` has more images than the {retakes} retakes.",
                capture.name
            )));
        }
        let (mut outcome, changed_pixels) = compare_shot(
            &decode(&capture.base)?,
            &decode(&capture.head)?,
            tolerance,
            &masks(&capture.name),
        );
        let partial = |side: &[Vec<u8>]| !side.is_empty() && side.len() != retakes;
        if partial(&capture.base) || partial(&capture.head) {
            outcome = ShotOutcome::Flaky;
        }
        shots.push(Shot {
            name: capture.name.clone(),
            outcome,
            changed_pixels,
            base: digests(&capture.base),
            head: digests(&capture.head),
        });
    }
    shots.sort_by(|a, b| a.name.cmp(&b.name));
    if let Some(pair) = shots.windows(2).find(|pair| pair[0].name == pair[1].name) {
        return Err(shot_error(format!(
            "Shot `{}` appears more than once.",
            pair[0].name
        )));
    }
    Ok(shots)
}

/// The `visual-check` evidence record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VisualEvidence {
    pub schema: String,
    /// The capture rung: `stories` or `preview`.
    pub rung: String,
    /// The git tree of the change that the head side captured.
    pub tree: String,
    pub retakes: u8,
    pub tolerance: Tolerance,
    pub shots: Vec<Shot>,
    /// Where the stored images can be opened, when the core stored them and origin names
    /// one repository on github.com. A record without it has no links.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub links: Option<ImageLinks>,
}

/// The parts of an image link that the record pins, so that a reader rebuilds each link
/// from evidence alone ([`shot_link`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageLinks {
    /// The repository web address, such as `https://github.com/owner/repo`.
    pub web: String,
    /// The evidence ref commit that holds the images.
    pub commit: String,
}

impl VisualEvidence {
    /// The links of the first base and head image of `shot`, when the record has links.
    pub fn shot_links(&self, shot: &Shot) -> (Option<String>, Option<String>) {
        let link = |digest: Option<&String>| {
            let links = self.links.as_ref()?;
            shot_link(&links.web, &links.commit, digest?)
        };
        (link(shot.base.first()), link(shot.head.first()))
    }

    /// The shots that are findings for the reviewer and the owner.
    pub fn findings(&self) -> impl Iterator<Item = &Shot> {
        self.shots.iter().filter(|shot| shot.outcome.is_finding())
    }

    /// The shots that only give a warning.
    pub fn flaky(&self) -> impl Iterator<Item = &Shot> {
        self.shots
            .iter()
            .filter(|shot| shot.outcome == ShotOutcome::Flaky)
    }

    /// Problems with the record itself.
    pub fn shape_problem(&self) -> Option<&'static str> {
        let digest = |d: &String| {
            d.strip_prefix("sha256:").is_some_and(|hex| {
                hex.len() == 64
                    && hex
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
        };
        let retakes = usize::from(self.retakes);
        if self.schema != VISUAL_SCHEMA {
            Some("it has an unknown schema")
        } else if !matches!(self.rung.as_str(), "stories" | "preview") {
            Some("it names an unknown capture rung")
        } else if !(1..=5).contains(&self.retakes) {
            Some("it has a retake count outside 1 to 5")
        } else if !self
            .shots
            .windows(2)
            .all(|pair| pair[0].name < pair[1].name)
        {
            Some("its shots are not sorted and unique")
        } else if self.links.as_ref().is_some_and(|links| {
            shot_link(
                &links.web,
                &links.commit,
                &format!("sha256:{}", "0".repeat(64)),
            )
            .is_none()
        }) {
            Some("it has links without an https address and an evidence commit")
        } else if self.shots.iter().any(|shot| {
            !valid_shot_name(&shot.name)
                || shot.base.len() > retakes
                || shot.head.len() > retakes
                || (shot.outcome != ShotOutcome::Flaky
                    && (![0, retakes].contains(&shot.base.len())
                        || ![0, retakes].contains(&shot.head.len())))
                || shot.base.len() + shot.head.len() == 0
                || !shot.base.iter().chain(&shot.head).all(digest)
        }) {
            Some("it has a shot with a bad name, retake count or digest")
        } else {
            None
        }
    }
}

/// What [`store_shots`] stored.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredShots {
    /// One entry per distinct stored file.
    pub entries: Vec<EvidenceRef>,
    /// The notice when the distinct files hold more than [`MAX_RUN_SHOT_BYTES`]. Then the
    /// core stores no image; the record still holds every outcome and digest.
    pub notice: Option<String>,
}

/// Store each distinct PNG of `captures` on the run's evidence ref, content-addressed.
/// Identical retakes are stored once. Every file must decode first, so the ref never holds
/// a broken image. Above [`MAX_RUN_SHOT_BYTES`] in total, nothing is stored.
pub fn store_shots(repo: &Path, ticket: &str, captures: &[Capture]) -> Result<StoredShots, Error> {
    store_shots_with_cap(repo, ticket, captures, MAX_RUN_SHOT_BYTES)
}

fn store_shots_with_cap(
    repo: &Path,
    ticket: &str,
    captures: &[Capture],
    max_run_bytes: usize,
) -> Result<StoredShots, Error> {
    let mut distinct: Vec<&Vec<u8>> = Vec::new();
    for bytes in captures.iter().flat_map(|c| c.base.iter().chain(&c.head)) {
        decode_png(bytes)?;
        if !distinct.contains(&bytes) {
            distinct.push(bytes);
        }
    }
    let total: usize = distinct.iter().map(|bytes| bytes.len()).sum();
    if total > max_run_bytes {
        return Ok(StoredShots {
            entries: vec![],
            notice: Some(format!(
                "The screenshots hold {total} bytes, more than the limit of {max_run_bytes} per run, so the core stored no image. The visual-check record still holds each outcome and digest."
            )),
        });
    }
    let mut entries = Vec::new();
    for bytes in distinct {
        entries.push(crate::put_evidence(
            repo,
            ticket,
            EvidenceKind::Screenshot,
            bytes,
        )?);
    }
    Ok(StoredShots {
        entries,
        notice: None,
    })
}

/// Store the evidence record as text evidence, after a shape check. Its entry is named
/// `visual-check`.
pub fn store_record(
    repo: &Path,
    ticket: &str,
    record: &VisualEvidence,
) -> Result<EvidenceRef, Error> {
    if let Some(problem) = record.shape_problem() {
        return Err(Error::new(
            format!("The visual-check record is not valid: {problem}."),
            "Report this to the adlc-next maintainers, then call done again.",
        ));
    }
    let text = serde_json::to_string(record).map_err(|e| {
        Error::new(
            format!("Cannot encode the visual-check record: {e}."),
            "Call done again.",
        )
    })?;
    let entry = crate::put_evidence(repo, ticket, EvidenceKind::TestOutput, text.as_bytes())?;
    Ok(EvidenceRef {
        name: VISUAL_EVIDENCE.into(),
        digest: entry.digest,
    })
}

/// The commit at the tip of the run's evidence ref, when the ref exists. A link that names
/// it stays valid: later commits of the ref keep every earlier file.
pub fn evidence_commit(repo: &Path, ticket: &str) -> Result<Option<String>, Error> {
    let reference =
        crate::git::reference(&format!("evidence/{}", crate::sha::shard(ticket)), ticket)?;
    crate::git::resolve(repo, &reference)
}

/// The web link of one stored image, for the pull request description.
///
/// `web` is the repository's web address, such as `https://github.com/owner/repo`.
/// `commit` is a commit of the evidence ref that holds the image. `None` when an input is
/// not of the expected form.
pub fn shot_link(web: &str, commit: &str, digest: &str) -> Option<String> {
    let hex = digest.strip_prefix("sha256:")?;
    let hex_ok = |text: &str, len: usize| {
        text.len() == len
            && text
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    let web = web.trim_end_matches('/');
    let ok = hex_ok(hex, 64)
        && (hex_ok(commit, 40) || hex_ok(commit, 64))
        && web.starts_with("https://")
        && !web.contains(['?', '#', ' ', '"', '<', '>', '(', ')']);
    ok.then(|| format!("{web}/blob/{commit}/sha256/{hex}?raw=true"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(width: u32, height: u32, rgba: [u8; 4]) -> Image {
        Image::from_rgba(width, height, rgba.repeat((width * height) as usize)).unwrap()
    }

    #[test]
    fn transparent_pixels_have_no_color() {
        let a = solid(2, 2, [10, 20, 30, 0]);
        let b = solid(2, 2, [0, 0, 0, 0]);
        assert_eq!(changed_pixels(&a, &b, 0, &[]), Some(0));
    }

    #[test]
    fn masks_clip_to_the_image() {
        let a = solid(4, 4, [0, 0, 0, 255]);
        let b = solid(4, 4, [255, 0, 0, 255]);
        let mask = Mask {
            x: 2,
            y: 2,
            width: u32::MAX,
            height: u32::MAX,
        };
        assert_eq!(changed_pixels(&a, &b, 0, &[mask]), Some(12));
    }

    #[test]
    fn links_need_hex_and_https() {
        let digest = format!("sha256:{}", "a".repeat(64));
        let commit = "b".repeat(40);
        assert_eq!(
            shot_link("https://example.test/o/r/", &commit, &digest).unwrap(),
            format!(
                "https://example.test/o/r/blob/{commit}/sha256/{}?raw=true",
                "a".repeat(64)
            )
        );
        assert!(shot_link("http://example.test/o/r", &commit, &digest).is_none());
        assert!(shot_link("https://example.test/o/r", "HEAD", &digest).is_none());
        assert!(shot_link("https://example.test/o/r", &commit, "sha256:x").is_none());
    }

    #[test]
    fn shot_names_are_plain() {
        for good in ["button", "button.primary", "home_page-1"] {
            assert!(valid_shot_name(good), "{good}");
        }
        for bad in ["", ".hidden", "a/b", "Button", "a b", &"x".repeat(65)] {
            assert!(!valid_shot_name(bad), "{bad}");
        }
    }

    fn solid_png(rgba: [u8; 4]) -> Vec<u8> {
        let (width, height) = (4u32, 3u32);
        let data = rgba.repeat((width * height) as usize);
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&data).unwrap();
        writer.finish().unwrap();
        out
    }

    #[test]
    fn above_the_run_cap_no_image_is_stored() {
        let repo = crate::git::fixtures::Repo::new();
        let captures: Vec<Capture> = (0..12u8)
            .map(|i| Capture {
                name: format!("shot-{i}"),
                base: vec![solid_png([2 * i, 0, 0, 255])],
                head: vec![solid_png([2 * i + 1, 0, 0, 255])],
            })
            .collect();
        let cap = solid_png([0, 0, 0, 255]).len() * 2;
        let stored =
            store_shots_with_cap(&repo.0, "T-00000000000000000000000001", &captures, cap).unwrap();
        assert!(stored.entries.is_empty());
        assert!(stored.notice.unwrap().contains("stored no image"));
        assert!(crate::git::fixtures::git(&repo.0, &["for-each-ref", "refs/adlc/"]).is_empty());
        // The comparison still names every outcome and digest.
        let shots = compare(&captures, 1, Tolerance::default(), |_| vec![]).unwrap();
        assert_eq!(shots.len(), 12);
        for capture in &captures {
            let shot = shots.iter().find(|shot| shot.name == capture.name).unwrap();
            assert_eq!(shot.outcome, ShotOutcome::Changed);
            assert_eq!(
                shot.base,
                [format!("sha256:{}", crate::sha::hex(&capture.base[0]))]
            );
            assert_eq!(
                shot.head,
                [format!("sha256:{}", crate::sha::hex(&capture.head[0]))]
            );
        }
    }
}
