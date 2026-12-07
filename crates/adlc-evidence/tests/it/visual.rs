//! The visual comparison and the screenshot evidence of the `visual-check` pack (contract
//! §11.2, "Visual-check pack"). Every image is synthetic and built here at run time.
use crate::support;
use adlc_evidence::read_evidence;
use adlc_evidence::visual::*;
use serde_json::{Value, json};
use support::*;

/// Encode the synthetic image of a vector as a PNG file.
fn png(image: &Value) -> Vec<u8> {
    let n = |v: &Value| v.as_u64().unwrap();
    let (width, height) = (n(&image["size"][0]) as u32, n(&image["size"][1]) as u32);
    let fill: Vec<u8> = image["fill"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| n(v) as u8)
        .collect();
    let mut rgba = fill.repeat((width * height) as usize);
    for pixel in image["set"].as_array().into_iter().flatten() {
        let p: Vec<u64> = pixel.as_array().unwrap().iter().map(n).collect();
        let at = ((p[1] * u64::from(width) + p[0]) * 4) as usize;
        for (i, value) in p[2..].iter().enumerate() {
            rgba[at + i] = *value as u8;
        }
    }
    encode(
        width,
        height,
        &rgba,
        image["encoding"].as_str().unwrap_or("rgba"),
    )
}

fn encode(width: u32, height: u32, rgba: &[u8], encoding: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    let pixels = rgba.chunks_exact(4);
    let data: Vec<u8> = match encoding {
        "rgba" => {
            encoder.set_color(png::ColorType::Rgba);
            rgba.to_vec()
        }
        "rgb" => {
            encoder.set_color(png::ColorType::Rgb);
            pixels.flat_map(|p| p[..3].to_vec()).collect()
        }
        "gray" => {
            encoder.set_color(png::ColorType::Grayscale);
            pixels.map(|p| p[0]).collect()
        }
        "rgba16" => {
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Sixteen);
            rgba.iter().flat_map(|b| [*b, *b]).collect()
        }
        "palette" => {
            let mut colors: Vec<&[u8]> = pixels.clone().collect();
            colors.sort();
            colors.dedup();
            encoder.set_color(png::ColorType::Indexed);
            encoder.set_palette(
                colors
                    .iter()
                    .flat_map(|c| c[..3].to_vec())
                    .collect::<Vec<_>>(),
            );
            encoder.set_trns(colors.iter().map(|c| c[3]).collect::<Vec<_>>());
            pixels
                .map(|p| colors.iter().position(|c| *c == p).unwrap() as u8)
                .collect()
        }
        other => panic!("unknown encoding {other}"),
    };
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&data).unwrap();
    writer.finish().unwrap();
    out
}

fn solid(rgba: [u8; 4]) -> Vec<u8> {
    png(&json!({"size": [4, 3], "fill": rgba}))
}

fn vectors() -> Vec<Value> {
    include_str!("../../../../conformance/vectors/packs/visual-check.jsonl")
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn compare_vectors_pass() {
    let mut failures = vec![];
    let mut count = 0;
    for vector in vectors().iter().filter(|v| v["kind"] == "compare") {
        count += 1;
        let side = |key: &str| -> Vec<Vec<u8>> {
            vector[key].as_array().unwrap().iter().map(png).collect()
        };
        let tolerance: Tolerance = vector
            .get("tolerance")
            .map(|t| serde_json::from_value(t.clone()).unwrap())
            .unwrap_or_default();
        let masks: Vec<Mask> = vector
            .get("masks")
            .map(|m| serde_json::from_value(m.clone()).unwrap())
            .unwrap_or_default();
        let capture = Capture {
            name: "shot".into(),
            base: side("base"),
            head: side("head"),
        };
        // The retakes of each side; the default is the longer side.
        let retakes = vector["retakes"]
            .as_u64()
            .map_or(capture.base.len().max(capture.head.len()), |n| n as usize);
        let shots = compare(&[capture], retakes, tolerance, |_| masks.clone()).unwrap();
        let actual = json!({"outcome": shots[0].outcome, "changedPixels": shots[0].changed_pixels});
        if actual != vector["expect"] {
            failures.push(format!("{}: got {actual}", vector["id"]));
        }
    }
    assert!(count >= 10, "add compare vectors");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn findings_and_warnings_follow_the_outcome() {
    assert!(ShotOutcome::Changed.is_finding());
    assert!(ShotOutcome::Added.is_finding());
    assert!(ShotOutcome::Removed.is_finding());
    assert!(!ShotOutcome::Same.is_finding());
    // A flaky shot is a warning, never a finding.
    assert!(!ShotOutcome::Flaky.is_finding());
}

#[test]
fn compare_refuses_bad_input() {
    let ok = solid([0, 0, 0, 255]);
    let capture = |name: &str, base: Vec<Vec<u8>>, head: Vec<Vec<u8>>| Capture {
        name: name.into(),
        base,
        head,
    };
    for (captures, needle) in [
        (
            vec![capture("Bad/Name", vec![ok.clone()], vec![ok.clone()])],
            "not a valid shot name",
        ),
        (vec![capture("empty", vec![], vec![])], "no image"),
        (
            vec![capture(
                "text",
                vec![b"not a png".to_vec()],
                vec![ok.clone()],
            )],
            "not a valid PNG",
        ),
        (
            vec![
                capture("twice", vec![ok.clone()], vec![ok.clone()]),
                capture("twice", vec![ok.clone()], vec![ok.clone()]),
            ],
            "more than once",
        ),
    ] {
        let error = compare(&captures, 2, Tolerance::default(), |_| vec![]).unwrap_err();
        assert!(error.message.contains(needle), "{needle}: {error:?}");
        assert!(!error.next.is_empty());
    }
    let big = vec![0u8; MAX_SHOT_BYTES + 1];
    assert!(decode_png(&big).unwrap_err().message.contains("limit"));
}

#[test]
fn shots_are_stored_content_addressed_and_verifiable() {
    let repo = Repo::new();
    let base = solid([0, 0, 0, 255]);
    let head = solid([9, 9, 9, 255]);
    let captures = [Capture {
        name: "button".into(),
        // Identical retakes share one file.
        base: vec![base.clone(), base.clone()],
        head: vec![head.clone(), head.clone()],
    }];
    let stored = store_shots(&repo.0, TICKET, &captures).unwrap();
    assert_eq!(stored.notice, None);
    let stored = stored.entries;
    assert_eq!(stored.len(), 2);
    for (entry, bytes) in stored.iter().zip([&base, &head]) {
        assert_eq!(entry.name, "screenshot");
        // A reader checks the bytes against the digest; `read_evidence` refuses a mismatch.
        assert_eq!(
            read_evidence(&repo.0, TICKET, entry).unwrap().as_ref(),
            Some(bytes)
        );
    }
    let shots = compare(&captures, 2, Tolerance::default(), |_| vec![]).unwrap();
    assert_eq!(shots[0].outcome, ShotOutcome::Changed);
    assert_eq!(shots[0].base, vec![stored[0].digest.clone(); 2]);
    assert_eq!(shots[0].head, vec![stored[1].digest.clone(); 2]);
    let record = VisualEvidence {
        schema: VISUAL_SCHEMA.into(),
        rung: "stories".into(),
        tree: "a".repeat(40),
        retakes: 2,
        tolerance: Tolerance::default(),
        shots,
        links: None,
    };
    assert_eq!(record.findings().count(), 1);
    assert_eq!(record.flaky().count(), 0);
    let entry = store_record(&repo.0, TICKET, &record).unwrap();
    assert_eq!(entry.name, VISUAL_EVIDENCE);
    let bytes = read_evidence(&repo.0, TICKET, &entry).unwrap().unwrap();
    let back: VisualEvidence = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(back, record);
}

#[test]
fn a_broken_image_is_never_stored() {
    let repo = Repo::new();
    let captures = [Capture {
        name: "button".into(),
        base: vec![solid([0, 0, 0, 255])],
        head: vec![b"\x89PNG\r\n\x1a\nbroken".to_vec()],
    }];
    assert!(store_shots(&repo.0, TICKET, &captures).is_err());
    assert!(git(&repo.0, &["for-each-ref", "refs/adlc/"]).is_empty());
}

#[test]
fn record_shape_problems_are_named() {
    let digest = format!("sha256:{}", "0".repeat(64));
    let good = VisualEvidence {
        schema: VISUAL_SCHEMA.into(),
        rung: "preview".into(),
        tree: "a".repeat(40),
        retakes: 2,
        tolerance: Tolerance::default(),
        shots: vec![Shot {
            name: "home".into(),
            outcome: ShotOutcome::Same,
            changed_pixels: Some(0),
            base: vec![digest.clone(); 2],
            head: vec![digest.clone(); 2],
        }],
        links: None,
    };
    assert_eq!(good.shape_problem(), None);
    let mut linked = good.clone();
    linked.links = Some(ImageLinks {
        web: "https://github.com/example/project".into(),
        commit: "c".repeat(40),
    });
    assert_eq!(linked.shape_problem(), None);
    let (base, head) = linked.shot_links(&linked.shots[0]);
    assert!(
        base.unwrap()
            .ends_with(&format!("/sha256/{}?raw=true", "0".repeat(64)))
    );
    assert!(head.is_some());
    linked.links = Some(ImageLinks {
        web: "http://example.test/project".into(),
        commit: "HEAD".into(),
    });
    assert!(linked.shape_problem().is_some());
    let mut bad = good.clone();
    bad.schema = "adlc.visual-check/0".into();
    assert!(bad.shape_problem().is_some());
    let mut bad = good.clone();
    bad.rung = "none".into();
    assert!(bad.shape_problem().is_some());
    let mut bad = good.clone();
    bad.shots[0].head.pop();
    assert!(bad.shape_problem().is_some());
    let mut bad = good.clone();
    bad.shots.push(bad.shots[0].clone());
    assert!(bad.shape_problem().is_some());
    let mut bad = good;
    bad.shots[0].base[0] = "sha256:XYZ".into();
    assert!(bad.shape_problem().is_some());
    let repo = Repo::new();
    assert!(store_record(&repo.0, TICKET, &bad).is_err());
}

#[test]
fn above_the_run_cap_no_image_is_stored() {
    let repo = Repo::new();
    // Distinct valid PNG files: one solid color each, padded past the cap with an ancillary
    // chunk that decoders skip.
    let padded = |shade: u8| {
        let mut bytes = solid([shade, 0, 0, 255]);
        let end = bytes.len() - 12;
        let data = vec![0u8; 3 * 1024 * 1024];
        let mut chunk = (data.len() as u32).to_be_bytes().to_vec();
        chunk.extend_from_slice(b"teXt");
        chunk.extend_from_slice(&data);
        let crc = {
            let mut c = 0xffff_ffffu32;
            for b in b"teXt".iter().chain(&data) {
                c ^= u32::from(*b);
                for _ in 0..8 {
                    c = if c & 1 == 1 {
                        (c >> 1) ^ 0xedb8_8320
                    } else {
                        c >> 1
                    };
                }
            }
            !c
        };
        chunk.extend_from_slice(&crc.to_be_bytes());
        bytes.splice(end..end, chunk);
        bytes
    };
    let captures: Vec<Capture> = (0..12u8)
        .map(|i| Capture {
            name: format!("shot-{i}"),
            base: vec![padded(2 * i)],
            head: vec![padded(2 * i + 1)],
        })
        .collect();
    let stored = store_shots(&repo.0, TICKET, &captures).unwrap();
    assert!(stored.entries.is_empty());
    assert!(stored.notice.unwrap().contains("stored no image"));
    assert!(git(&repo.0, &["for-each-ref", "refs/adlc/"]).is_empty());
    // The comparison still names every outcome and digest.
    let shots = compare(&captures, 1, Tolerance::default(), |_| vec![]).unwrap();
    assert_eq!(shots.len(), 12);
    assert!(
        shots
            .iter()
            .all(|shot| shot.outcome == ShotOutcome::Changed)
    );
}
